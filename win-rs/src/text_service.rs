//! TSF 文本服务：激活/停用、键事件 → 会话 → 组合/上屏、预编辑下划线、焦点同步与任务栏图标。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::{LazyLock, Once};

use archtype_core::session::{key_hints, Frame, KeyAction, Mode};
use archtype_shell::input::Input;
use archtype_shell::keys::win::{translate_key_down, virtual_key, VoiceKey};
use archtype_shell::keys::{keysym, KeyInput, Modifiers};
use archtype_shell::panel::Page;
use archtype_shell::runtime::Runtime;
use archtype_shell::view::page_from_frame;
use archtype_shell::voice::{Voice, VOICE_ERROR, VOICE_LISTENING, VOICE_RECOGNIZING, VOICE_RESULT};
use windows::core::{implement, w, Interface, Result, GUID, VARIANT};
use windows::Win32::Foundation::{
    BOOL, E_FAIL, E_INVALIDARG, FALSE, HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardLayout, GetKeyboardState, MapVirtualKeyW, ToUnicodeEx,
    MAPVK_VSC_TO_VK_EX,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, IEnumTfDisplayAttributeInfo, ITfCategoryMgr, ITfComposition,
    ITfCompositionSink, ITfCompositionSink_Impl, ITfContext, ITfContextComposition,
    ITfDisplayAttributeInfo, ITfDisplayAttributeProvider, ITfDisplayAttributeProvider_Impl,
    ITfDocumentMgr, ITfEditSession, ITfEditSession_Impl, ITfInputScope, ITfInsertAtSelection,
    ITfKeyEventSink, ITfKeyEventSink_Impl, ITfKeystrokeMgr, ITfLangBarItem, ITfLangBarItemMgr,
    ITfRange, ITfSource, ITfTextInputProcessorEx, ITfTextInputProcessorEx_Impl,
    ITfTextInputProcessor_Impl, ITfThreadMgr, ITfThreadMgrEventSink, ITfThreadMgrEventSink_Impl,
    InputScope, GUID_PROP_ATTRIBUTE, GUID_PROP_INPUTSCOPE, IS_PASSWORD, TF_AE_NONE, TF_ANCHOR_END,
    TF_ANCHOR_START, TF_CONTEXT_EDIT_CONTEXT_FLAGS, TF_ES_ASYNCDONTCARE, TF_ES_READ,
    TF_ES_READWRITE, TF_ES_SYNC, TF_IAS_NOQUERY, TF_INVALID_COOKIE, TF_SELECTION,
    TF_SELECTIONSTYLE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    KillTimer, PostMessageW, SetTimer, HWND_MESSAGE, WM_ACTIVATEAPP, WM_QUIT, WM_TIMER,
};

use crate::display_attr::{EnumDisplayAttr, InputDisplayAttr};
use crate::lang_bar::{LangBarButton, LangBarInner};
use crate::GUID_DISPLAY_ATTR_INPUT;

/// 进程级：配置、引擎、翻译器、统计（DLL 在每个宿主进程里各一份，和 fcitx5 插件一样）。
static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| Runtime::new(crate::paths::layout()));

pub fn runtime() -> &'static Runtime {
    static STARTED: Once = Once::new();
    let runtime = &RUNTIME;
    STARTED.call_once(|| runtime.start_loading());
    runtime
}

thread_local! {
    /// 当前 TSF 线程的文本服务；消息-only 窗口用它转发定时器和任务栏动作。
    static SERVICE: RefCell<Option<Rc<State>>> = const { RefCell::new(None) };
    /// 定时器回调要拿到当前输入法对象（同一个 TSF 线程）。
    static VOICE_STATE: RefCell<Option<Rc<State>>> = const { RefCell::new(None) };
}

pub struct State {
    thread_mgr: RefCell<Option<ITfThreadMgr>>,
    keystroke: RefCell<Option<ITfKeystrokeMgr>>,
    tid: Cell<u32>,
    sink: RefCell<Option<ITfKeyEventSink>>,
    thread_mgr_sink_cookie: Cell<u32>,
    lang_bar_mgr: RefCell<Option<ITfLangBarItemMgr>>,
    lang_bar_item: RefCell<Option<ITfLangBarItem>>,
    lang_bar_inner: RefCell<Option<Rc<LangBarInner>>>,
    display_attr_atom: Cell<u32>,
    seen_config_gen: Cell<u64>,
    input: RefCell<Option<Input>>,
    /// 正在组合的（编辑区）文本，按输入框（ITfContext 指针）分开
    compositions: RefCell<HashMap<isize, ITfComposition>>,
    /// 组合的终止通知（用户点别处时 TSF 会结束组合）
    composition_sinks: RefCell<HashMap<isize, ITfCompositionSink>>,
    /// 语音输入（第一次按语音键时建）
    voice: RefCell<Option<Voice>>,
    /// 最近一次按键/聚焦时的输入框（语音结果和任务栏切换要上屏/作用于这里）
    last_context: RefCell<Option<ITfContext>>,
    /// 最近一次拿到的光标矩形（语音提示用）
    last_caret: Cell<RECT>,
    /// 候选窗口现在显示的是不是语音提示
    hint_shown: Cell<bool>,
    /// 当前输入框是不是密码框（探测结果，下一次按键用）
    password: Cell<bool>,
    /// message-only 窗口；TSF 回调、定时器和任务栏按钮都投递到它
    message_window: Cell<HWND>,
    /// 当前正在等 wake_after_ms 的输入框
    active_context: RefCell<Option<ITfContext>>,
    wake_deadline_ms: Cell<u64>,
}

impl State {
    fn new() -> Self {
        Self {
            thread_mgr: RefCell::new(None),
            keystroke: RefCell::new(None),
            tid: Cell::new(0),
            sink: RefCell::new(None),
            thread_mgr_sink_cookie: Cell::new(TF_INVALID_COOKIE),
            lang_bar_mgr: RefCell::new(None),
            lang_bar_item: RefCell::new(None),
            lang_bar_inner: RefCell::new(None),
            display_attr_atom: Cell::new(0),
            seen_config_gen: Cell::new(runtime().config_generation()),
            input: RefCell::new(None),
            compositions: RefCell::new(HashMap::new()),
            composition_sinks: RefCell::new(HashMap::new()),
            voice: RefCell::new(None),
            last_context: RefCell::new(None),
            last_caret: Cell::new(RECT::default()),
            hint_shown: Cell::new(false),
            password: Cell::new(false),
            message_window: Cell::new(HWND::default()),
            active_context: RefCell::new(None),
            wake_deadline_ms: Cell::new(0),
        }
    }

    fn schedule(&self, context: &ITfContext, wake_after_ms: u32) {
        if wake_after_ms == 0 {
            self.cancel_wake();
            return;
        }
        self.active_context.borrow_mut().replace(context.clone());
        self.wake_deadline_ms
            .set(now_ms().saturating_add(u64::from(wake_after_ms)));
        let hwnd = self.message_window.get();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = SetTimer(hwnd, TIMER_WAKE, wake_after_ms, None);
            }
        }
    }

    fn cancel_wake(&self) {
        self.wake_deadline_ms.set(0);
        let hwnd = self.message_window.get();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(hwnd, TIMER_WAKE);
            }
        }
    }

    fn start_voice_timer(&self) {
        let hwnd = self.message_window.get();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = SetTimer(hwnd, TIMER_VOICE, VOICE_TIMER_MS, None);
            }
        }
    }

    fn trigger_voice_poll(&self) {
        let tid = self.tid.get();
        let hwnd = self.message_window.get();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = PostMessageW(
                    hwnd,
                    WM_ARCHTYPE_VOICE,
                    WPARAM(tid as usize),
                    LPARAM::default(),
                );
            }
        }
    }

    fn sync_lang_bar_mode(&self, mode: Mode) {
        if let Some(inner) = self.lang_bar_inner.borrow().as_ref() {
            inner.set_mode(mode);
        }
    }

    fn clear_compositions(self: Rc<Self>) {
        let keys: Vec<isize> = self.compositions.borrow().keys().copied().collect();
        for key in keys {
            let Some(context) = self.active_context.borrow().clone() else {
                continue;
            };
            if context_key(&context) != key {
                continue;
            }
            let Some(frame) = self
                .input
                .borrow_mut()
                .as_mut()
                .map(|input| input.reset(false))
            else {
                continue;
            };
            apply_frame(
                &context,
                self.tid.get(),
                Rc::clone(&self),
                key,
                &frame,
                None,
            );
        }
    }
}

const WM_ARCHTYPE_VOICE: u32 = 0x8000 + 1;
const WM_ARCHTYPE_TOGGLE_MODE: u32 = 0x8000 + 2;
const TIMER_VOICE: usize = 1;
const TIMER_WAKE: usize = 2;
const VOICE_TIMER_MS: u32 = 50;

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn context_key(context: &ITfContext) -> isize {
    Interface::as_raw(context) as isize
}

unsafe extern "system" fn message_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    catch_unwind(AssertUnwindSafe(|| match msg {
        WM_TIMER => {
            if let Some(state) = SERVICE.with(|slot| slot.borrow().clone()) {
                match wparam.0 {
                    TIMER_VOICE => voice_timer(hwnd, msg, wparam.0, 0),
                    TIMER_WAKE => tick_context(&state),
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_ARCHTYPE_VOICE => {
            if let Some(state) = SERVICE.with(|slot| slot.borrow().clone()) {
                if state.tid.get() as usize == wparam.0 {
                    voice_timer(hwnd, msg, 0, 0);
                }
            }
            LRESULT(0)
        }
        WM_ARCHTYPE_TOGGLE_MODE => {
            if let Some(state) = SERVICE.with(|slot| slot.borrow().clone()) {
                toggle_mode_from_ui(&state);
            }
            LRESULT(0)
        }
        WM_ACTIVATEAPP => {
            if let Some(state) = SERVICE.with(|slot| slot.borrow().clone()) {
                if wparam.0 == 0 {
                    crate::candidate_window::hide();
                    crate::candidate_window::hide_mode_toast();
                    state.clear_compositions();
                }
            }
            LRESULT(0)
        }
        WM_QUIT => LRESULT(0),
        _ => windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam),
    }))
    .unwrap_or(LRESULT(0))
}

fn create_message_window() -> HWND {
    unsafe {
        let instance = crate::dll_hinstance();
        let name = windows::core::w!("ArchTypeTSFMessages");
        let class = windows::Win32::UI::WindowsAndMessaging::WNDCLASSW {
            lpfnWndProc: Some(message_wndproc),
            hInstance: instance,
            lpszClassName: name,
            ..Default::default()
        };
        let _ = windows::Win32::UI::WindowsAndMessaging::RegisterClassW(&class);
        windows::Win32::UI::WindowsAndMessaging::CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE::default(),
            name,
            w!("ArchType TSF"),
            windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            instance,
            None,
        )
        .unwrap_or_default()
    }
}

fn toggle_mode_from_ui(state: &Rc<State>) {
    ensure_input(state);
    let target = {
        let input = state.input.borrow();
        match input.as_ref().map(Input::mode) {
            Some(Mode::Chinese) => Mode::English,
            _ => Mode::Chinese,
        }
    };
    let (frame, page) = {
        let mut input = state.input.borrow_mut();
        let Some(input) = input.as_mut() else {
            return;
        };
        let frame = input.set_mode(target);
        let config = input.config().clone();
        let page = page_from_frame(&frame, input.shown(), &config);
        (frame, page)
    };
    state.sync_lang_bar_mode(frame.mode);
    let context = state
        .active_context
        .borrow()
        .clone()
        .or_else(|| state.last_context.borrow().clone());
    if let Some(context) = context {
        if frame.wake_after_ms > 0 {
            state.schedule(&context, frame.wake_after_ms);
        } else {
            state.cancel_wake();
        }
        let page = (!page.is_empty()).then_some(page);
        apply_frame(
            &context,
            state.tid.get(),
            Rc::clone(state),
            context_key(&context),
            &frame,
            page,
        );
    } else if frame.mode_changed {
        let toast = mode_label(frame.mode);
        crate::candidate_window::show_mode_toast(toast, fallback_caret_rect(state));
    }
}

fn tick_context(state: &Rc<State>) {
    let deadline = state.wake_deadline_ms.get();
    if deadline == 0 {
        state.cancel_wake();
        return;
    }
    let now = now_ms();
    if now < deadline {
        // 提前触发时按剩余毫秒重排，避免丢掉双击 Shift / 互译防抖回调
        let remain = (deadline - now).min(u64::from(u32::MAX)).max(1) as u32;
        let hwnd = state.message_window.get();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = SetTimer(hwnd, TIMER_WAKE, remain, None);
            }
        }
        return;
    }
    state.cancel_wake();
    let Some(context) = state.active_context.borrow().clone() else {
        return;
    };
    let (frame, page) = {
        let mut input = state.input.borrow_mut();
        let Some(input) = input.as_mut() else {
            return;
        };
        let frame = input.tick(now);
        let config = input.config().clone();
        let page = page_from_frame(&frame, input.shown(), &config);
        (frame, page)
    };
    state.sync_lang_bar_mode(frame.mode);
    if frame.wake_after_ms > 0 {
        state.schedule(&context, frame.wake_after_ms);
    }
    let page = (!page.is_empty()).then_some(page);
    apply_frame(
        &context,
        state.tid.get(),
        Rc::clone(state),
        context_key(&context),
        &frame,
        page,
    );
}

/// 文本服务本体：实现 `ITfTextInputProcessorEx`、`ITfDisplayAttributeProvider` 和 `ITfThreadMgrEventSink`。
#[implement(
    ITfTextInputProcessorEx,
    ITfDisplayAttributeProvider,
    ITfThreadMgrEventSink
)]
pub struct TextService {
    state: Rc<State>,
}

impl TextService {
    pub fn new() -> Self {
        Self {
            state: Rc::new(State::new()),
        }
    }

    fn activate(&self, thread_mgr: Option<&ITfThreadMgr>, tid: u32) -> Result<()> {
        let Some(thread_mgr) = thread_mgr else {
            return Ok(());
        };
        *self.state.thread_mgr.borrow_mut() = Some(thread_mgr.clone());
        self.state.tid.set(tid);

        // 注册预编辑下划线属性 GUID → TfGuidAtom
        if let Ok(cat_mgr) = unsafe {
            CoCreateInstance::<_, ITfCategoryMgr>(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)
        } {
            if let Ok(atom) = unsafe { cat_mgr.RegisterGUID(&GUID_DISPLAY_ATTR_INPUT) } {
                self.state.display_attr_atom.set(atom);
            }
        }

        let keystroke: ITfKeystrokeMgr = thread_mgr.cast()?;
        let sink: ITfKeyEventSink = KeySink {
            state: Rc::clone(&self.state),
        }
        .into();
        unsafe {
            keystroke.AdviseKeyEventSink(tid, &sink, TRUE)?;
        }
        *self.state.keystroke.borrow_mut() = Some(keystroke);
        *self.state.sink.borrow_mut() = Some(sink);

        // 监听焦点切换（ITfThreadMgrEventSink），切走输入框时清理组合与隐藏候选窗
        if let Ok(source) = thread_mgr.cast::<ITfSource>() {
            let focus_sink: ITfThreadMgrEventSink = ThreadFocusSink {
                state: Rc::clone(&self.state),
            }
            .into();
            if let Ok(cookie) =
                unsafe { source.AdviseSink(&ITfThreadMgrEventSink::IID, &focus_sink) }
            {
                self.state.thread_mgr_sink_cookie.set(cookie);
            }
        }

        // 同线程 message-only 窗口：定时器和任务栏按钮动作都转到这里
        let mut hwnd = self.state.message_window.get();
        if hwnd.is_invalid() {
            hwnd = create_message_window();
            self.state.message_window.set(hwnd);
        }
        SERVICE.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&self.state)));
        VOICE_STATE.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&self.state)));
        self.state.start_voice_timer();

        // 注册任务栏 / 语言栏 `中/英/译` 图标按钮
        if let Ok(lb_mgr) = thread_mgr.cast::<ITfLangBarItemMgr>() {
            let inner = Rc::new(LangBarInner::new(hwnd, WM_ARCHTYPE_TOGGLE_MODE));
            let button: windows::Win32::UI::TextServices::ITfLangBarItemButton =
                LangBarButton::new(Rc::clone(&inner)).into();
            let item: ITfLangBarItem = button.into();
            if unsafe { lb_mgr.AddItem(&item) }.is_ok() {
                *self.state.lang_bar_mgr.borrow_mut() = Some(lb_mgr);
                *self.state.lang_bar_item.borrow_mut() = Some(item);
                *self.state.lang_bar_inner.borrow_mut() = Some(inner);
            }
        } else if let Some(inner) = self.state.lang_bar_inner.borrow().as_ref() {
            inner.set_msg_hwnd(hwnd);
        }

        // 若宿主当前已有焦点文档，顺手记下其顶层 context
        if let Ok(doc) = unsafe { thread_mgr.GetFocus() } {
            if let Ok(ctx) = unsafe { doc.GetTop() } {
                self.state.last_context.borrow_mut().replace(ctx);
            }
        }

        Ok(())
    }

    fn deactivate(&self) -> Result<()> {
        let tid = self.state.tid.get();

        crate::candidate_window::hide();
        crate::candidate_window::hide_mode_toast();

        if let Some(voice) = self.state.voice.borrow_mut().take() {
            voice.cancel();
        }
        self.state.hint_shown.set(false);
        if let Some(input) = self.state.input.borrow_mut().as_mut() {
            let _ = input.reset(false);
        }
        self.state.compositions.borrow_mut().clear();
        self.state.composition_sinks.borrow_mut().clear();
        *self.state.active_context.borrow_mut() = None;
        *self.state.last_context.borrow_mut() = None;

        if let (Some(lb_mgr), Some(item)) = (
            self.state.lang_bar_mgr.borrow_mut().take(),
            self.state.lang_bar_item.borrow_mut().take(),
        ) {
            unsafe {
                let _ = lb_mgr.RemoveItem(&item);
            }
        }
        *self.state.lang_bar_inner.borrow_mut() = None;

        if let Some(keystroke) = self.state.keystroke.borrow_mut().take() {
            unsafe {
                let _ = keystroke.UnadviseKeyEventSink(tid);
            }
        }
        *self.state.sink.borrow_mut() = None;

        let cookie = self.state.thread_mgr_sink_cookie.replace(TF_INVALID_COOKIE);
        if let Some(thread_mgr) = self.state.thread_mgr.borrow_mut().take() {
            if cookie != TF_INVALID_COOKIE {
                if let Ok(source) = thread_mgr.cast::<ITfSource>() {
                    unsafe {
                        let _ = source.UnadviseSink(cookie);
                    }
                }
            }
        }

        let hwnd = self.state.message_window.replace(HWND::default());
        self.state.wake_deadline_ms.set(0);
        if !hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(hwnd, TIMER_VOICE);
                let _ = KillTimer(hwnd, TIMER_WAKE);
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
            }
        }
        SERVICE.with(|slot| *slot.borrow_mut() = None);
        VOICE_STATE.with(|slot| *slot.borrow_mut() = None);

        // 切走输入法时把学到的词和统计异步落盘（不阻塞宿主，别用 save_wait）
        let runtime = runtime();
        if let Some(engine) = runtime.engine() {
            let engine = engine.get();
            let layout = &runtime.layout;
            let _ = engine.save_user_dict_async(layout.user_dict_path());
            let _ = engine.save_history_async(layout.history_path());
        }
        runtime.stats().flush();
        Ok(())
    }
}

impl ITfTextInputProcessor_Impl for TextService_Impl {
    fn Activate(&self, ptim: Option<&ITfThreadMgr>, tid: u32) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| self.this.activate(ptim, tid)))
            .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn Deactivate(&self) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| self.this.deactivate()))
            .unwrap_or_else(|_| Err(E_FAIL.into()))
    }
}

impl ITfTextInputProcessorEx_Impl for TextService_Impl {
    fn ActivateEx(&self, ptim: Option<&ITfThreadMgr>, tid: u32, _flags: u32) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| self.this.activate(ptim, tid)))
            .unwrap_or_else(|_| Err(E_FAIL.into()))
    }
}

impl ITfDisplayAttributeProvider_Impl for TextService_Impl {
    fn EnumDisplayAttributeInfo(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        catch_unwind(AssertUnwindSafe(|| Ok(EnumDisplayAttr::new().into())))
            .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn GetDisplayAttributeInfo(&self, guid: *const GUID) -> Result<ITfDisplayAttributeInfo> {
        catch_unwind(AssertUnwindSafe(|| {
            if guid.is_null() {
                return Err(E_INVALIDARG.into());
            }
            if unsafe { *guid } == GUID_DISPLAY_ATTR_INPUT {
                Ok(InputDisplayAttr.into())
            } else {
                Err(E_INVALIDARG.into())
            }
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }
}

impl ITfThreadMgrEventSink_Impl for TextService_Impl {
    fn OnInitDocumentMgr(&self, _pdim: Option<&ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }

    fn OnUninitDocumentMgr(&self, _pdim: Option<&ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }

    fn OnSetFocus(
        &self,
        pdimfocus: Option<&ITfDocumentMgr>,
        pdimprevfocus: Option<&ITfDocumentMgr>,
    ) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            handle_focus_change(&self.this.state, pdimfocus, pdimprevfocus);
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn OnPushContext(&self, _pic: Option<&ITfContext>) -> Result<()> {
        Ok(())
    }

    fn OnPopContext(&self, _pic: Option<&ITfContext>) -> Result<()> {
        Ok(())
    }
}

/// 独立的 `ITfThreadMgrEventSink` COM 接收器，避免 `TextService` 与 `ITfThreadMgr` 形成引用环。
#[implement(ITfThreadMgrEventSink)]
struct ThreadFocusSink {
    state: Rc<State>,
}

impl ITfThreadMgrEventSink_Impl for ThreadFocusSink_Impl {
    fn OnInitDocumentMgr(&self, _pdim: Option<&ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }

    fn OnUninitDocumentMgr(&self, _pdim: Option<&ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }

    fn OnSetFocus(
        &self,
        pdimfocus: Option<&ITfDocumentMgr>,
        pdimprevfocus: Option<&ITfDocumentMgr>,
    ) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            handle_focus_change(&self.this.state, pdimfocus, pdimprevfocus);
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn OnPushContext(&self, _pic: Option<&ITfContext>) -> Result<()> {
        Ok(())
    }

    fn OnPopContext(&self, _pic: Option<&ITfContext>) -> Result<()> {
        Ok(())
    }
}

fn handle_focus_change(
    state: &Rc<State>,
    focus: Option<&ITfDocumentMgr>,
    _prev: Option<&ITfDocumentMgr>,
) {
    crate::candidate_window::hide();
    crate::candidate_window::hide_mode_toast();
    state.cancel_wake();
    state.hint_shown.set(false);

    // 切走原输入框时清理挂起组合，避免候选残留或旧组合串到新输入框
    if !state.compositions.borrow().is_empty() {
        Rc::clone(state).clear_compositions();
    } else if let Some(input) = state.input.borrow_mut().as_mut() {
        if input.composing() {
            let _ = input.reset(false);
        }
    }

    match focus.and_then(|doc| unsafe { doc.GetTop().ok() }) {
        Some(ctx) => {
            state.last_context.borrow_mut().replace(ctx.clone());
            state.active_context.borrow_mut().replace(ctx);
        }
        None => {
            *state.active_context.borrow_mut() = None;
        }
    }
}

/// 键事件接收器：和文本服务共享同一份 [`State`]。
#[implement(ITfKeyEventSink)]
struct KeySink {
    state: Rc<State>,
}

impl KeySink {
    fn sync_config_if_needed(&self) {
        let mut seen = self.state.seen_config_gen.get();
        if let Some(config) = runtime().sync_config(&mut seen) {
            self.state.seen_config_gen.set(seen);
            let available =
                archtype_shell::translate::translate_available(&config, &runtime().layout);
            if let Some(input) = self.state.input.borrow_mut().as_mut() {
                for problem in input.apply_config(&config, available, false) {
                    eprintln!("ArchType: {problem}");
                }
            }
            crate::candidate_window::hide();
        }
    }

    fn test_key_down(&self, pic: Option<&ITfContext>, wparam: WPARAM, lparam: LPARAM) -> bool {
        if pic.is_none() || runtime().engine().is_none() {
            return false;
        }
        let vk = resolve_vk((wparam.0 & 0xffff) as u16, lparam);
        let mods = current_modifiers();

        // Win+* 全部放行给系统（Win+Space / Win+V / Win+D 等绝不拦截）
        if mods.contains(Modifiers::SUPER) {
            return false;
        }

        let config = runtime().config();
        // 语音键放行给 OnKeyDown
        if config.voice {
            if let Some(voice_key) = VoiceKey::parse(&config.voice_key) {
                if vk == voice_key.vk {
                    return true;
                }
            }
        }

        // Shift 单击/双击切换中英（无论中英文模式都要观察 Shift）
        if shift_keysym(vk).is_some() {
            return true;
        }

        let (composing, mode) = {
            let input = self.state.input.borrow();
            match input.as_ref() {
                Some(input) => (input.composing(), input.mode()),
                None => (false, Mode::Chinese),
            }
        };

        // 组合中时除了 Win+* 以外都交给 OnKeyDown 决定（避免应用在组合中途挪走光标）
        if composing {
            return true;
        }

        // 非组合态下检查是否命中 ArchType 自己的快捷键（切换中英、表情、翻译）
        let is_app_shortcut = matches_archtype_shortcut(&config, vk, mods);
        if is_app_shortcut {
            return true;
        }

        // 非组合态下的 Ctrl+* / Alt+*（如 Ctrl+C、Ctrl+V、Alt+F4）直接放行给宿主，绝不吃键
        if mods.contains(Modifiers::CTRL) || mods.contains(Modifiers::ALT) {
            return false;
        }

        // 英文模式下普通按键全部直接放行
        if mode == Mode::English {
            return false;
        }

        // 非组合态下的纯功能键/导航键/修饰键直接放行
        !is_passthrough_vk_when_idle(vk)
    }

    fn test_key_up(&self, pic: Option<&ITfContext>, wparam: WPARAM, lparam: LPARAM) -> bool {
        if pic.is_none() || runtime().engine().is_none() {
            return false;
        }
        let vk = resolve_vk((wparam.0 & 0xffff) as u16, lparam);
        if shift_keysym(vk).is_some() {
            return true;
        }
        let config = runtime().config();
        if config.voice {
            if let Some(voice_key) = VoiceKey::parse(&config.voice_key) {
                if vk == voice_key.vk {
                    return true;
                }
            }
        }
        false
    }

    fn handle_down(
        &self,
        pic: Option<&ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<BOOL> {
        let Some(pic) = pic else {
            return Ok(FALSE);
        };
        if runtime().engine().is_none() {
            return Ok(FALSE);
        }
        self.state.active_context.borrow_mut().replace(pic.clone());
        self.state.last_context.borrow_mut().replace(pic.clone());
        cancel_voice_hint(&self.state);
        self.sync_config_if_needed();

        let vk = resolve_vk((wparam.0 & 0xffff) as u16, lparam);
        let repeat = lparam.0 & (1 << 30) != 0;
        let scan = ((lparam.0 >> 16) & 0xff) as u32;

        // 语音键：按下即开始录，和 macOS / fcitx5 插件一致（只在输入法激活时）
        let config = runtime().config();
        if config.voice {
            if let Some(voice_key) = VoiceKey::parse(&config.voice_key) {
                if vk == voice_key.vk {
                    if !repeat {
                        ensure_voice(&self.state);
                        if let Some(voice) = self.state.voice.borrow().as_ref() {
                            voice.key_down();
                        }
                        self.state.trigger_voice_poll();
                    }
                    return Ok(TRUE);
                }
            }
        }

        // 先确保会话已建立，再处理 Shift（避免应用启动后第一次按 Shift 无效）
        ensure_input(&self.state);

        if let Some(symbol) = shift_keysym(vk) {
            let mods = current_modifiers();
            let (frame, page) = {
                let mut input = self.state.input.borrow_mut();
                let Some(input) = input.as_mut() else {
                    return Ok(FALSE);
                };
                let key = archtype_shell::input::make_key(
                    symbol,
                    mods.0,
                    false,
                    None,
                    None,
                    0,
                    if repeat { 0 } else { scan },
                    repeat,
                    now_ms(),
                );
                let frame = input.key(&key);
                let config = input.config().clone();
                let page = page_from_frame(&frame, input.shown(), &config);
                (frame, page)
            };
            self.state.sync_lang_bar_mode(frame.mode);
            if frame.wake_after_ms > 0 {
                self.state.schedule(pic, frame.wake_after_ms);
            } else {
                self.state.cancel_wake();
            }
            if frame.commit.is_some()
                || frame.mode_changed
                || !frame.preedit.is_empty()
                || !page.is_empty()
            {
                apply_frame(
                    pic,
                    self.state.tid.get(),
                    Rc::clone(&self.state),
                    context_key(pic),
                    &frame,
                    (!page.is_empty()).then_some(page),
                );
            }
            return Ok(FALSE);
        }

        // 密码框：探测一次（同步 edit session），这次按键不学习、不进统计
        let sensitive = probe_password(pic, &self.state);
        // 自动重复不算按键统计
        if !repeat {
            runtime().stats().record_key(vk, sensitive);
        }

        let characters = key_characters(vk, lparam);
        let Some(translated) = translate_key_down(vk, characters.as_deref(), current_modifiers())
        else {
            // 打字途中遇到翻译不出来的键先吃掉，避免应用把光标挪出 composition。
            let composing = self
                .state
                .input
                .borrow()
                .as_ref()
                .is_some_and(Input::composing);
            return Ok(BOOL::from(composing));
        };
        let (frame, page) = {
            let mut input = self.state.input.borrow_mut();
            let Some(input) = input.as_mut() else {
                return Ok(FALSE);
            };
            let mut key = archtype_shell::input::make_key(
                translated.keysym,
                translated.modifiers.0,
                false,
                None,
                None,
                if sensitive {
                    key_hints::NO_LEARN | key_hints::NO_TRANSLATE
                } else {
                    0
                },
                if repeat { 0 } else { scan },
                repeat,
                now_ms(),
            );
            if key.keysym == keysym::PAGE_UP {
                key.action = KeyAction::PrevPage;
            } else if key.keysym == keysym::PAGE_DOWN {
                key.action = KeyAction::NextPage;
            }
            let frame = input.key(&key);
            if let Some(text) = &frame.commit {
                runtime().stats().record_commit(
                    text,
                    input.commit_source(),
                    &input.commit_scheme(),
                    input.last_choice_index(),
                    sensitive,
                );
            }
            let config = input.config().clone();
            let page = page_from_frame(&frame, input.shown(), &config);
            (frame, page)
        };
        self.state.sync_lang_bar_mode(frame.mode);
        if frame.wake_after_ms > 0 {
            self.state.schedule(pic, frame.wake_after_ms);
        } else {
            self.state.cancel_wake();
        }
        let key = context_key(pic);
        apply_frame(
            pic,
            self.state.tid.get(),
            Rc::clone(&self.state),
            key,
            &frame,
            (!page.is_empty()).then_some(page),
        );
        Ok(BOOL::from(frame.handled))
    }

    fn handle_up(&self, pic: Option<&ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        let vk = resolve_vk((wparam.0 & 0xffff) as u16, lparam);
        let config = runtime().config();
        if config.voice {
            if let Some(voice_key) = VoiceKey::parse(&config.voice_key) {
                if vk == voice_key.vk {
                    if let Some(voice) = self.state.voice.borrow().as_ref() {
                        voice.key_up();
                    }
                    self.state.trigger_voice_poll();
                    return Ok(TRUE);
                }
            }
        }
        let Some(pic) = pic else {
            return Ok(FALSE);
        };
        let Some(symbol) = shift_keysym(vk) else {
            return Ok(FALSE);
        };
        ensure_input(&self.state);
        let mods = current_modifiers();
        let (frame, page) = {
            let mut input = self.state.input.borrow_mut();
            let Some(input) = input.as_mut() else {
                return Ok(FALSE);
            };
            let key = archtype_shell::input::make_key(
                symbol,
                mods.0,
                true,
                None,
                None,
                0,
                ((lparam.0 >> 16) & 0xff) as u32,
                false,
                now_ms(),
            );
            let frame = input.key(&key);
            let config = input.config().clone();
            let page = page_from_frame(&frame, input.shown(), &config);
            (frame, page)
        };
        self.state.sync_lang_bar_mode(frame.mode);
        if frame.wake_after_ms > 0 {
            self.state.schedule(pic, frame.wake_after_ms);
        } else {
            self.state.cancel_wake();
        }
        if frame.handled
            || frame.mode_changed
            || frame.commit.is_some()
            || !self.state.compositions.borrow().is_empty()
        {
            apply_frame(
                pic,
                self.state.tid.get(),
                Rc::clone(&self.state),
                context_key(pic),
                &frame,
                (!page.is_empty()).then_some(page),
            );
        }
        Ok(FALSE)
    }
}

impl ITfKeyEventSink_Impl for KeySink_Impl {
    fn OnSetFocus(&self, _foreground: BOOL) -> Result<()> {
        Ok(())
    }

    fn OnTestKeyDown(
        &self,
        pic: Option<&ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<BOOL> {
        catch_unwind(AssertUnwindSafe(|| {
            Ok(BOOL::from(self.this.test_key_down(pic, wparam, lparam)))
        }))
        .unwrap_or(Ok(FALSE))
    }

    fn OnTestKeyUp(
        &self,
        pic: Option<&ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<BOOL> {
        catch_unwind(AssertUnwindSafe(|| {
            Ok(BOOL::from(self.this.test_key_up(pic, wparam, lparam)))
        }))
        .unwrap_or(Ok(FALSE))
    }

    fn OnKeyDown(&self, pic: Option<&ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        catch_unwind(AssertUnwindSafe(|| {
            self.this.handle_down(pic, wparam, lparam)
        }))
        .unwrap_or(Ok(FALSE))
    }

    fn OnKeyUp(&self, pic: Option<&ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        catch_unwind(AssertUnwindSafe(|| {
            self.this.handle_up(pic, wparam, lparam)
        }))
        .unwrap_or(Ok(FALSE))
    }

    fn OnPreservedKey(
        &self,
        _pic: Option<&ITfContext>,
        _rguid: *const windows::core::GUID,
    ) -> Result<BOOL> {
        Ok(FALSE)
    }
}

fn ensure_input(state: &State) {
    if state.input.borrow().is_some() {
        return;
    }
    let runtime = runtime();
    let Some(engine) = runtime.engine() else {
        return;
    };
    let config = runtime.config();
    state.seen_config_gen.set(runtime.config_generation());
    let mut input = Input::attach(
        engine,
        Some(runtime.translator()),
        runtime.layout.clone(),
        config.clone(),
    );
    let available = archtype_shell::translate::translate_available(&config, &runtime.layout);
    let _ = input.apply_config(&config, available, false);
    state.sync_lang_bar_mode(input.mode());
    *state.input.borrow_mut() = Some(input);
}

enum EditKind {
    /// 编辑区（组合）显示还没选的字
    Preedit(Vec<u16>, usize),
    /// 上屏：替换组合，或直接插到光标处
    Commit(Vec<u16>, i32, bool),
    /// 丢掉组合（取消、切走）
    Cancel,
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Chinese => "中",
        Mode::English => "英",
        Mode::Translate => "译",
    }
}

/// 把一帧排到 TSF 的 edit session 里执行（TSF 只允许在 edit session 里改文本）。
fn apply_frame(
    context: &ITfContext,
    tid: u32,
    state: Rc<State>,
    key: isize,
    frame: &Frame,
    page: Option<Page>,
) {
    let kind = if let Some(commit) = &frame.commit {
        if commit.is_empty() && frame.cursor_delta == 0 && !frame.delete_next {
            if !frame.preedit.is_empty() {
                let mut boundary = frame.preedit_cursor.min(frame.preedit.len());
                while boundary > 0 && !frame.preedit.is_char_boundary(boundary) {
                    boundary -= 1;
                }
                EditKind::Preedit(
                    frame.preedit.encode_utf16().collect(),
                    utf16_len(&frame.preedit[..boundary]),
                )
            } else {
                EditKind::Cancel
            }
        } else {
            EditKind::Commit(
                commit.encode_utf16().collect(),
                frame.cursor_delta,
                frame.delete_next,
            )
        }
    } else if !frame.preedit.is_empty() {
        let mut boundary = frame.preedit_cursor.min(frame.preedit.len());
        while boundary > 0 && !frame.preedit.is_char_boundary(boundary) {
            boundary -= 1;
        }
        EditKind::Preedit(
            frame.preedit.encode_utf16().collect(),
            utf16_len(&frame.preedit[..boundary]),
        )
    } else {
        EditKind::Cancel
    };
    let mode_toast = frame
        .mode_changed
        .then(|| mode_label(frame.mode).to_string());
    let session: ITfEditSession = FrameEditSession {
        context: context.clone(),
        state,
        key,
        kind,
        page,
        mode_toast,
        tid,
    }
    .into();
    // 用 ASYNCDONTCARE：文档锁空闲时同步执行，宿主暂时持锁时（Word/Electron/WPF 常见）
    // 自动排队异步执行，不再被 TSF 直接拒掉导致吞字或丢上屏。
    let flags = TF_CONTEXT_EDIT_CONTEXT_FLAGS(TF_ES_ASYNCDONTCARE.0 | TF_ES_READWRITE.0);
    unsafe {
        let _ = context.RequestEditSession(tid, &session, flags);
    }
}

/// 安全设置 TSF 选区并释放 `ManuallyDrop<Option<ITfRange>>`，防止 COM 引用泄漏。
unsafe fn set_selection(context: &ITfContext, ec: u32, range: ITfRange) -> Result<()> {
    let mut selection = [TF_SELECTION {
        range: std::mem::ManuallyDrop::new(Some(range)),
        style: TF_SELECTIONSTYLE {
            ase: TF_AE_NONE,
            fInterimChar: FALSE,
        },
    }];
    let result = context.SetSelection(ec, &selection);
    // SetSelection 只借用 range，不会接管所有权，必须显式释放 ManuallyDrop 里的 COM 引用
    drop(std::mem::ManuallyDrop::take(&mut selection[0].range));
    result
}

/// 给组合范围打上/清除预编辑下划线属性（`GUID_PROP_ATTRIBUTE`）。
unsafe fn apply_display_attr(context: &ITfContext, ec: u32, range: &ITfRange, atom: u32) {
    if atom == 0 {
        return;
    }
    if let Ok(prop) = context.GetProperty(&GUID_PROP_ATTRIBUTE) {
        let value = VARIANT::from(atom as i32);
        let _ = prop.SetValue(ec, range, &value);
    }
}

unsafe fn clear_display_attr(context: &ITfContext, ec: u32, range: &ITfRange) {
    if let Ok(prop) = context.GetProperty(&GUID_PROP_ATTRIBUTE) {
        let _ = prop.Clear(ec, range);
    }
}

#[implement(ITfEditSession)]
struct FrameEditSession {
    context: ITfContext,
    state: Rc<State>,
    key: isize,
    kind: EditKind,
    page: Option<Page>,
    mode_toast: Option<String>,
    tid: u32,
}

impl ITfEditSession_Impl for FrameEditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| self.this.run(ec))).unwrap_or_else(|_| Err(E_FAIL.into()))
    }
}

impl FrameEditSession {
    fn run(&self, ec: u32) -> Result<()> {
        match &self.kind {
            EditKind::Preedit(text, caret) => {
                let existing = self.state.compositions.borrow().get(&self.key).cloned();
                let composition = match existing {
                    Some(composition) => composition,
                    None => {
                        let composition =
                            start_composition(&self.context, &self.state, self.key, ec)?;
                        self.state
                            .compositions
                            .borrow_mut()
                            .insert(self.key, composition.clone());
                        composition
                    }
                };
                let range = unsafe { composition.GetRange() }?;
                unsafe {
                    range.SetText(ec, 0, text)?;
                    apply_display_attr(
                        &self.context,
                        ec,
                        &range,
                        self.state.display_attr_atom.get(),
                    );
                    let caret_range = range.Clone()?;
                    caret_range.Collapse(ec, TF_ANCHOR_END)?;
                    let mut moved = 0i32;
                    let delta = (*caret as i32 - text.len() as i32).min(0);
                    if delta != 0 {
                        caret_range.ShiftEnd(ec, delta, &mut moved, std::ptr::null())?;
                        caret_range.Collapse(ec, TF_ANCHOR_END)?;
                    }
                    set_selection(&self.context, ec, caret_range)?;
                }
            }
            EditKind::Commit(text, delta, delete_next) => {
                let composition = self.state.compositions.borrow_mut().remove(&self.key);
                self.state.composition_sinks.borrow_mut().remove(&self.key);
                let selection = match composition {
                    Some(composition) => {
                        let range = unsafe { composition.GetRange() }?;
                        unsafe {
                            clear_display_attr(&self.context, ec, &range);
                            range.SetText(ec, 0, text)?;
                            composition.EndComposition(ec)?;
                        }
                        Some(range)
                    }
                    None => unsafe {
                        if !text.is_empty() {
                            let insert: ITfInsertAtSelection = self.context.cast()?;
                            insert.InsertTextAtSelection(ec, TF_IAS_NOQUERY, text)?;
                        }
                        let mut fetched: [TF_SELECTION; 1] = std::mem::zeroed();
                        let mut count = 0u32;
                        self.context.GetSelection(ec, 0, &mut fetched, &mut count)?;
                        std::mem::ManuallyDrop::take(&mut fetched[0].range)
                    },
                };
                if let Some(range) = selection {
                    unsafe {
                        // 上屏后始终把选区折叠到末尾，避免新上屏的字保持选中高亮态
                        range.Collapse(ec, TF_ANCHOR_END)?;
                        if *delete_next {
                            let mut changed = 0i32;
                            range.ShiftEnd(ec, 1, &mut changed, std::ptr::null())?;
                            if changed != 0 {
                                range.SetText(ec, 0, &[])?;
                            }
                            range.Collapse(ec, TF_ANCHOR_START)?;
                        }
                        if *delta != 0 {
                            let mut changed = 0i32;
                            range.ShiftEnd(ec, *delta, &mut changed, std::ptr::null())?;
                            range.Collapse(ec, TF_ANCHOR_END)?;
                        }
                        set_selection(&self.context, ec, range)?;
                    }
                }
            }
            EditKind::Cancel => {
                let composition = self.state.compositions.borrow_mut().remove(&self.key);
                self.state.composition_sinks.borrow_mut().remove(&self.key);
                if let Some(composition) = composition {
                    let range = unsafe { composition.GetRange() }?;
                    unsafe {
                        clear_display_attr(&self.context, ec, &range);
                        range.SetText(ec, 0, &[])?;
                        composition.EndComposition(ec)?;
                        range.Collapse(ec, TF_ANCHOR_START)?;
                        set_selection(&self.context, ec, range)?;
                    }
                }
            }
        }
        match &self.page {
            Some(page) => {
                let caret = caret_rect_with_fallback(&self.context, ec, &self.state);
                self.state.last_caret.set(caret);
                let state = Rc::clone(&self.state);
                let context = self.context.clone();
                let tid = self.tid;
                let key = self.key;
                let on_action: Box<dyn Fn(crate::candidate_window::CandidateAction)> =
                    Box::new(move |action| {
                        handle_candidate_action(&state, &context, tid, key, action);
                    });
                crate::candidate_window::show(page, caret, on_action);
            }
            None => crate::candidate_window::hide(),
        }
        if let Some(toast) = &self.mode_toast {
            let caret = caret_rect_with_fallback(&self.context, ec, &self.state);
            self.state.last_caret.set(caret);
            crate::candidate_window::show_mode_toast(toast, caret);
        }
        Ok(())
    }
}

/// 候选框鼠标操作（点击候选、上一页、下一页）：重新应用一帧。
fn handle_candidate_action(
    state: &Rc<State>,
    context: &ITfContext,
    tid: u32,
    key: isize,
    action: crate::candidate_window::CandidateAction,
) {
    let (frame, page) = {
        let mut input = state.input.borrow_mut();
        let Some(input) = input.as_mut() else {
            return;
        };
        let frame = match action {
            crate::candidate_window::CandidateAction::Click(index) => input.select(index),
            crate::candidate_window::CandidateAction::PrevPage => {
                let mut k = archtype_shell::input::make_key(
                    archtype_core::session::keysym::PAGE_UP,
                    0,
                    false,
                    None,
                    None,
                    0,
                    0,
                    false,
                    now_ms(),
                );
                k.action = KeyAction::PrevPage;
                input.key(&k)
            }
            crate::candidate_window::CandidateAction::NextPage => {
                let mut k = archtype_shell::input::make_key(
                    archtype_core::session::keysym::PAGE_DOWN,
                    0,
                    false,
                    None,
                    None,
                    0,
                    0,
                    false,
                    now_ms(),
                );
                k.action = KeyAction::NextPage;
                input.key(&k)
            }
        };
        let config = input.config().clone();
        let page = page_from_frame(&frame, input.shown(), &config);
        (frame, page)
    };
    state.sync_lang_bar_mode(frame.mode);
    if frame.wake_after_ms > 0 {
        state.schedule(context, frame.wake_after_ms);
    }
    let page = (!page.is_empty()).then_some(page);
    apply_frame(context, tid, Rc::clone(state), key, &frame, page);
}

fn rect_non_empty(r: &windows::Win32::Foundation::RECT) -> bool {
    r.left != 0 || r.top != 0 || r.right != 0 || r.bottom != 0
}

/// 光标在屏幕上的矩形（物理像素），候选窗口按它定位。
/// 依次尝试：1) TSF `GetTextExt`；2) `GetScreenExt`；3) Win32 `GetGUIThreadInfo` 脱字符；
/// 4) 上一次有效光标位置；5) 鼠标当前位置。确保在 Chromium/Electron/VS Code/终端里不消失也不跳到 (0,0)。
fn caret_rect_with_fallback(
    context: &ITfContext,
    ec: u32,
    state: &State,
) -> windows::Win32::Foundation::RECT {
    if let Ok(r) = caret_rect(context, ec) {
        if rect_non_empty(&r) {
            return r;
        }
    }
    if let Ok(view) = unsafe { context.GetActiveView() } {
        if let Ok(screen) = unsafe { view.GetScreenExt() } {
            if rect_non_empty(&screen) {
                return windows::Win32::Foundation::RECT {
                    left: screen.left + 12,
                    top: screen.bottom.saturating_sub(28),
                    right: screen.left + 14,
                    bottom: screen.bottom.saturating_sub(8),
                };
            }
        }
    }
    fallback_caret_rect(state)
}

fn fallback_caret_rect(state: &State) -> windows::Win32::Foundation::RECT {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetGUIThreadInfo, GUITHREADINFO};
    unsafe {
        let mut gui = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(0, &mut gui).is_ok()
            && !gui.hwndCaret.is_invalid()
            && rect_non_empty(&gui.rcCaret)
        {
            let mut tl = POINT {
                x: gui.rcCaret.left,
                y: gui.rcCaret.top,
            };
            let mut br = POINT {
                x: gui.rcCaret.right,
                y: gui.rcCaret.bottom,
            };
            if ClientToScreen(gui.hwndCaret, &mut tl).as_bool()
                && ClientToScreen(gui.hwndCaret, &mut br).as_bool()
            {
                return RECT {
                    left: tl.x,
                    top: tl.y,
                    right: br.x,
                    bottom: br.y,
                };
            }
        }
    }
    let last = state.last_caret.get();
    if rect_non_empty(&last) {
        return last;
    }
    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    RECT {
        left: pt.x,
        top: pt.y,
        right: pt.x + 2,
        bottom: pt.y + 20,
    }
}

/// 光标在屏幕上的矩形（物理像素），候选窗口按它定位（调用后及时释放 `ManuallyDrop` COM 引用）。
fn caret_rect(context: &ITfContext, ec: u32) -> Result<windows::Win32::Foundation::RECT> {
    unsafe {
        let mut selection: [TF_SELECTION; 1] = std::mem::zeroed();
        let mut fetched = 0u32;
        context.GetSelection(ec, 0, &mut selection, &mut fetched)?;
        let range = std::mem::ManuallyDrop::take(&mut selection[0].range)
            .ok_or_else(|| windows::core::Error::from_hresult(E_FAIL))?;
        let view = context.GetActiveView()?;
        let mut rect = windows::Win32::Foundation::RECT::default();
        let mut clipped = windows::Win32::Foundation::BOOL::default();
        view.GetTextExt(ec, &range, &mut rect, &mut clipped)?;
        Ok(rect)
    }
}

/// 在光标处开始一个空组合（编辑区）。
fn start_composition(
    context: &ITfContext,
    state: &Rc<State>,
    key: isize,
    ec: u32,
) -> Result<ITfComposition> {
    unsafe {
        let mut selection: [TF_SELECTION; 1] = std::mem::zeroed();
        let mut fetched = 0u32;
        context.GetSelection(ec, 0, &mut selection, &mut fetched)?;
        let range = std::mem::ManuallyDrop::take(&mut selection[0].range)
            .ok_or_else(|| windows::core::Error::from_hresult(E_FAIL))?;

        let sink: ITfCompositionSink = CompositionSink {
            state: Rc::clone(state),
            key,
        }
        .into();
        state
            .composition_sinks
            .borrow_mut()
            .insert(key, sink.clone());
        let context_composition: ITfContextComposition = context.cast()?;
        context_composition.StartComposition(ec, &range, &sink)
    }
}

/// 密码框探测：在同步 edit session 里读 `GUID_PROP_INPUTSCOPE`，看有没有 `IS_PASSWORD`。
#[implement(ITfEditSession)]
struct ProbePassword {
    context: ITfContext,
    state: Rc<State>,
}

impl ITfEditSession_Impl for ProbePassword_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            let this = &self.this;
            unsafe {
                let mut selection: [TF_SELECTION; 1] = std::mem::zeroed();
                let mut fetched = 0u32;
                this.context
                    .GetSelection(ec, 0, &mut selection, &mut fetched)?;
                if let Some(range) = std::mem::ManuallyDrop::take(&mut selection[0].range) {
                    this.state
                        .password
                        .set(input_scope_password(&this.context, ec, &range));
                }
            }
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }
}

fn probe_password(context: &ITfContext, state: &Rc<State>) -> bool {
    state.password.set(false);
    let session: ITfEditSession = ProbePassword {
        context: context.clone(),
        state: Rc::clone(state),
    }
    .into();
    let flags = TF_CONTEXT_EDIT_CONTEXT_FLAGS(TF_ES_SYNC.0 | TF_ES_READ.0);
    unsafe {
        let _ = context.RequestEditSession(state.tid.get(), &session, flags);
    }
    state.password.get()
}

/// `GUID_PROP_INPUTSCOPE` 里有没有 `IS_PASSWORD`。
unsafe fn input_scope_password(context: &ITfContext, ec: u32, range: &ITfRange) -> bool {
    let Ok(property) = context.GetProperty(&GUID_PROP_INPUTSCOPE) else {
        return false;
    };
    let Ok(value) = property.GetValue(ec, range) else {
        return false;
    };
    let Ok(unknown) = windows::core::IUnknown::try_from(&value) else {
        return false;
    };
    let Ok(scope) = unknown.cast::<ITfInputScope>() else {
        return false;
    };
    let mut scopes: *mut InputScope = std::ptr::null_mut();
    let mut count = 0u32;
    if scope.GetInputScopes(&mut scopes, &mut count).is_err() {
        return false;
    }
    let mut password = false;
    if !scopes.is_null() {
        for index in 0..count as usize {
            if *scopes.add(index) == IS_PASSWORD {
                password = true;
                break;
            }
        }
        CoTaskMemFree(Some(scopes as *const std::ffi::c_void));
    }
    password
}

fn mode_request_path() -> std::path::PathBuf {
    crate::paths::support_dir().join("mode-request")
}

/// 第一次按语音键时建句柄（模型在 `%APPDATA%\ArchType\wtlocal`）。
fn ensure_voice(state: &State) {
    if state.voice.borrow().is_some() {
        return;
    }
    let dir = crate::paths::support_dir().join("wtlocal");
    if let Some(voice) = Voice::new(&dir) {
        voice.set_device("");
        *state.voice.borrow_mut() = Some(voice);
    }
}

/// 50ms 定时器：推进语音状态机，显示提示 / 上屏结果。
unsafe extern "system" fn voice_timer(_hwnd: HWND, _msg: u32, _id: usize, _time: u32) {
    let Some(state) = VOICE_STATE.with(|slot| slot.borrow().clone()) else {
        return;
    };
    // 命令行 `archtype --mode zh|en|translate|toggle`：读一次请求文件就删
    if let Ok(text) = std::fs::read_to_string(mode_request_path()) {
        let _ = std::fs::remove_file(mode_request_path());
        ensure_input(&state);
        let current = state.input.borrow().as_ref().map(|input| input.mode());
        let target = match text.trim() {
            "zh" => Some(Mode::Chinese),
            "en" => Some(Mode::English),
            "translate" => Some(Mode::Translate),
            "toggle" => Some(match current {
                Some(Mode::Chinese) => Mode::English,
                Some(Mode::English) => Mode::Chinese,
                _ => Mode::Chinese,
            }),
            _ => None,
        };
        if let Some(target) = target {
            if let Some(context) = state.last_context.borrow().clone() {
                let (frame, page) = {
                    let mut input = state.input.borrow_mut();
                    match input.as_mut() {
                        Some(input) => {
                            let frame = input.set_mode(target);
                            let config = input.config().clone();
                            let page = page_from_frame(&frame, input.shown(), &config);
                            (frame, page)
                        }
                        None => return,
                    }
                };
                state.sync_lang_bar_mode(frame.mode);
                if frame.wake_after_ms > 0 {
                    state.schedule(&context, frame.wake_after_ms);
                }
                let page = (!page.is_empty()).then_some(page);
                let key = Interface::as_raw(&context) as isize;
                apply_frame(
                    &context,
                    state.tid.get(),
                    Rc::clone(&state),
                    key,
                    &frame,
                    page,
                );
            }
        }
    }
    let phase = {
        let voice = state.voice.borrow();
        match voice.as_ref() {
            Some(voice) => voice.poll(),
            None => return,
        }
    };
    match phase {
        VOICE_LISTENING => {
            let level = state
                .voice
                .borrow()
                .as_ref()
                .map(|voice| voice.level())
                .unwrap_or(0);
            let wave = archtype_shell::keys::voice_wave(&[level]);
            show_hint(&state, &format!("正在听… {wave}"));
        }
        VOICE_RECOGNIZING => show_hint(&state, "识别中…"),
        VOICE_RESULT => {
            let text = state
                .voice
                .borrow()
                .as_ref()
                .map(|voice| voice.text())
                .unwrap_or_default();
            if let Some(voice) = state.voice.borrow().as_ref() {
                voice.cancel();
            }
            hide_hint(&state);
            if !text.is_empty() {
                commit_voice(&state, &text);
            }
        }
        VOICE_ERROR => {
            let text = state
                .voice
                .borrow()
                .as_ref()
                .map(|voice| voice.text())
                .unwrap_or_default();
            show_hint(&state, &text);
            if let Some(voice) = state.voice.borrow().as_ref() {
                voice.cancel();
            }
        }
        _ => {
            if state.hint_shown.get() {
                hide_hint(&state);
            }
        }
    }
}

fn cancel_voice_hint(state: &State) {
    if !matches!(
        state.voice.borrow().as_ref().map(Voice::poll),
        Some(VOICE_LISTENING | VOICE_RECOGNIZING)
    ) {
        hide_hint(state);
    }
}

fn show_hint(state: &State, text: &str) {
    let page = archtype_shell::view::voice_hint_page(text, runtime().config().candidate_font_size);
    crate::candidate_window::show(&page, fallback_caret_rect(state), Box::new(|_| {}));
    state.hint_shown.set(true);
}

fn hide_hint(state: &State) {
    crate::candidate_window::hide();
    state.hint_shown.set(false);
}

fn commit_voice(state: &Rc<State>, text: &str) {
    let context = state.last_context.borrow().clone();
    let Some(context) = context else {
        return;
    };
    let key = Interface::as_raw(&context) as isize;
    let frame = Frame {
        commit: Some(text.to_string()),
        handled: true,
        ..Default::default()
    };
    apply_frame(
        &context,
        state.tid.get(),
        Rc::clone(state),
        key,
        &frame,
        None,
    );
}

/// 组合被 TSF 外部结束（用户点别处、切走）：清掉组合、重置输入会话并隐藏候选窗。
#[implement(ITfCompositionSink)]
struct CompositionSink {
    state: Rc<State>,
    key: isize,
}

impl ITfCompositionSink_Impl for CompositionSink_Impl {
    fn OnCompositionTerminated(
        &self,
        _ec: u32,
        _composition: Option<&ITfComposition>,
    ) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            let this = &self.this;
            this.state.compositions.borrow_mut().remove(&this.key);
            this.state.composition_sinks.borrow_mut().remove(&this.key);
            if let Some(input) = this.state.input.borrow_mut().as_mut() {
                let _ = input.reset(false);
            }
            this.state.cancel_wake();
            crate::candidate_window::hide();
            crate::candidate_window::hide_mode_toast();
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }
}

/// 把 TSF 传来的通用修饰键 VK（`VK_SHIFT`/`VK_CONTROL`/`VK_MENU`）按扫描码和扩展位还原为左右键 VK。
fn resolve_vk(vk: u16, lparam: LPARAM) -> u16 {
    let scan = ((lparam.0 >> 16) & 0xff) as u32;
    let extended = (lparam.0 & (1 << 24)) != 0;
    match vk {
        0x10 => {
            // VK_SHIFT → VK_LSHIFT (0xA0) / VK_RSHIFT (0xA1)
            let mapped = unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK_EX) } as u16;
            if mapped == virtual_key::LSHIFT || mapped == virtual_key::RSHIFT {
                mapped
            } else {
                virtual_key::LSHIFT
            }
        }
        0x11 => {
            if extended {
                virtual_key::RCONTROL
            } else {
                virtual_key::LCONTROL
            }
        }
        0x12 => {
            if extended {
                virtual_key::RMENU
            } else {
                virtual_key::LMENU
            }
        }
        other => other,
    }
}

/// 当前修饰键（左右 Alt/Ctrl 都算同一个位）。
fn current_modifiers() -> Modifiers {
    let down = |vk: i32| unsafe { GetKeyState(vk) < 0 };
    let mut modifiers = Modifiers::NONE;
    if down(0x10) {
        modifiers.0 |= Modifiers::SHIFT.0;
    }
    if unsafe { GetKeyState(0x14) & 1 != 0 } {
        modifiers.0 |= Modifiers::CAPS.0;
    }
    if down(0x11) {
        modifiers.0 |= Modifiers::CTRL.0;
    }
    if down(0x12) {
        modifiers.0 |= Modifiers::ALT.0;
    }
    if down(0x5b) || down(0x5c) {
        modifiers.0 |= Modifiers::SUPER.0;
    }
    modifiers
}

/// `ToUnicodeEx` 取这次按键打出的字符（用当前线程 HKL、原始扫描码、wFlags=0x4 不破坏死键状态）。
fn key_characters(vk: u16, lparam: LPARAM) -> Option<String> {
    let mut state = [0u8; 256];
    let mut buf = [0u16; 8];
    unsafe {
        if GetKeyboardState(&mut state).is_err() {
            return None;
        }
        let layout = GetKeyboardLayout(0);
        let scan = ((lparam.0 >> 16) & 0xff) as u32;
        // wFlags = 0x4 (Win10 1607+): 不改变系统死键状态
        let count = ToUnicodeEx(u32::from(vk), scan, &state, &mut buf, 0x4, layout);
        if count <= 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..count as usize]))
    }
}

fn shift_keysym(vk: u16) -> Option<u32> {
    match vk {
        virtual_key::LSHIFT => Some(keysym::SHIFT_L),
        virtual_key::RSHIFT => Some(keysym::SHIFT_R),
        _ => None,
    }
}

/// 非组合态下不需要 ArchType 干预的纯功能键、导航键和修饰键。
fn is_passthrough_vk_when_idle(vk: u16) -> bool {
    matches!(
        vk,
        0x08..=0x09 // BACK, TAB
        | 0x0D // RETURN
        | 0x10..=0x14 // SHIFT, CTRL, ALT, PAUSE, CAPITAL
        | 0x1B // ESCAPE
        | 0x20..=0x2E // SPACE, PGUP/DN, END, HOME, ARROWS, PRINT, INS, DEL
        | 0x5B..=0x5D // LWIN, RWIN, APPS
        | 0x70..=0x87 // F1..F24
        | 0x90..=0x91 // NUMLOCK, SCROLL
        | 0xA0..=0xA5 // L/R SHIFT, CTRL, MENU
    )
}

/// 侧效应无关地检查按键是否命中配置里的 ArchType 快捷键（供 `OnTestKeyDown` 判断是否拦截）。
fn matches_archtype_shortcut(
    config: &archtype_shell::config::Config,
    vk: u16,
    mods: Modifiers,
) -> bool {
    let Some(sym) = vk_to_shortcut_keysym(vk) else {
        return false;
    };
    let key = KeyInput::key(sym, mods);
    [
        config.emoji_key,
        config.toggle_key,
        config.translate_mode_key,
    ]
    .into_iter()
    .flatten()
    .any(|sc| sc.matches(key))
}

fn vk_to_shortcut_keysym(vk: u16) -> Option<u32> {
    match vk {
        0x20 => Some(u32::from(b' ')),
        0x09 => Some(keysym::TAB),
        0x0D => Some(keysym::RETURN),
        0x1B => Some(keysym::ESCAPE),
        0x08 => Some(keysym::BACKSPACE),
        0x2E => Some(keysym::DELETE),
        0x41..=0x5A => Some(u32::from(vk + 32)), // 'a'..='z'
        0x30..=0x39 => Some(u32::from(vk)),      // '0'..='9'
        0xBA => Some(u32::from(b';')),
        0xBB => Some(u32::from(b'=')),
        0xBC => Some(u32::from(b',')),
        0xBD => Some(u32::from(b'-')),
        0xBE => Some(u32::from(b'.')),
        0xBF => Some(u32::from(b'/')),
        0xC0 => Some(u32::from(b'`')),
        0xDB => Some(u32::from(b'[')),
        0xDC => Some(u32::from(b'\\')),
        0xDD => Some(u32::from(b']')),
        0xDE => Some(u32::from(b'\'')),
        _ => None,
    }
}

/// COM 类工厂：TSF 通过它创建文本服务。
#[implement(windows::Win32::System::Com::IClassFactory)]
pub struct Factory;

impl windows::Win32::System::Com::IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        _outer: Option<&windows::core::IUnknown>,
        riid: *const windows::core::GUID,
        ppv: *mut *mut std::ffi::c_void,
    ) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            if riid.is_null() || ppv.is_null() {
                return Err(E_INVALIDARG.into());
            }
            let service: ITfTextInputProcessorEx = TextService::new().into();
            unsafe { service.query(riid, ppv).ok() }
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}
