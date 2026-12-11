//! TSF 文本服务：激活/停用、键事件 → 会话 → 组合/上屏、预编辑下划线、焦点同步与任务栏图标。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::{LazyLock, Once};

use archtype_core::session::{key_hints, Frame, KeyAction, Mode, Panel};
use archtype_shell::config::{InitialMode, WindowMode};
use archtype_shell::input::Input;
use archtype_shell::keys::win::{translate_key_down_ex, virtual_key, VoiceKey};
use archtype_shell::keys::{keysym, KeyInput, Modifiers};
use archtype_shell::panel::Page;
use archtype_shell::runtime::Runtime;
use archtype_shell::view::page_from_frame;
use archtype_shell::voice::{Voice, VOICE_ERROR, VOICE_LISTENING, VOICE_RECOGNIZING, VOICE_RESULT};
use archtype_shell::window_mode::WindowFocus;
use windows::core::{implement, w, Interface, Result, GUID, VARIANT};
use windows::Win32::Foundation::{
    BOOL, E_FAIL, E_INVALIDARG, FALSE, HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, GetKeyboardLayout, GetKeyboardState, MapVirtualKeyW, ToUnicodeEx,
    MAPVK_VSC_TO_VK_EX,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, IEnumTfDisplayAttributeInfo, ITfCategoryMgr, ITfCompartmentMgr,
    ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl, ITfContext, ITfContextComposition,
    ITfDisplayAttributeInfo, ITfDisplayAttributeProvider, ITfDisplayAttributeProvider_Impl,
    ITfDocumentMgr, ITfEditSession, ITfEditSession_Impl, ITfInputScope, ITfInsertAtSelection,
    ITfKeyEventSink, ITfKeyEventSink_Impl, ITfKeystrokeMgr, ITfLangBarItem, ITfLangBarItemMgr,
    ITfRange, ITfSource, ITfTextInputProcessorEx, ITfTextInputProcessorEx_Impl,
    ITfTextInputProcessor_Impl, ITfThreadMgr, ITfThreadMgrEventSink, ITfThreadMgrEventSink_Impl,
    InputScope, GUID_COMPARTMENT_KEYBOARD_DISABLED, GUID_PROP_ATTRIBUTE, GUID_PROP_INPUTSCOPE,
    INSERT_TEXT_AT_SELECTION_FLAGS, IS_ALPHANUMERIC_PIN, IS_ALPHANUMERIC_PIN_SET,
    IS_EMAIL_SMTPEMAILADDRESS, IS_NUMERIC_PASSWORD, IS_NUMERIC_PIN, IS_PASSWORD, IS_URL,
    TF_AE_NONE, TF_ANCHOR_END, TF_ANCHOR_START, TF_CONTEXT_EDIT_CONTEXT_FLAGS, TF_ES_ASYNCDONTCARE,
    TF_ES_READ, TF_ES_READWRITE, TF_ES_SYNC, TF_INVALID_COOKIE, TF_SELECTION, TF_SELECTIONSTYLE,
    TS_SD_READONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetWindowLongW, KillTimer, PostMessageW, SetTimer, GWL_STYLE, HWND_MESSAGE,
    WM_ACTIVATEAPP, WM_QUIT, WM_TIMER,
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
    /// 语音波形 6 帧滑动窗口
    voice_levels: RefCell<Vec<i32>>,
    /// 语音错误提示停留截止时间（ms），0 表示不在停留中
    voice_error_until_ms: Cell<u64>,
    /// 语音轮询定时器是否在跑（空闲时不跑，零 CPU 唤醒）
    voice_timer_active: Cell<bool>,
    /// 最近一次按键/聚焦时的输入框（语音结果和任务栏切换要上屏/作用于这里）
    last_context: RefCell<Option<ITfContext>>,
    /// 最近一次拿到的光标矩形（语音提示用）
    last_caret: Cell<RECT>,
    /// 候选窗口现在显示的是不是语音提示
    hint_shown: Cell<bool>,
    /// 上一次同步上下文探测的结果（密码框、只读、URL/邮箱、光标前后字符）
    probe: Cell<ContextProbe>,
    /// 窗口切换追踪（`WindowMode` / `InitialMode`）
    window_focus: RefCell<WindowFocus>,
    initial_mode_done: Cell<bool>,
    /// `ensure_input` 尚未建立时由 `apply_window_mode_on_focus` 暂存的目标模式
    pending_mode: Cell<Option<Mode>>,
    /// 上次采样剪贴板时的序号（无变化不读剪贴板）
    clipboard_seq: Cell<u32>,
    /// message-only 窗口；TSF 回调、定时器和任务栏按钮都投递到它
    message_window: Cell<HWND>,
    /// 当前正在等 wake_after_ms 的输入框
    active_context: RefCell<Option<ITfContext>>,
    wake_deadline_ms: Cell<u64>,
    /// Shift 按住期间是否触发了未拦截的修饰组合键（如 Shift+Alt / Shift+Win+S / Shift+Ctrl），避免松开误切中英
    shift_cancelled: Cell<bool>,
}

#[derive(Clone, Copy, Default)]
struct ContextProbe {
    sensitive: bool,
    no_auto_space: bool,
    readonly: bool,
    prev_char: Option<char>,
    next_char: Option<char>,
    has_surrounding: bool,
    has_next_char: bool,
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
            voice_levels: RefCell::new(Vec::with_capacity(6)),
            voice_error_until_ms: Cell::new(0),
            voice_timer_active: Cell::new(false),
            last_context: RefCell::new(None),
            last_caret: Cell::new(RECT::default()),
            hint_shown: Cell::new(false),
            probe: Cell::new(ContextProbe::default()),
            window_focus: RefCell::new(WindowFocus::new()),
            initial_mode_done: Cell::new(false),
            pending_mode: Cell::new(None),
            clipboard_seq: Cell::new(0),
            message_window: Cell::new(HWND::default()),
            active_context: RefCell::new(None),
            wake_deadline_ms: Cell::new(0),
            shift_cancelled: Cell::new(false),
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
        if self.voice_timer_active.get() {
            return;
        }
        let hwnd = self.message_window.get();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = SetTimer(hwnd, TIMER_VOICE, VOICE_TIMER_MS, None);
            }
            self.voice_timer_active.set(true);
        }
    }

    fn stop_voice_timer(&self) {
        if !self.voice_timer_active.replace(false) {
            return;
        }
        let hwnd = self.message_window.get();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(hwnd, TIMER_VOICE);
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
        // 先克隆出 Rc 并释放 RefCell 借用，防止 OnUpdate 回调重入。
        let inner = self.lang_bar_inner.borrow().clone();
        if let Some(inner) = inner {
            inner.set_mode(mode);
        }
    }

    fn clear_compositions(self: Rc<Self>) {
        let keys: Vec<isize> = self.compositions.borrow().keys().copied().collect();
        for key in keys {
            let active = self.active_context.borrow().clone();
            let Some(context) = active.filter(|c| context_key(c) == key) else {
                // 非当前活动上下文的陈旧条目：从表里移除，避免 CompositionSink -> Rc<State> 滞留
                self.compositions.borrow_mut().remove(&key);
                self.composition_sinks.borrow_mut().remove(&key);
                continue;
            };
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
    catch_unwind(AssertUnwindSafe(|| {
        let mode_msg = crate::win_util::mode_switch_message();
        if mode_msg != 0 && msg == mode_msg {
            if let Some(state) = SERVICE.with(|slot| slot.borrow().clone()) {
                apply_mode_code(&state, wparam.0);
            }
            return LRESULT(0);
        }
        match msg {
            WM_TIMER => {
                if let Some(state) = SERVICE.with(|slot| slot.borrow().clone()) {
                    match wparam.0 {
                        TIMER_VOICE => poll_voice(&state),
                        TIMER_WAKE => tick_context(&state),
                        _ => {}
                    }
                }
                LRESULT(0)
            }
            WM_ARCHTYPE_VOICE => {
                if let Some(state) = SERVICE.with(|slot| slot.borrow().clone()) {
                    if state.tid.get() as usize == wparam.0 {
                        poll_voice(&state);
                    }
                }
                LRESULT(0)
            }
            WM_ARCHTYPE_TOGGLE_MODE => {
                if let Some(state) = SERVICE.with(|slot| slot.borrow().clone()) {
                    apply_mode_code(&state, crate::win_util::MODE_CODE_TOGGLE);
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
        }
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

fn apply_mode_code(state: &Rc<State>, code: usize) {
    ensure_input(state);
    let current = state.input.borrow().as_ref().map(Input::mode);
    let target = match code {
        crate::win_util::MODE_CODE_ZH => Some(Mode::Chinese),
        crate::win_util::MODE_CODE_EN => Some(Mode::English),
        crate::win_util::MODE_CODE_TRANSLATE => Some(Mode::Translate),
        crate::win_util::MODE_CODE_TOGGLE => Some(match current {
            Some(Mode::Chinese) => Mode::English,
            _ => Mode::Chinese,
        }),
        _ => None,
    };
    let Some(target) = target else {
        return;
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

/// 获取 `ITfCategoryMgr`：优先 `CoCreateInstance`，在未初始化 COM 的宿主线程上回退到 `msctf.dll!TF_CreateCategoryMgr`。
fn create_category_mgr() -> Option<ITfCategoryMgr> {
    if let Ok(mgr) = unsafe {
        CoCreateInstance::<_, ITfCategoryMgr>(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)
    } {
        return Some(mgr);
    }
    unsafe {
        let module = windows::Win32::System::LibraryLoader::GetModuleHandleW(w!("msctf.dll"))
            .ok()
            .filter(|m| !m.is_invalid())?;
        let proc = windows::Win32::System::LibraryLoader::GetProcAddress(
            module,
            windows::core::s!("TF_CreateCategoryMgr"),
        )?;
        type TfCreateCategoryMgr =
            unsafe extern "system" fn(*mut Option<ITfCategoryMgr>) -> windows::core::HRESULT;
        let func: TfCreateCategoryMgr = std::mem::transmute(proc);
        let mut mgr: Option<ITfCategoryMgr> = None;
        if func(&mut mgr).is_ok() {
            mgr
        } else {
            None
        }
    }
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

        // 注册预编辑下划线属性 GUID → TfGuidAtom（COM-less 线程回退到 msctf.dll!TF_CreateCategoryMgr）
        if let Some(cat_mgr) = create_category_mgr() {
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
        // 语音定时器按需启动（仅在录音/识别/错误提示停留期间运行，空闲零唤醒）
        let _ = crate::win_util::mode_switch_message();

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
        crate::candidate_window::destroy();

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
        if let Some(inner) = self.state.lang_bar_inner.borrow_mut().take() {
            inner.clear_sink();
        }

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
        self.state.voice_timer_active.set(false);
        self.state.voice_error_until_ms.set(0);
        self.state.voice_levels.borrow_mut().clear();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(hwnd, TIMER_VOICE);
                let _ = KillTimer(hwnd, TIMER_WAKE);
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
            }
        }
        SERVICE.with(|slot| *slot.borrow_mut() = None);

        // 切走输入法时仅在有新学习改动时落盘（带跨线程互斥，避免与后台保存竞态）
        let runtime = runtime();
        if let Some(engine) = runtime.engine() {
            engine.save_learning_if_dirty(&runtime.layout);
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
            let config = runtime().config();
            if config.clipboard_history {
                crate::win_util::sample_clipboard_if_changed(&state.clipboard_seq);
            }
            apply_window_mode_on_focus(state, &config);
        }
        None => {
            *state.active_context.borrow_mut() = None;
        }
    }
}

/// 切到新窗口或首次聚焦时按 `InitialMode` / `WindowMode` 同步中英文模式。
fn apply_window_mode_on_focus(state: &State, config: &archtype_shell::config::Config) {
    let mut target: Option<Mode> = None;
    if !state.initial_mode_done.replace(true) {
        if let Some(key) = crate::win_util::foreground_window_key() {
            let _ = state.window_focus.borrow_mut().moved(&key);
        }
        target = match config.initial_mode {
            InitialMode::Chinese => Some(Mode::Chinese),
            InitialMode::English => Some(Mode::English),
            InitialMode::Last => None,
        };
    } else if let Some(key) = crate::win_util::foreground_window_key() {
        if state.window_focus.borrow_mut().moved(&key) {
            target = match config.window_mode {
                WindowMode::Chinese => Some(Mode::Chinese),
                WindowMode::English => Some(Mode::English),
                WindowMode::Same => None,
            };
        }
    }
    let Some(mode) = target else {
        return;
    };
    let synced = {
        let mut slot = state.input.borrow_mut();
        slot.as_mut().map(|input| input.set_mode(mode).mode)
    };
    if let Some(m) = synced {
        state.pending_mode.set(None);
        state.sync_lang_bar_mode(m);
    } else {
        state.pending_mode.set(Some(mode));
        state.sync_lang_bar_mode(mode);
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
                for problem in input.apply_config(&config, available, true) {
                    crate::win_util::log(&problem);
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
            if mods.contains(Modifiers::SHIFT) {
                self.state.shift_cancelled.set(true);
            }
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
            let repeat = lparam.0 & (1 << 30) != 0;
            let other_mod = mods.contains(Modifiers::CTRL)
                || mods.contains(Modifiers::ALT)
                || mods.contains(Modifiers::SUPER);
            if !repeat {
                self.state.shift_cancelled.set(other_mod);
            } else if other_mod {
                self.state.shift_cancelled.set(true);
            }
            return true;
        }

        // Shift 按住期间按下任何其他键（如 Shift+Alt / Shift+Ctrl / 英文态 Shift+字母）须取消本次 Shift 切换
        if mods.contains(Modifiers::SHIFT) {
            self.state.shift_cancelled.set(true);
        }

        let (active_ui, pending_pairs, mode) = {
            let input = self.state.input.borrow();
            match input.as_ref() {
                Some(input) => (
                    input.has_active_ui(),
                    input.has_pending_pairs(),
                    input.mode(),
                ),
                None => (false, false, Mode::Chinese),
            }
        };

        // 组词、表情面板、工具栏、互译原文或联想行显示中：除 Win+* 外都交给 OnKeyDown 处理
        if active_ui {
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

        // 自动配对括号内或刚上屏可退格撤销学习：会话要记账，但不必把所有键都认领。
        // 认领了又在 OnKeyDown 里返回 FALSE 的键，微信这类宿主会直接丢掉（issue #24：
        // 数字打不出、上屏后第一下回车不发送）。退格要撤销学习/成对删，必须经过会话；
        // 回车、数字、导航、英文态和 CapsLock 字母都直接交还宿主，只把待配对/撤销状态作废。
        if pending_pairs {
            if pending_key_claims(vk, mode, mods) {
                return true;
            }
            if let Some(input) = self.state.input.borrow_mut().as_mut() {
                input.discard_pending();
            }
            return false;
        }

        // 英文模式下普通按键全部直接放行
        if mode == Mode::English {
            return false;
        }

        // CapsLock 打开且不在组合中：字母键直接放行给宿主输出大写英文
        if mods.contains(Modifiers::CAPS) && (0x41..=0x5A).contains(&vk) {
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
        let extended = lparam.0 & (1 << 24) != 0;
        let scan = ((lparam.0 >> 16) & 0xff) as u32;

        // 语音键：按下即开始录，按需启动 50ms 轮询定时器
        let config = runtime().config();
        let is_voice_key = config.voice
            && VoiceKey::parse(&config.voice_key).is_some_and(|vk_cfg| vk == vk_cfg.vk);
        if is_voice_key {
            if !repeat {
                ensure_voice(&self.state);
                self.state.voice_levels.borrow_mut().clear();
                self.state.voice_error_until_ms.set(0);
                if let Some(voice) = self.state.voice.borrow().as_ref() {
                    voice.key_down();
                }
                self.state.start_voice_timer();
                self.state.trigger_voice_poll();
            }
            return Ok(TRUE);
        }
        // 录音/识别进行中按 Esc：主动取消本次语音并隐藏提示
        if vk == virtual_key::ESCAPE && self.state.voice_timer_active.get() {
            if let Some(voice) = self.state.voice.borrow().as_ref() {
                voice.cancel();
            }
            self.state.voice_levels.borrow_mut().clear();
            self.state.voice_error_until_ms.set(0);
            if self.state.hint_shown.get() {
                hide_hint(&self.state);
            }
            self.state.stop_voice_timer();
            return Ok(TRUE);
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

        // 一次同步只读 edit session 探测密码框/只读/URL/光标前后字符
        let probe = probe_context(pic, &self.state);
        if probe.readonly {
            return Ok(FALSE);
        }
        let sensitive = probe.sensitive;
        // 自动重复不算按键统计
        if !repeat {
            runtime().stats().record_key(vk, sensitive);
        }

        let mods = current_modifiers();
        let characters = key_characters(vk, lparam);
        let Some(translated) = translate_key_down_ex(vk, extended, characters.as_deref(), mods)
        else {
            // 打字途中遇到翻译不出来的键先吃掉，避免应用把光标挪出 composition。
            let active = self
                .state
                .input
                .borrow()
                .as_ref()
                .is_some_and(Input::has_active_ui);
            return Ok(BOOL::from(active));
        };

        // CapsLock 打开且未处于交互/组合态：普通字母键直通宿主输出大写英文
        let active_now = self
            .state
            .input
            .borrow()
            .as_ref()
            .is_some_and(Input::has_active_ui);
        if !active_now
            && mods.contains(Modifiers::CAPS)
            && !mods.contains(Modifiers::CTRL)
            && !mods.contains(Modifiers::ALT)
            && translated.is_letter()
        {
            return Ok(FALSE);
        }

        let emoji_hit = config.emoji_key.is_some_and(|sc| sc.matches(translated));
        let toggle_hit = config.toggle_key.is_some_and(|sc| sc.matches(translated));
        let translate_hit = config
            .translate_mode_key
            .is_some_and(|sc| sc.matches(translated));

        let mut hints = 0u32;
        if sensitive {
            hints |= key_hints::NO_LEARN | key_hints::NO_TRANSLATE | key_hints::NO_AUTO_SPACE;
        } else if probe.no_auto_space {
            hints |= key_hints::NO_AUTO_SPACE;
        }
        if probe.has_surrounding {
            hints |= key_hints::SURROUNDING;
        }
        if probe.has_next_char {
            hints |= key_hints::NEXT_CHAR;
        }

        let (frame, page) = {
            let mut input = self.state.input.borrow_mut();
            let Some(input) = input.as_mut() else {
                return Ok(FALSE);
            };
            let frame = if emoji_hit {
                input.toggle_emoji_panel()
            } else {
                let mut key = archtype_shell::input::make_key(
                    translated.keysym,
                    translated.modifiers.0,
                    false,
                    probe.prev_char,
                    probe.next_char,
                    hints,
                    if repeat { 0 } else { scan },
                    repeat,
                    now_ms(),
                );
                if toggle_hit {
                    key.action = KeyAction::ToggleMode;
                } else if translate_hit {
                    key.action = KeyAction::ToggleTranslate;
                } else if key.keysym == keysym::PAGE_UP {
                    key.action = KeyAction::PrevPage;
                } else if key.keysym == keysym::PAGE_DOWN {
                    key.action = KeyAction::NextPage;
                }
                input.key(&key)
            };
            if let Some(emoji) = input.last_choice_emoji() {
                archtype_core::recent_emoji::remember(&emoji);
            }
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
        if matches!(frame.panel, Panel::Tool) && config.clipboard_history {
            crate::win_util::sample_clipboard_if_changed(&self.state.clipboard_seq);
        }
        self.state.sync_lang_bar_mode(frame.mode);
        if frame.wake_after_ms > 0 {
            self.state.schedule(pic, frame.wake_after_ms);
        } else {
            self.state.cancel_wake();
        }
        let key = context_key(pic);
        let has_edit = frame.commit.is_some()
            || !frame.preedit.is_empty()
            || frame.cursor_delta != 0
            || frame.delete_next
            || frame.mode_changed
            || !page.is_empty()
            || !self.state.compositions.borrow().is_empty();
        if has_edit {
            apply_frame(
                pic,
                self.state.tid.get(),
                Rc::clone(&self.state),
                key,
                &frame,
                (!page.is_empty()).then_some(page),
            );
        } else {
            crate::candidate_window::hide();
        }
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
        let mut mods = current_modifiers();
        if self.state.shift_cancelled.replace(false) {
            // 带上 CTRL 位交给会话清理 shift_down，但不触发单按 Shift 切中英文
            mods.0 |= archtype_shell::keys::modifier::CTRL;
        }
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
        if frame.handled || frame.mode_changed || frame.commit.is_some() {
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
    fn OnSetFocus(&self, foreground: BOOL) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            if !foreground.as_bool() {
                self.this.state.cancel_wake();
                crate::candidate_window::hide();
                crate::candidate_window::hide_mode_toast();
                Rc::clone(&self.this.state).clear_compositions();
            }
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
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
    for problem in input.apply_config(&config, available, true) {
        crate::win_util::log(&problem);
    }
    if let Some(mode) = state.pending_mode.take() {
        let _ = input.set_mode(mode);
    } else if matches!(config.initial_mode, InitialMode::English) && !state.initial_mode_done.get()
    {
        let _ = input.set_mode(Mode::English);
    }
    let mode = input.mode();
    *state.input.borrow_mut() = Some(input);
    state.sync_lang_bar_mode(mode);
}

enum EditKind {
    /// 编辑区（组合）显示还没选的字
    Preedit(Vec<u16>, usize),
    /// 上屏：替换组合，或直接插到光标处
    Commit(Vec<u16>, i32, bool),
    /// 先上屏已选句首词，再把剩余未选拼音立刻写进新的编辑区组合
    CommitAndPreedit {
        commit: Vec<u16>,
        delta: i32,
        delete_next: bool,
        preedit: Vec<u16>,
        caret: usize,
    },
    /// 无新上屏文字，仅移动光标和/或删掉后一个字符（如在空配对括号 `（）` 中按退格）
    MoveAndDelete(i32, bool),
    /// 丢掉组合（取消、切走）
    Cancel,
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn encode_preedit(frame: &Frame) -> (Vec<u16>, usize) {
    let mut boundary = frame.preedit_cursor.min(frame.preedit.len());
    while boundary > 0 && !frame.preedit.is_char_boundary(boundary) {
        boundary -= 1;
    }
    (
        frame.preedit.encode_utf16().collect(),
        utf16_len(&frame.preedit[..boundary]),
    )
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
                let (preedit, caret) = encode_preedit(frame);
                EditKind::Preedit(preedit, caret)
            } else {
                EditKind::Cancel
            }
        } else if !frame.preedit.is_empty() {
            let (preedit, caret) = encode_preedit(frame);
            EditKind::CommitAndPreedit {
                commit: commit.encode_utf16().collect(),
                delta: frame.cursor_delta,
                delete_next: frame.delete_next,
                preedit,
                caret,
            }
        } else {
            EditKind::Commit(
                commit.encode_utf16().collect(),
                frame.cursor_delta,
                frame.delete_next,
            )
        }
    } else if !frame.preedit.is_empty() {
        let (preedit, caret) = encode_preedit(frame);
        EditKind::Preedit(preedit, caret)
    } else if frame.cursor_delta != 0 || frame.delete_next {
        EditKind::MoveAndDelete(frame.cursor_delta, frame.delete_next)
    } else {
        EditKind::Cancel
    };
    let mode_toast = frame
        .mode_changed
        .then(|| mode_label(frame.mode).to_string());
    let is_cancel = matches!(kind, EditKind::Cancel);
    let session: ITfEditSession = FrameEditSession {
        context: context.clone(),
        state: Rc::clone(&state),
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
    let req = unsafe { context.RequestEditSession(tid, &session, flags) };
    if req.is_err() && is_cancel {
        state.compositions.borrow_mut().remove(&key);
        state.composition_sinks.borrow_mut().remove(&key);
        crate::candidate_window::hide();
    }
}

/// 安全读取当前 TSF 选区（校验 `fetched > 0` 再接管 `ManuallyDrop` 里的 COM 引用，
/// 避免部分宿主在 `count == 0` 时留有未初始化内容）。
unsafe fn get_selection_range(context: &ITfContext, ec: u32) -> Result<Option<ITfRange>> {
    let mut selection: [TF_SELECTION; 1] = std::mem::zeroed();
    let mut fetched = 0u32;
    context.GetSelection(ec, 0, &mut selection, &mut fetched)?;
    if fetched == 0 {
        return Ok(None);
    }
    Ok(std::mem::ManuallyDrop::take(&mut selection[0].range))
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

/// 折叠选区并根据 `delete_next` / `delta` 调整光标位置。
unsafe fn finish_selection(
    context: &ITfContext,
    ec: u32,
    range: ITfRange,
    delta: i32,
    delete_next: bool,
) -> Result<()> {
    // 上屏后始终把选区折叠到末尾，避免新上屏的字保持选中高亮态
    range.Collapse(ec, TF_ANCHOR_END)?;
    if delete_next {
        let mut changed = 0i32;
        range.ShiftEnd(ec, 1, &mut changed, std::ptr::null())?;
        if changed != 0 {
            range.SetText(ec, 0, &[])?;
        }
        range.Collapse(ec, TF_ANCHOR_START)?;
    }
    if delta < 0 {
        let mut changed = 0i32;
        range.ShiftStart(ec, delta, &mut changed, std::ptr::null())?;
        range.Collapse(ec, TF_ANCHOR_START)?;
    } else if delta > 0 {
        let mut changed = 0i32;
        range.ShiftEnd(ec, delta, &mut changed, std::ptr::null())?;
        range.Collapse(ec, TF_ANCHOR_END)?;
    }
    set_selection(context, ec, range)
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
    fn write_preedit(&self, ec: u32, text: &[u16], caret: usize) -> Result<()> {
        let existing = self.state.compositions.borrow().get(&self.key).cloned();
        let composition = match existing {
            Some(composition) => composition,
            None => {
                let composition = start_composition(&self.context, &self.state, self.key, ec)?;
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
            let delta = (caret as i32 - text.len() as i32).min(0);
            if delta != 0 {
                caret_range.ShiftEnd(ec, delta, &mut moved, std::ptr::null())?;
                caret_range.Collapse(ec, TF_ANCHOR_END)?;
            }
            set_selection(&self.context, ec, caret_range)?;
        }
        Ok(())
    }

    fn write_commit(&self, ec: u32, text: &[u16], delta: i32, delete_next: bool) -> Result<()> {
        let composition = self.state.compositions.borrow_mut().remove(&self.key);
        self.state.composition_sinks.borrow_mut().remove(&self.key);
        let needs_post_adjust = delete_next || delta != 0;
        let selection = match composition {
            Some(composition) => {
                let range = unsafe { composition.GetRange() }?;
                unsafe {
                    clear_display_attr(&self.context, ec, &range);
                    let set_res = range.SetText(ec, 0, text);
                    // 在 EndComposition 之前先把选区折叠到上屏末尾，避免 EndComposition 后
                    // 某些宿主（Word/Chromium/微信）让组合 range 失效。
                    if set_res.is_ok() {
                        if let Ok(caret) = range.Clone() {
                            if caret.Collapse(ec, TF_ANCHOR_END).is_ok() {
                                let _ = set_selection(&self.context, ec, caret);
                            }
                        }
                    }
                    let end_res = composition.EndComposition(ec);
                    set_res?;
                    end_res?;
                }
                if needs_post_adjust {
                    unsafe { get_selection_range(&self.context, ec).ok().flatten() }
                } else {
                    None
                }
            }
            None => {
                if !text.is_empty() {
                    // 非组合态直接上屏（如中文标点、语音结果）：
                    // 优先走短生命周期的 StartComposition -> SetText -> EndComposition，与拼音上屏一致：
                    // 1) 绝不传 TF_IAS_NOQUERY：该标志会让 msctf.dll 给宿主 ITextStoreACP::InsertTextAtSelection
                    //    传空指针 pacpStart/pacpEnd，未判空的宿主（如微信、部分终端）会直接 0xC0000005 崩溃，
                    //    且 windows-rs 期望非空 ppRange 会返回 E_POINTER；
                    // 2) Qt / Chromium / Electron / Windows Terminal 等宿主均完整支持组合提交生命周期。
                    if let Ok(comp) = start_oneshot_composition(&self.context, ec) {
                        let range = unsafe { comp.GetRange() };
                        let set_res = match &range {
                            Ok(r) => unsafe { r.SetText(ec, 0, text) },
                            Err(_) => Ok(()),
                        };
                        if let (Ok(r), Ok(())) = (&range, &set_res) {
                            unsafe {
                                if let Ok(caret) = r.Clone() {
                                    if caret.Collapse(ec, TF_ANCHOR_END).is_ok() {
                                        let _ = set_selection(&self.context, ec, caret);
                                    }
                                }
                            }
                        }
                        unsafe {
                            let _ = comp.EndComposition(ec);
                        }
                        if needs_post_adjust {
                            unsafe { get_selection_range(&self.context, ec).ok().flatten() }
                        } else {
                            None
                        }
                    } else if let Ok(insert) = self.context.cast::<ITfInsertAtSelection>() {
                        // 回退：传标志 0（非 TF_IAS_NOQUERY），确保 TSF 给宿主传非空指针并返回有效 ITfRange
                        match unsafe {
                            insert.InsertTextAtSelection(
                                ec,
                                INSERT_TEXT_AT_SELECTION_FLAGS(0),
                                text,
                            )
                        } {
                            Ok(r) => Some(r),
                            Err(_) => unsafe {
                                get_selection_range(&self.context, ec).ok().flatten()
                            },
                        }
                    } else {
                        unsafe { get_selection_range(&self.context, ec).ok().flatten() }
                    }
                } else {
                    unsafe { get_selection_range(&self.context, ec).ok().flatten() }
                }
            }
        };
        if let Some(range) = selection {
            unsafe {
                // 文本已上屏后，选区折叠/移动失败也不应中断后续隐藏候选框
                let _ = finish_selection(&self.context, ec, range, delta, delete_next);
            }
        }
        Ok(())
    }

    fn run(&self, ec: u32) -> Result<()> {
        let edit_res: Result<()> = match &self.kind {
            EditKind::Preedit(text, caret) => self.write_preedit(ec, text, *caret),
            EditKind::Commit(text, delta, delete_next) => {
                self.write_commit(ec, text, *delta, *delete_next)
            }
            EditKind::CommitAndPreedit {
                commit,
                delta,
                delete_next,
                preedit,
                caret,
            } => self
                .write_commit(ec, commit, *delta, *delete_next)
                .and_then(|()| self.write_preedit(ec, preedit, *caret)),
            EditKind::MoveAndDelete(delta, delete_next) => unsafe {
                if let Some(range) = get_selection_range(&self.context, ec)? {
                    let _ = finish_selection(&self.context, ec, range, *delta, *delete_next);
                }
                Ok(())
            },
            EditKind::Cancel => {
                let composition = self.state.compositions.borrow_mut().remove(&self.key);
                self.state.composition_sinks.borrow_mut().remove(&self.key);
                if let Some(composition) = composition {
                    if let Ok(range) = unsafe { composition.GetRange() } {
                        unsafe {
                            clear_display_attr(&self.context, ec, &range);
                            let _ = range.SetText(ec, 0, &[]);
                            if let Ok(caret) = range.Clone() {
                                if caret.Collapse(ec, TF_ANCHOR_START).is_ok() {
                                    let _ = set_selection(&self.context, ec, caret);
                                }
                            }
                            let _ = composition.EndComposition(ec);
                        }
                    }
                }
                Ok(())
            }
        };
        // 仅当本异步 edit session 仍对应当前活动上下文时才操作候选窗与模式提示，
        // 避免滞后的旧上下文会话覆盖或误隐藏新焦点的候选窗。
        let is_current = self
            .state
            .active_context
            .borrow()
            .as_ref()
            .is_none_or(|c| context_key(c) == self.key);
        if is_current {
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
        }
        edit_res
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
            crate::candidate_window::CandidateAction::Click(index) => {
                let f = input.select(index);
                if let Some(emoji) = input.last_choice_emoji() {
                    archtype_core::recent_emoji::remember(&emoji);
                }
                if let Some(text) = &f.commit {
                    let sensitive = state.probe.get().sensitive;
                    runtime().stats().record_commit(
                        text,
                        input.commit_source(),
                        &input.commit_scheme(),
                        input.last_choice_index(),
                        sensitive,
                    );
                }
                f
            }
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
    } else {
        state.cancel_wake();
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
        let range = get_selection_range(context, ec)?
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
        let range = get_selection_range(context, ec)?
            .ok_or_else(|| windows::core::Error::from_hresult(E_FAIL))?;

        let sink: ITfCompositionSink = CompositionSink {
            state: Rc::clone(state),
            key,
        }
        .into();
        let context_composition: ITfContextComposition = context.cast()?;
        let composition = context_composition.StartComposition(ec, &range, &sink)?;
        state.composition_sinks.borrow_mut().insert(key, sink);
        Ok(composition)
    }
}

/// 为非组合态直接上屏（如中文标点、语音结果）开一个一次性组合，
/// 使用空实现的 `NoopCompositionSink` 避免同步 `OnCompositionTerminated` 回调清空会话状态。
fn start_oneshot_composition(context: &ITfContext, ec: u32) -> Result<ITfComposition> {
    unsafe {
        let range = get_selection_range(context, ec)?
            .ok_or_else(|| windows::core::Error::from_hresult(E_FAIL))?;
        let sink: ITfCompositionSink = NoopCompositionSink.into();
        let context_composition: ITfContextComposition = context.cast()?;
        context_composition.StartComposition(ec, &range, &sink)
    }
}

/// 上下文同步探测：在单次同步只读 edit session 里收集只读态、键盘禁用态、
/// 密码/PIN/网址/邮箱 InputScope、Win32 `ES_PASSWORD` 以及光标前后各一个字符。
#[implement(ITfEditSession)]
struct ProbeContext {
    context: ITfContext,
    state: Rc<State>,
}

impl ITfEditSession_Impl for ProbeContext_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            let this = &self.this;
            let mut result = ContextProbe::default();
            unsafe {
                // 1) 只读文档或键盘禁用隔间
                if let Ok(status) = this.context.GetStatus() {
                    if (status.dwDynamicFlags & TS_SD_READONLY) != 0 {
                        result.readonly = true;
                    }
                }
                if compartment_nonzero(&this.context, &GUID_COMPARTMENT_KEYBOARD_DISABLED) {
                    result.readonly = true;
                }
                let thread_mgr = this.state.thread_mgr.borrow().clone();
                if let Some(tm) = thread_mgr.as_ref() {
                    if compartment_nonzero(tm, &GUID_COMPARTMENT_KEYBOARD_DISABLED) {
                        result.readonly = true;
                    }
                }

                // 2) Win32 传统 Edit / RichEdit 密码框（ES_PASSWORD = 0x0020）
                if focused_hwnd_is_password() {
                    result.sensitive = true;
                }

                // 3) 选区 InputScope 与光标前后字符
                if let Ok(Some(range)) = get_selection_range(&this.context, ec) {
                    let (scope_pw, scope_no_space) = inspect_input_scope(&this.context, ec, &range);
                    result.sensitive |= scope_pw;
                    result.no_auto_space |= scope_no_space;

                    // 只有在非只读、非密码且无选中文字（纯插入点）时才读光标前后各一字
                    let empty = range.IsEmpty(ec).is_ok_and(|b| b.as_bool());
                    if empty && !result.readonly && !result.sensitive {
                        if let Ok(before) = read_adjacent_char(&range, ec, false) {
                            result.prev_char = before;
                            result.has_surrounding = true;
                        }
                        if let Ok(after) = read_adjacent_char(&range, ec, true) {
                            result.next_char = after;
                            result.has_next_char = true;
                        }
                    }
                }
            }
            this.state.probe.set(result);
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }
}

fn probe_context(context: &ITfContext, state: &Rc<State>) -> ContextProbe {
    state.probe.set(ContextProbe::default());
    let session: ITfEditSession = ProbeContext {
        context: context.clone(),
        state: Rc::clone(state),
    }
    .into();
    let flags = TF_CONTEXT_EDIT_CONTEXT_FLAGS(TF_ES_SYNC.0 | TF_ES_READ.0);
    unsafe {
        let _ = context.RequestEditSession(state.tid.get(), &session, flags);
    }
    state.probe.get()
}

unsafe fn compartment_nonzero<T: Interface>(obj: &T, guid: &GUID) -> bool {
    let Ok(mgr) = obj.cast::<ITfCompartmentMgr>() else {
        return false;
    };
    let Ok(comp) = mgr.GetCompartment(guid) else {
        return false;
    };
    let Ok(val) = comp.GetValue() else {
        return false;
    };
    i32::try_from(&val).is_ok_and(|n| n != 0)
}

unsafe fn focused_hwnd_is_password() -> bool {
    const ES_PASSWORD: i32 = 0x0020;
    let hwnd = GetFocus();
    if hwnd.is_invalid() {
        return false;
    }
    let mut cls = [0u16; 64];
    let len = GetClassNameW(hwnd, &mut cls) as usize;
    if len == 0 {
        return false;
    }
    let name = String::from_utf16_lossy(&cls[..len]).to_ascii_lowercase();
    if name == "edit" || name.contains("richedit") {
        (GetWindowLongW(hwnd, GWL_STYLE) & ES_PASSWORD) != 0
    } else {
        false
    }
}

unsafe fn read_adjacent_char(range: &ITfRange, ec: u32, forward: bool) -> Result<Option<char>> {
    let cloned = range.Clone()?;
    let mut shifted = 0i32;
    if forward {
        cloned.Collapse(ec, TF_ANCHOR_END)?;
        cloned.ShiftEnd(ec, 1, &mut shifted, std::ptr::null())?;
    } else {
        cloned.Collapse(ec, TF_ANCHOR_START)?;
        cloned.ShiftStart(ec, -1, &mut shifted, std::ptr::null())?;
    }
    if shifted == 0 {
        return Ok(None);
    }
    let mut buf = [0u16; 2];
    let mut fetched = 0u32;
    cloned.GetText(ec, 0, &mut buf[..1], &mut fetched)?;
    if fetched == 0 {
        return Ok(None);
    }
    let unit = buf[0];
    // UTF-16 代理对（Emoji / CJK 扩展 B 等）：向对应方向多移 1 个代码单元拼齐完整码点
    if forward && (0xD800..=0xDBFF).contains(&unit) {
        let mut extra = 0i32;
        if cloned.ShiftEnd(ec, 1, &mut extra, std::ptr::null()).is_ok() && extra != 0 {
            let mut full = 0u32;
            if cloned.GetText(ec, 0, &mut buf, &mut full).is_ok() && full == 2 {
                return Ok(char::decode_utf16(buf).next().and_then(|r| r.ok()));
            }
        }
    } else if !forward && (0xDC00..=0xDFFF).contains(&unit) {
        let mut extra = 0i32;
        if cloned
            .ShiftStart(ec, -1, &mut extra, std::ptr::null())
            .is_ok()
            && extra != 0
        {
            let mut full = 0u32;
            if cloned.GetText(ec, 0, &mut buf, &mut full).is_ok() && full == 2 {
                return Ok(char::decode_utf16(buf).next().and_then(|r| r.ok()));
            }
        }
    }
    Ok(char::from_u32(u32::from(unit)))
}

/// 检查 `GUID_PROP_INPUTSCOPE`：返回 `(是否密码/PIN, 是否网址/邮箱禁止自动空格)`。
unsafe fn inspect_input_scope(context: &ITfContext, ec: u32, range: &ITfRange) -> (bool, bool) {
    let Ok(property) = context.GetProperty(&GUID_PROP_INPUTSCOPE) else {
        return (false, false);
    };
    let Ok(value) = property.GetValue(ec, range) else {
        return (false, false);
    };
    let Ok(unknown) = windows::core::IUnknown::try_from(&value) else {
        return (false, false);
    };
    let Ok(scope) = unknown.cast::<ITfInputScope>() else {
        return (false, false);
    };
    let mut scopes: *mut InputScope = std::ptr::null_mut();
    let mut count = 0u32;
    if scope.GetInputScopes(&mut scopes, &mut count).is_err() {
        return (false, false);
    }
    let mut password = false;
    let mut no_space = false;
    if !scopes.is_null() {
        for index in 0..count as usize {
            let s = *scopes.add(index);
            if s == IS_PASSWORD
                || s == IS_NUMERIC_PASSWORD
                || s == IS_NUMERIC_PIN
                || s == IS_ALPHANUMERIC_PIN
                || s == IS_ALPHANUMERIC_PIN_SET
            {
                password = true;
            } else if s == IS_URL || s == IS_EMAIL_SMTPEMAILADDRESS {
                no_space = true;
            }
        }
        CoTaskMemFree(Some(scopes as *const std::ffi::c_void));
    }
    (password, no_space)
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

/// 50ms 语音轮询（按需启停：只在录音/识别/错误提示停留期间运行）。
fn poll_voice(state: &Rc<State>) {
    let err_until = state.voice_error_until_ms.get();
    if err_until != 0 {
        if now_ms() >= err_until {
            state.voice_error_until_ms.set(0);
            hide_hint(state);
            state.stop_voice_timer();
        }
        return;
    }
    let phase = {
        let voice = state.voice.borrow();
        match voice.as_ref() {
            Some(voice) => voice.poll(),
            None => {
                state.stop_voice_timer();
                return;
            }
        }
    };
    match phase {
        VOICE_LISTENING => {
            let (level, partial) = state
                .voice
                .borrow()
                .as_ref()
                .map(|v| (v.level(), v.text()))
                .unwrap_or((0, String::new()));
            let wave = {
                let mut levels = state.voice_levels.borrow_mut();
                if levels.len() >= 6 {
                    levels.remove(0);
                }
                levels.push(level);
                archtype_shell::keys::voice_wave(&levels)
            };
            let hint = if partial.trim().is_empty() {
                format!("正在听… {wave}")
            } else {
                format!("正在听… {wave}  {}", partial.trim())
            };
            show_hint(state, &hint);
        }
        VOICE_RECOGNIZING => {
            let partial = state
                .voice
                .borrow()
                .as_ref()
                .map(|v| v.text())
                .unwrap_or_default();
            let hint = if partial.trim().is_empty() {
                "识别中…".to_string()
            } else {
                format!("识别中… {}", partial.trim())
            };
            show_hint(state, &hint);
        }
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
            state.voice_levels.borrow_mut().clear();
            hide_hint(state);
            state.stop_voice_timer();
            if !text.is_empty() {
                if runtime().config().voice_copy {
                    let _ =
                        crate::win_util::copy_text_to_clipboard(state.message_window.get(), &text);
                }
                commit_voice(state, &text);
            }
        }
        VOICE_ERROR => {
            let text = state
                .voice
                .borrow()
                .as_ref()
                .map(|voice| voice.text())
                .unwrap_or_default();
            if let Some(voice) = state.voice.borrow().as_ref() {
                voice.cancel();
            }
            state.voice_levels.borrow_mut().clear();
            let msg = if text.trim().is_empty() {
                "语音识别失败".to_string()
            } else {
                text
            };
            show_hint(state, &msg);
            // 停留 2.5 秒让用户看清错误，再自动关闭提示并停掉定时器
            state
                .voice_error_until_ms
                .set(now_ms().saturating_add(2500));
        }
        _ => {
            if state.hint_shown.get() {
                hide_hint(state);
            }
            state.stop_voice_timer();
        }
    }
}

fn cancel_voice_hint(state: &State) {
    // 绝不在此处调用 voice.poll()，避免吞掉刚就绪的 VOICE_RESULT 导致语音结果丢失。
    if state.voice_error_until_ms.replace(0) != 0 {
        if state.hint_shown.get() {
            hide_hint(state);
        }
        state.stop_voice_timer();
    } else if !state.voice_timer_active.get() && state.hint_shown.get() {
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
    let context = state
        .active_context
        .borrow()
        .clone()
        .or_else(|| state.last_context.borrow().clone());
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

/// 一次性组合用的空 `ITfCompositionSink`（直接上屏结束后不重置输入会话）。
#[implement(ITfCompositionSink)]
struct NoopCompositionSink;

impl ITfCompositionSink_Impl for NoopCompositionSink_Impl {
    fn OnCompositionTerminated(
        &self,
        _ec: u32,
        _composition: Option<&ITfComposition>,
    ) -> Result<()> {
        Ok(())
    }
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
            let was_tracked = this
                .state
                .compositions
                .borrow_mut()
                .remove(&this.key)
                .is_some();
            this.state.composition_sinks.borrow_mut().remove(&this.key);
            let is_active = this
                .state
                .active_context
                .borrow()
                .as_ref()
                .is_none_or(|c| context_key(c) == this.key);
            if was_tracked && is_active {
                if let Some(input) = this.state.input.borrow_mut().as_mut() {
                    let _ = input.reset(false);
                }
                this.state.cancel_wake();
                crate::candidate_window::hide();
                crate::candidate_window::hide_mode_toast();
            }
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
        let len = (count as usize).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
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
        | 0x30..=0x39 // 主键盘数字：空闲时宿主直接上屏（组词时 active_ui 分支先截走）
        | 0x60..=0x69 // 小键盘数字
        | 0x5B..=0x5D // LWIN, RWIN, APPS
        | 0x70..=0x87 // F1..F24
        | 0x90..=0x91 // NUMLOCK, SCROLL
        | 0xA0..=0xA5 // L/R SHIFT, CTRL, MENU
    )
}

/// 数字键（主键盘和小键盘）：空闲时宿主自己上屏，会话不处理。
fn is_digit_vk(vk: u16) -> bool {
    matches!(vk, 0x30..=0x39 | 0x60..=0x69)
}

/// 有「待配对 / 可撤销学习」状态时，这个键要不要认领（交给 OnKeyDown）。
/// 只有退格（撤销学习、成对删）和非直通键（字母、标点，可能要组词或记配对）需要。
fn pending_key_needs_session(vk: u16) -> bool {
    if vk == virtual_key::BACK {
        return true;
    }
    !(is_digit_vk(vk) || is_passthrough_vk_when_idle(vk))
}

/// 有 pending 状态时外壳是否认领这个键：英文态和 CapsLock 字母在会话里只会原样放行，
/// 认领了反而会被宿主丢掉，所以一并交还宿主。
fn pending_key_claims(vk: u16, mode: Mode, mods: Modifiers) -> bool {
    if vk == virtual_key::BACK {
        return true;
    }
    let caps_letter = mods.contains(Modifiers::CAPS) && (0x41..=0x5A).contains(&vk);
    if mode == Mode::English || caps_letter {
        return false;
    }
    pending_key_needs_session(vk)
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
            if !ppv.is_null() {
                unsafe { *ppv = std::ptr::null_mut() };
            }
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

#[cfg(test)]
mod key_routing_tests {
    use super::*;

    #[test]
    fn idle_digits_and_enter_pass_through() {
        // issue #24：空闲数字和回车必须直通宿主，不能认领（认领后返回 FALSE 会被微信丢掉）。
        for vk in [
            0x31u16, 0x30, 0x39, 0x60, 0x69, 0x0D, 0x25, 0x08, 0x1B, 0x20,
        ] {
            assert!(is_passthrough_vk_when_idle(vk), "VK {vk:#04x} 应直通");
        }
        for vk in [0x41u16, 0x2C] {
            assert!(!is_passthrough_vk_when_idle(vk), "VK {vk:#04x} 不应直通");
        }
    }

    #[test]
    fn pending_digits_enter_and_navigation_are_not_claimed() {
        for vk in [0x31u16, 0x61, 0x0D, 0x25, 0x26, 0x1B, 0x20] {
            assert!(
                !pending_key_claims(vk, Mode::Chinese, Modifiers::NONE),
                "VK {vk:#04x} 不应认领"
            );
        }
        // 英文态和 CapsLock 字母在会话里只会原样放行，也不认领
        assert!(!pending_key_claims(0x41, Mode::English, Modifiers::NONE));
        assert!(!pending_key_claims(0x41, Mode::Chinese, Modifiers::CAPS));
    }

    #[test]
    fn pending_backspace_and_letters_still_go_through_session() {
        assert!(pending_key_claims(0x08, Mode::Chinese, Modifiers::NONE));
        assert!(pending_key_claims(0x41, Mode::Chinese, Modifiers::NONE));
        assert!(pending_key_claims(0x2C, Mode::Chinese, Modifiers::NONE));
    }
}
