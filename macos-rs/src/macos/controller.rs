//! IMK 输入控制器：每个输入框一个。按键翻成核心的 `Key` 交给会话，结果写回输入框和候选框。

use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::OnceLock;
use std::time::Instant;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{define_class, msg_send, sel, ClassType, DefinedClass, MainThreadMarker};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType,
    NSMenu, NSMenuItem, NSPasteboard, NSPasteboardTypeString, NSTextField,
};
use objc2_foundation::{
    NSNotFound, NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString, NSTimer,
};
use objc2_input_method_kit::IMKInputController;

use archtype_core::session::{key_hints, KeyAction, Mode};

use crate::macos::app;
use crate::macos::panel::CandidatePanel;
use archtype_shell::config::{InitialMode, WindowMode};
use archtype_shell::input::{make_key, Input};
use archtype_shell::keys::{keysym, modifier, virtual_key, Modifiers, VoiceKey};
use archtype_shell::voice::{self, Voice};
use archtype_shell::window_mode::WindowFocus;

struct Ivars {
    input: RefCell<Option<Input>>,
    panel: RefCell<Option<CandidatePanel>>,
    /// 上一次给输入框的编辑区和光标（一样就不再发）
    last_marked: RefCell<(String, usize)>,
    /// 语音输入（第一次用到时建）
    voice: RefCell<Option<Voice>>,
    /// 语音键（设置里的 VoiceKey 翻成 macOS 键码）
    voice_key: Cell<Option<VoiceKey>>,
    /// 语音状态轮询的定时器
    voice_timer: RefCell<Option<Retained<NSTimer>>>,
    /// 会话延迟唤醒定时器（双击 Shift 防误触、互译防抖与轮询）
    wake_timer: RefCell<Option<Retained<NSTimer>>>,
    /// 这个输入框是不是已经按 InitialMode 定过模式
    initial_mode_done: Cell<bool>,
    /// 上一次的应用 / 窗口（WindowMode）
    focus: RefCell<WindowFocus>,
    /// 面板现在显示的是语音提示（不是候选）
    voice_panel: Cell<bool>,
    /// 最近一次轮询到的语音状态（按键取消、切走时判断要不要丢掉这次说话）
    voice_phase: Cell<i32>,
    /// 语音错误提示停留截止时间（ms），0 表示不在停留中
    voice_error_until_ms: Cell<u64>,
    /// 自身 ObjC 指针（供 `Drop` 清理 `external::ACTIVE`）
    self_ptr: Cell<*const AnyObject>,
    /// 自动配对发出的合成方向键计数（回流到 handleEvent 时直接放行，避免清掉配对栈或记进统计）
    synthetic_arrows: Cell<u32>,
    /// Shift 按住期间是否同时按了 Cmd / Ctrl / Option（如 Cmd+Shift+4），避免松开 Shift 误切中英文
    shift_cancelled: Cell<bool>,
}

impl Drop for Ivars {
    fn drop(&mut self) {
        let ptr = self.self_ptr.get();
        if !ptr.is_null() {
            super::external::clear_active_ptr(ptr);
        }
        if let Some(panel) = self.panel.borrow().as_ref() {
            panel.clear_target();
            panel.hide();
        }
        if let Some(timer) = self.voice_timer.borrow_mut().take() {
            timer.invalidate();
        }
        if let Some(timer) = self.wake_timer.borrow_mut().take() {
            timer.invalidate();
        }
    }
}

define_class!(
    #[unsafe(super(IMKInputController))]
    #[name = "ArchTypeController"]
    #[ivars = Ivars]
    struct Controller;

    unsafe impl NSObjectProtocol for Controller {}

    impl Controller {
        #[unsafe(method_id(initWithServer:delegate:client:))]
        #[unsafe(method_family = init)]
        fn init_with_server(
            this: objc2::rc::Allocated<Self>,
            server: Option<&objc2_input_method_kit::IMKServer>,
            delegate: Option<&AnyObject>,
            client: Option<&AnyObject>,
        ) -> Option<Retained<Self>> {
            let this = this.set_ivars(Ivars {
                input: RefCell::new(None),
                panel: RefCell::new(None),
                last_marked: RefCell::new((String::new(), 0)),
                voice: RefCell::new(None),
                voice_key: Cell::new(None),
                voice_timer: RefCell::new(None),
                wake_timer: RefCell::new(None),
                initial_mode_done: Cell::new(false),
                focus: RefCell::new(WindowFocus::new()),
                voice_panel: Cell::new(false),
                voice_phase: Cell::new(voice::VOICE_IDLE),
                voice_error_until_ms: Cell::new(0),
                self_ptr: Cell::new(std::ptr::null()),
                synthetic_arrows: Cell::new(0),
                shift_cancelled: Cell::new(false),
            });
            unsafe {
                msg_send![super(this), initWithServer: server, delegate: delegate, client: client]
            }
        }

        /// 按键、松开、修饰键都要（语音键要看到松开；F 键松开才算说完）。
        #[unsafe(method(recognizedEvents:))]
        fn recognized_events(&self, _sender: Option<&AnyObject>) -> usize {
            (NSEventMask::KeyDown | NSEventMask::KeyUp | NSEventMask::FlagsChanged).0 as usize
        }

        /// 系统把按键交给我们：返回 true 表示这个键不交给应用。
        #[unsafe(method(handleEvent:client:))]
        fn handle_event(&self, event: Option<&NSEvent>, client: Option<&AnyObject>) -> Bool {
            catch_unwind(AssertUnwindSafe(|| {
                let (Some(event), Some(client)) = (event, client) else {
                    return Bool::NO;
                };
                if !self.prepare(client) {
                    return Bool::NO;
                }
                let event_type = event.r#type();
                if event_type == NSEventType::KeyDown {
                    if self.ivars().voice_error_until_ms.replace(0) != 0 {
                        if self.ivars().voice_panel.get() {
                            self.ivars().voice_panel.set(false);
                            self.hide_panel();
                        }
                        self.stop_voice_timer();
                    }
                    if self.voice_key_down(event) {
                        return Bool::YES;
                    }
                    // 录音/识别中按了别的键：丢掉这次说话（和 Linux 插件一致）
                    self.cancel_voice_if_listening();
                    self.handle_key_down(event, client)
                } else if event_type == NSEventType::KeyUp {
                    if self.voice_key_up(event) {
                        return Bool::YES;
                    }
                    Bool::NO
                } else if event_type == NSEventType::FlagsChanged {
                    if self.voice_modifier_changed(event) {
                        return Bool::NO;
                    }
                    self.handle_flags_changed(event, client);
                    Bool::NO
                } else {
                    Bool::NO
                }
            }))
            .unwrap_or(Bool::NO)
        }

        /// 会话定时器到期（`frame.wake_after_ms`）：推进双击 Shift / 互译等延迟状态。
        #[unsafe(method(wakeTick:))]
        fn wake_tick(&self, _timer: Option<&NSTimer>) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                *self.ivars().wake_timer.borrow_mut() = None;
                let frame = {
                    let mut input = self.ivars().input.borrow_mut();
                    match input.as_mut() {
                        Some(input) => input.tick(monotonic_ms()),
                        None => return,
                    }
                };
                if let Some(client) = self.current_client() {
                    self.apply_frame(&frame, &client);
                } else if frame.wake_after_ms > 0 {
                    self.schedule_wake(frame.wake_after_ms);
                }
            }));
        }

        /// 语音状态轮询：定时器每 50 毫秒调一次（录音中看音量、松开后等识别结果）。
        #[unsafe(method(pollVoice:))]
        fn poll_voice(&self, _timer: Option<&NSTimer>) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                if app::terminate_requested() {
                    app::shutdown();
                    std::process::exit(0);
                }
                let err_until = self.ivars().voice_error_until_ms.get();
                if err_until != 0 {
                    if monotonic_ms() >= err_until {
                        self.ivars().voice_error_until_ms.set(0);
                        self.ivars().voice_panel.set(false);
                        self.hide_panel();
                        self.stop_voice_timer();
                    }
                    return;
                }
                let state = {
                    let voice = self.ivars().voice.borrow();
                    match voice.as_ref() {
                        Some(voice) => voice.poll(),
                        None => return,
                    }
                };
                self.ivars().voice_phase.set(state);
                if state == voice::VOICE_LISTENING {
                    let (level, text) = self
                        .ivars()
                        .voice
                        .borrow()
                        .as_ref()
                        .map(|voice| (voice.level(), voice.text()))
                        .unwrap_or((0, String::new()));
                    let wave = archtype_shell::keys::voice_wave(&[level]);
                    self.show_voice_hint(&voice_hint("正在听…", &wave, &text));
                } else if state == voice::VOICE_RECOGNIZING {
                    let text = self
                        .ivars()
                        .voice
                        .borrow()
                        .as_ref()
                        .map(|voice| voice.text())
                        .unwrap_or_default();
                    self.show_voice_hint(&voice_hint("识别中…", "", &text));
                } else if state == voice::VOICE_IDLE {
                    if self.ivars().voice_panel.get() {
                        self.ivars().voice_panel.set(false);
                        self.hide_panel();
                    }
                    self.stop_voice_timer();
                }
                if state == voice::VOICE_RESULT {
                    let text = self
                        .ivars()
                        .voice
                        .borrow()
                        .as_ref()
                        .map(|voice| voice.text())
                        .unwrap_or_default();
                    if !text.is_empty() {
                        if let Some(client) = self.current_client() {
                            insert_text(&client, &text);
                            app::start().stats().record_commit(
                                &text,
                                "voice",
                                "",
                                0,
                                secure_input(),
                            );
                            app::start().stats().flush();
                        }
                        if app::start().config().voice_copy {
                            copy_to_pasteboard(&text);
                        }
                    }
                    if let Some(voice) = self.ivars().voice.borrow().as_ref() {
                        voice.cancel();
                    }
                    self.ivars().voice_panel.set(false);
                    self.hide_panel();
                    self.stop_voice_timer();
                } else if state == voice::VOICE_ERROR {
                    let msg = self
                        .ivars()
                        .voice
                        .borrow()
                        .as_ref()
                        .map(|voice| voice.text())
                        .unwrap_or_default();
                    if let Some(voice) = self.ivars().voice.borrow().as_ref() {
                        voice.cancel();
                    }
                    let hint = if msg.trim().is_empty() {
                        "语音识别失败".to_string()
                    } else {
                        msg
                    };
                    self.show_voice_hint(&hint);
                    self.ivars()
                        .voice_error_until_ms
                        .set(monotonic_ms().saturating_add(2500));
                }
            }));
        }

        #[unsafe(method(activateServer:))]
        fn activate(&self, client: Option<&AnyObject>) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                *self.ivars().last_marked.borrow_mut() = (String::new(), 0);
                self.ivars().self_ptr.set(self.as_any() as *const AnyObject);
                super::external::set_active(self.as_any());
                if let Some(client) = client {
                    if self.prepare(client) {
                        self.apply_modes_on_activate(client);
                    }
                }
                self.sample_clipboard();
            }));
        }

        #[unsafe(method(deactivateServer:))]
        fn deactivate(&self, client: Option<&AnyObject>) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                super::external::clear_active(self.as_any());
                if let Some(panel) = self.ivars().panel.borrow().as_ref() {
                    panel.clear_target();
                }
                self.cancel_wake();
                self.cancel_voice_if_listening();
                self.ivars().voice_error_until_ms.set(0);
                self.stop_voice_timer();
                self.flush(client);
                self.hide_panel();
                let shared = app::start();
                if let Some(engine) = shared.engine() {
                    engine.save_learning_if_dirty(&shared.layout);
                }
                shared.stats().flush();
            }));
        }

        #[unsafe(method(commitComposition:))]
        fn commit_composition(&self, client: Option<&AnyObject>) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                self.flush(client);
            }));
        }

        #[unsafe(method(hidePalettes))]
        fn hide_palettes(&self) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                self.hide_panel();
            }));
        }

        #[unsafe(method_id(menu))]
        fn menu(&self) -> Option<Retained<NSMenu>> {
            catch_unwind(AssertUnwindSafe(|| {
                let mtm = MainThreadMarker::new()?;
                let menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("ArchType"));
                let version = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc(),
                        &NSString::from_str(&format!("ArchType {}", app::version())),
                        None,
                        &NSString::from_str(""),
                    )
                };
                version.setEnabled(false);
                menu.addItem(&version);
                menu.addItem(&NSMenuItem::separatorItem(mtm));
                let settings = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc(),
                        &NSString::from_str("设置…"),
                        Some(sel!(openSettings:)),
                        &NSString::from_str(","),
                    )
                };
                unsafe { settings.setTarget(Some(self.as_any())) };
                menu.addItem(&settings);
                let check = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc(),
                        &NSString::from_str("检查更新…"),
                        Some(sel!(checkUpdate:)),
                        &NSString::from_str(""),
                    )
                };
                unsafe { check.setTarget(Some(self.as_any())) };
                menu.addItem(&check);
                for (title, action) in [
                    ("自定义词…", sel!(openCustomWords:)),
                    ("设置互译 API Key…", sel!(editTranslateKey:)),
                    ("打开数据目录", sel!(openDataFolder:)),
                ] {
                    let item = unsafe {
                        NSMenuItem::initWithTitle_action_keyEquivalent(
                            mtm.alloc(),
                            &NSString::from_str(title),
                            Some(action),
                            &NSString::from_str(""),
                        )
                    };
                    unsafe { item.setTarget(Some(self.as_any())) };
                    menu.addItem(&item);
                }
                let about = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc(),
                        &NSString::from_str("关于 ArchType"),
                        Some(sel!(showAbout:)),
                        &NSString::from_str(""),
                    )
                };
                unsafe { about.setTarget(Some(self.as_any())) };
                menu.addItem(&about);
                Some(menu)
            }))
            .unwrap_or(None)
        }

        /// `ArchType --mode`：切最近用过的输入框，返回切完的模式（zh/en/translate）。
        #[unsafe(method_id(externalMode:))]
        fn external_mode(&self, request: Option<&NSString>) -> Option<Retained<NSString>> {
            catch_unwind(AssertUnwindSafe(|| {
                let request = request.map(|value| value.to_string())?;
                // 先释放 RefCell<Option<Input>> 借用再调用 apply_frame，避免 update_panel 二次借用 panic。
                let (frame, name) = {
                    let mut input = self.ivars().input.borrow_mut();
                    let input = input.as_mut()?;
                    let target = match request.as_str() {
                        "zh" => Some(Mode::Chinese),
                        "en" => Some(Mode::English),
                        "translate" => Some(Mode::Translate),
                        "toggle" => Some(match input.mode() {
                            Mode::Chinese => Mode::English,
                            Mode::English | Mode::Translate => Mode::Chinese,
                        }),
                        _ => None,
                    };
                    let frame = target.map(|target| input.set_mode(target));
                    (frame, mode_name(input.mode()))
                };
                if let Some(frame) = frame {
                    if let Some(client) = self.current_client() {
                        self.apply_frame(&frame, &client);
                    }
                }
                Some(NSString::from_str(name))
            }))
            .unwrap_or(None)
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: Option<&AnyObject>) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                open_settings_app(None);
            }));
        }

        /// 菜单「检查更新…」：优先打开设置窗口的「更新」页（不阻塞输入法主线程）；
        /// 没有打包设置 app 时回退到后台线程检查与安装。
        #[unsafe(method(checkUpdate:))]
        fn check_update(&self, _sender: Option<&AnyObject>) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                if app::resource_dir().join("ArchType 设置.app").exists() {
                    open_settings_app(Some("update"));
                    return;
                }
                let current = app::version();
                let beta = app::start().config().beta_updates;
                let Some(latest) = archtype_shell::update::latest_version_for(beta) else {
                    show_message("检查更新", "连不上发布页，过一会儿再试。");
                    return;
                };
                if !archtype_shell::update::is_newer(&latest, &current) {
                    show_message("检查更新", &format!("已经是最新版（{current}）。"));
                    return;
                }
                let Some(mtm) = MainThreadMarker::new() else {
                    return;
                };
                let alert = NSAlert::new(mtm);
                alert.setMessageText(&NSString::from_str(&format!("ArchType {latest} 可以更新")));
                alert.setInformativeText(&NSString::from_str(
                    "下载并安装新版（只装给当前用户，不需要管理员密码）。",
                ));
                alert.addButtonWithTitle(&NSString::from_str("下载并安装"));
                alert.addButtonWithTitle(&NSString::from_str("取消"));
                if alert.runModal() != NSAlertFirstButtonReturn {
                    return;
                }
                let layout = app::start().layout.clone();
                let base = format!(
                    "https://github.com/Goway-Hui/ArchType/releases/download/v{latest}"
                );
                std::thread::spawn(move || {
                    if let Err(error) = super::update::install(&latest, &base, &layout) {
                        eprintln!("ArchType: 更新安装失败：{error}");
                    }
                });
            }));
        }

        /// 菜单「自定义词…」：打开设置窗口的「自定义词」页（没有 custom.tsv 时由界面建）。
        #[unsafe(method(openCustomWords:))]
        fn open_custom_words(&self, _sender: Option<&AnyObject>) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                open_settings_app(Some("words"));
            }));
        }

        /// 菜单「打开数据目录」。
        #[unsafe(method(openDataFolder:))]
        fn open_data_folder(&self, _sender: Option<&AnyObject>) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let layout = &app::start().layout;
                let _ = std::fs::create_dir_all(&layout.support_dir);
                let _ = std::process::Command::new("/usr/bin/open")
                    .arg(&layout.support_dir)
                    .status();
            }));
        }

        /// 菜单「设置互译 API Key…」：一个输入框，写 translate.key（0600；空串删掉）。
        #[unsafe(method(editTranslateKey:))]
        fn edit_translate_key(&self, _sender: Option<&AnyObject>) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let Some(mtm) = MainThreadMarker::new() else {
                    return;
                };
                let layout = &app::start().layout;
                let key_path = layout.support_dir.join("translate.key");
                let current = std::fs::read_to_string(&key_path).unwrap_or_default();
                let alert = NSAlert::new(mtm);
                alert.setMessageText(&NSString::from_str("互译 API Key"));
                alert.setInformativeText(&NSString::from_str(
                    "只保存在这台电脑上（translate.key，只有你能读）。留空表示不用 Key（本地模型、哔哩哔哩）。",
                ));
                let field = NSTextField::initWithFrame(
                    mtm.alloc(),
                    NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(360.0, 24.0)),
                );
                field.setStringValue(&NSString::from_str(current.trim()));
                alert.setAccessoryView(Some(&field));
                alert.addButtonWithTitle(&NSString::from_str("保存"));
                alert.addButtonWithTitle(&NSString::from_str("取消"));
                if alert.runModal() != NSAlertFirstButtonReturn {
                    return;
                }
                let value = field.stringValue().to_string();
                let _ = std::fs::create_dir_all(&layout.support_dir);
                if value.trim().is_empty() {
                    let _ = std::fs::remove_file(&key_path);
                } else if std::fs::write(&key_path, format!("{}\n", value.trim())).is_ok() {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(
                        &key_path,
                        std::fs::Permissions::from_mode(0o600),
                    );
                }
            }));
        }

        /// 面板上点了一个候选（第几个，按显示的顺序）。
        #[unsafe(method(candidateClicked:))]
        fn candidate_clicked(&self, index: usize) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let sensitive = secure_input();
                let frame = {
                    let mut input = self.ivars().input.borrow_mut();
                    let Some(input) = input.as_mut() else {
                        return;
                    };
                    let frame = input.select(index);
                    if let Some(emoji) = input.last_choice_emoji() {
                        archtype_core::recent_emoji::remember(&emoji);
                    }
                    if let Some(text) = &frame.commit {
                        app::start().stats().record_commit(
                            text,
                            input.commit_source(),
                            &input.commit_scheme(),
                            input.last_choice_index(),
                            sensitive,
                        );
                    }
                    frame
                };
                if let Some(client) = self.current_client() {
                    self.apply_frame(&frame, &client);
                }
                let active_ui = self
                    .ivars()
                    .input
                    .borrow()
                    .as_ref()
                    .map(|input| input.has_active_ui())
                    .unwrap_or(false);
                if !active_ui {
                    self.ivars().voice_panel.set(false);
                    self.hide_panel();
                }
            }));
        }

        /// 面板上点了翻页箭头（`delta < 0` 上一页，`delta > 0` 下一页）。
        #[unsafe(method(candidatePage:))]
        fn candidate_page(&self, delta: isize) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let sym = if delta < 0 {
                    keysym::PAGE_UP
                } else {
                    keysym::PAGE_DOWN
                };
                let key = make_key(sym, 0, false, None, None, 0, 0, false, monotonic_ms());
                let frame = {
                    let mut input = self.ivars().input.borrow_mut();
                    match input.as_mut() {
                        Some(input) => input.key(&key),
                        None => return,
                    }
                };
                if let Some(client) = self.current_client() {
                    self.apply_frame(&frame, &client);
                }
            }));
        }

        #[unsafe(method(showAbout:))]
        fn show_about(&self, _sender: Option<&AnyObject>) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                show_about_panel();
            }));
        }
    }
);

impl Controller {
    /// 这个输入框能不能按位置改字（自动配对要能挪光标、替换旁边的字）。
    /// 终端这类应用读不到光标周围，照 Swift 版的做法直接不配对。
    fn can_edit_around_caret(&self) -> bool {
        let Some(client) = self.current_client() else {
            return false;
        };
        let bundle: Option<Retained<NSString>> = unsafe { msg_send![&*client, bundleIdentifier] };
        let id = bundle.map(|value| value.to_string()).unwrap_or_default();
        const TERMINALS: [&str; 6] = [
            "com.apple.Terminal",
            "com.googlecode.iterm2",
            "net.kovidgoyal.kitty",
            "org.alacritty",
            "com.github.wez.wezterm",
            "io.alacritty",
        ];
        if TERMINALS
            .iter()
            .any(|terminal| id.eq_ignore_ascii_case(terminal))
        {
            return false;
        }
        // 自动配对移动光标需要发送 CGEvent 方向键，未授予辅助功能权限时不开启
        if !ax_trusted() {
            return false;
        }
        let responds: bool =
            unsafe { msg_send![&*client, respondsToSelector: sel!(selectedRange)] };
        responds
    }

    /// 切换输入框时看一眼剪贴板（设置里开了「记录剪贴板历史」才记，只在内存里）。
    fn sample_clipboard(&self) {
        if !app::start().config().clipboard_history {
            return;
        }
        static LAST_CHANGE: std::sync::atomic::AtomicIsize =
            std::sync::atomic::AtomicIsize::new(-1);
        let pasteboard = NSPasteboard::generalPasteboard();
        let change = pasteboard.changeCount();
        if change == LAST_CHANGE.swap(change, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        // 密码管理器复制的密码会标成 Concealed / Transient / AutoGenerated：这类不记
        let secret = pasteboard.types().is_some_and(|types| {
            (0..types.count()).any(|index| {
                let name = types.objectAtIndex(index).to_string();
                name.contains("Concealed")
                    || name.contains("Transient")
                    || name.contains("AutoGenerated")
            })
        });
        if secret {
            return;
        }
        // SAFETY: 系统的 NSString 类型常量。
        let kind = unsafe { NSPasteboardTypeString };
        if let Some(text) = pasteboard.stringForType(kind) {
            archtype_core::clipboard::remember(&text.to_string());
        }
    }

    /// 语音提示：在光标下面画一行（正在听 + 波形、识别中）。
    /// 这次说话还在录/识别：丢掉结果并收起提示（按别的键、切走输入法时用）。
    fn cancel_voice_if_listening(&self) {
        let phase = self.ivars().voice_phase.get();
        if phase != voice::VOICE_LISTENING && phase != voice::VOICE_RECOGNIZING {
            return;
        }
        if let Some(voice) = self.ivars().voice.borrow().as_ref() {
            voice.cancel();
        }
        self.ivars().voice_phase.set(voice::VOICE_IDLE);
        self.ivars().voice_panel.set(false);
        self.hide_panel();
    }

    fn show_voice_hint(&self, text: &str) {
        let Some(client) = self.current_client() else {
            return;
        };
        let font_size = app::start().config().candidate_font_size;
        let page = archtype_shell::view::voice_hint_page(text, font_size);
        let mut panel = self.ivars().panel.borrow_mut();
        if panel.is_none() {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let created = CandidatePanel::new(mtm);
            created.set_target(self.as_any());
            *panel = Some(created);
        }
        if let Some(panel) = panel.as_ref() {
            panel.show(&page, caret_rect(&client));
            self.ivars().voice_panel.set(true);
        }
    }

    /// 输入框启用了：进程里第一次按 InitialMode 定中 / 英；换了应用 / 窗口按 WindowMode 定一次。
    fn apply_modes_on_activate(&self, _client: &AnyObject) {
        let shared = app::start();
        let config = shared.config();
        let mut target: Option<Mode> = None;
        if !self.ivars().initial_mode_done.get() {
            self.ivars().initial_mode_done.set(true);
            target = match config.initial_mode {
                InitialMode::Chinese => Some(Mode::Chinese),
                InitialMode::English => Some(Mode::English),
                InitialMode::Last => None,
            };
        }
        if let Some(key) = self.focus_key() {
            let moved = self.ivars().focus.borrow_mut().moved(&key);
            if moved && target.is_none() {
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
        let frame = {
            let mut input = self.ivars().input.borrow_mut();
            match input.as_mut() {
                Some(input) => input.set_mode(mode),
                None => return,
            }
        };
        if let Some(client) = self.current_client() {
            self.apply_frame(&frame, &client);
        }
    }

    /// 现在这个输入框在哪个应用、哪个窗口（问不到窗口号时只看应用）。
    fn focus_key(&self) -> Option<String> {
        let client = self.current_client()?;
        let bundle: Option<Retained<NSString>> = unsafe { msg_send![&*client, bundleIdentifier] };
        let app = bundle.map(|value| value.to_string()).unwrap_or_default();
        let window: Option<Retained<AnyObject>> = unsafe { msg_send![&*client, window] };
        let number: Option<isize> =
            window.map(|window| unsafe { msg_send![&*window, windowNumber] });
        Some(WindowFocus::key(&app, number))
    }

    /// 语音键（修饰键）：flagsChanged 里看按下 / 松开；是语音键就吃了，别当成普通 Shift 处理。
    fn voice_modifier_changed(&self, event: &NSEvent) -> bool {
        let Some(key) = self.ivars().voice_key.get() else {
            return false;
        };
        if !key.is_modifier() || event.keyCode() != key.key_code {
            return false;
        }
        let flags = event.modifierFlags().0 as u64;
        let down = key.is_down(flags);
        self.with_voice(|voice| {
            if down {
                voice.key_down();
            } else {
                voice.key_up();
            }
        });
        true
    }

    /// 语音键（F 键）：keyDown 时开始听。
    fn voice_key_down(&self, event: &NSEvent) -> bool {
        let Some(key) = self.ivars().voice_key.get() else {
            return false;
        };
        if key.is_modifier() || event.keyCode() != key.key_code {
            return false;
        }
        self.with_voice(|voice| voice.key_down());
        true
    }

    /// 语音键（F 键）：keyUp 时说完。
    fn voice_key_up(&self, event: &NSEvent) -> bool {
        let Some(key) = self.ivars().voice_key.get() else {
            return false;
        };
        if key.is_modifier() || event.keyCode() != key.key_code {
            return false;
        }
        self.with_voice(|voice| voice.key_up());
        true
    }

    fn with_voice(&self, action: impl FnOnce(&Voice)) {
        self.ensure_voice();
        if let Some(voice) = self.ivars().voice.borrow().as_ref() {
            action(voice);
        }
        self.ensure_voice_timer();
    }

    /// 第一次用到语音时建句柄（模型目录在数据目录下的 wtlocal）。
    fn ensure_voice(&self) {
        let shared = app::start();
        let config = shared.config();
        let key = VoiceKey::parse(&config.voice_key).filter(|_| config.voice);
        self.ivars().voice_key.set(key);
        if key.is_none() {
            return;
        }
        if self.ivars().voice.borrow().is_none() {
            let dir = voice::model_dir(&shared.layout.support_dir);
            *self.ivars().voice.borrow_mut() = Voice::new(&dir);
        }
        // macOS 没有单独的录音设备设置项（spec 的 MicDevice 只给 Linux），用系统默认输入
        if let Some(voice) = self.ivars().voice.borrow().as_ref() {
            voice.set_device("");
        }
    }

    /// 停止并释放语音轮询定时器，打破 `NSTimer -> self` 强引用循环。
    fn stop_voice_timer(&self) {
        if let Some(old) = self.ivars().voice_timer.borrow_mut().take() {
            unsafe {
                let _: () = msg_send![&*old, invalidate];
            }
        }
    }

    /// 语音状态轮询的定时器（50 毫秒一次，主线程 run loop）。
    fn ensure_voice_timer(&self) {
        let mut timer = self.ivars().voice_timer.borrow_mut();
        if timer.is_some() {
            return;
        }
        let Some(_mtm) = MainThreadMarker::new() else {
            return;
        };
        let created = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                0.05,
                self.as_any(),
                sel!(pollVoice:),
                None,
                true,
            )
        };
        *timer = Some(created);
    }

    fn cancel_wake(&self) {
        if let Some(old) = self.ivars().wake_timer.borrow_mut().take() {
            unsafe {
                let _: () = msg_send![&*old, invalidate];
            }
        }
    }

    fn schedule_wake(&self, wake_after_ms: u32) {
        self.cancel_wake();
        if wake_after_ms == 0 {
            return;
        }
        let Some(_mtm) = MainThreadMarker::new() else {
            return;
        };
        let interval = (wake_after_ms as f64 / 1000.0).max(0.005);
        let created = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                interval,
                self.as_any(),
                sel!(wakeTick:),
                None,
                false,
            )
        };
        *self.ivars().wake_timer.borrow_mut() = Some(created);
    }

    /// 当前输入框（定时器回调里用；会话调用时用的是同一个）。
    fn current_client(&self) -> Option<Retained<AnyObject>> {
        let client: Option<Retained<AnyObject>> = unsafe { msg_send![self, client] };
        client
    }

    fn as_any(&self) -> &AnyObject {
        // SAFETY: 所有 NSObject 子类都布局成 AnyObject；这里只用来当菜单项的 target。
        unsafe { &*(self as *const Self as *const AnyObject) }
    }

    /// 引擎就绪了就把会话建好（第一次按键、激活时可能还没载入完）。
    fn prepare(&self, client: &AnyObject) -> bool {
        let shared = app::start();
        let Some(engine) = shared.engine() else {
            return false;
        };
        let mut input = self.ivars().input.borrow_mut();
        if input.is_none() {
            let config = shared.config();
            let mut created = Input::attach(
                engine,
                Some(shared.translator()),
                shared.layout.clone(),
                config.clone(),
            );
            let available = archtype_shell::translate::translate_available(&config, &shared.layout);
            let can_edit = self.can_edit_around_caret();
            for problem in created.apply_config(&config, available, can_edit) {
                eprintln!("ArchType: {problem}");
            }
            *input = Some(created);
        }
        let mut config_changed = false;
        if let Some(config) = shared.reload_config_if_changed() {
            if let Some(input) = input.as_mut() {
                let available =
                    archtype_shell::translate::translate_available(&config, &shared.layout);
                let can_edit = self.can_edit_around_caret();
                let problems = input.apply_config(&config, available, can_edit);
                for problem in problems {
                    eprintln!("ArchType: {problem}");
                }
            }
            config_changed = true;
        }
        if config_changed {
            self.hide_panel();
        }
        let _ = client;
        true
    }

    fn handle_key_down(&self, event: &NSEvent, client: &AnyObject) -> Bool {
        let key_code = event.keyCode();
        // 自动配对通过 CGEvent 注入的左/右方向键会回流到 IMK：直接放行给宿主移动光标，
        // 避免清掉 Session::pairs 或被误记为物理按键统计
        if (key_code == 0x7b || key_code == 0x7c) && self.ivars().synthetic_arrows.get() > 0 {
            self.ivars()
                .synthetic_arrows
                .set(self.ivars().synthetic_arrows.get() - 1);
            return Bool::NO;
        }
        let sensitive = secure_input();
        if !event.isARepeat() {
            // 自动重复不算；密码框（安全输入）里的也不记
            app::start().stats().record_key(key_code, sensitive);
        }
        let characters = event.characters().map(|s| s.to_string());
        let ignoring = event.charactersIgnoringModifiers().map(|s| s.to_string());
        let flags = event.modifierFlags().0 as u64;
        let Some(translated) = archtype_shell::keys::translate_key_down(
            key_code,
            characters.as_deref(),
            ignoring.as_deref(),
            flags,
        ) else {
            // 翻不出来的键（F 键、别的键盘布局打出的非 ASCII 字符）：有面板或正在拼字时吃掉，
            // 免得应用里的光标跑到别处
            let mut input = self.ivars().input.borrow_mut();
            if let Some(input) = input.as_mut() {
                if input.has_active_ui() {
                    return Bool::YES;
                }
            }
            return Bool::NO;
        };

        // 匹配自定义快捷键：表情面板、切换中英文、进出互译模式
        let (emoji_match, action) = {
            let config = app::start().config();
            if config.emoji_key.is_some_and(|s| s.matches(translated)) {
                (true, KeyAction::None)
            } else if config.toggle_key.is_some_and(|s| s.matches(translated)) {
                (false, KeyAction::ToggleMode)
            } else if config
                .translate_mode_key
                .is_some_and(|s| s.matches(translated))
            {
                (false, KeyAction::ToggleTranslate)
            } else {
                (false, KeyAction::None)
            }
        };

        if emoji_match {
            let frame = {
                let mut input = self.ivars().input.borrow_mut();
                let Some(input) = input.as_mut() else {
                    return Bool::NO;
                };
                input.toggle_emoji_panel()
            };
            self.apply_frame(&frame, client);
            return Bool::YES;
        }

        let time_ms = monotonic_ms();
        let repeat = event.isARepeat();
        let (prev_char, next_char, has_surrounding) = if sensitive {
            (None, None, false)
        } else {
            chars_around_caret(client)
        };
        let mut hints = if sensitive {
            key_hints::NO_LEARN | key_hints::NO_TRANSLATE
        } else {
            0
        };
        if has_surrounding {
            hints |= key_hints::SURROUNDING;
        }
        let mut key = make_key(
            translated.keysym,
            translated.modifiers.raw(),
            translated.release,
            prev_char,
            next_char,
            hints,
            key_code as u32,
            repeat,
            time_ms,
        );
        key.action = action;

        let frame = {
            let mut input = self.ivars().input.borrow_mut();
            let Some(input) = input.as_mut() else {
                return Bool::NO;
            };
            let frame = input.key(&key);
            if let Some(emoji) = input.last_choice_emoji() {
                archtype_core::recent_emoji::remember(&emoji);
            }
            if let Some(text) = &frame.commit {
                app::start().stats().record_commit(
                    text,
                    input.commit_source(),
                    &input.commit_scheme(),
                    input.last_choice_index(),
                    sensitive,
                );
            }
            frame
        };

        self.apply_frame(&frame, client);
        Bool::from(frame.handled)
    }

    /// 修饰键：Shift 单按切中英（会话按按住多久、有没有按别的键判断）。
    fn handle_flags_changed(&self, event: &NSEvent, client: &AnyObject) {
        let key_code = event.keyCode();
        let raw_flags = event.modifierFlags().0 as u64;
        let mods = Modifiers::from_cocoa(raw_flags);
        let other_mod = mods.contains(Modifiers::CTRL)
            || mods.contains(Modifiers::ALT)
            || mods.contains(Modifiers::SUPER);

        if key_code != virtual_key::SHIFT_LEFT && key_code != virtual_key::SHIFT_RIGHT {
            // Shift 按住期间又按了 Cmd/Ctrl/Option（例如 Cmd+Shift+4）：取消本次 Shift 切换
            if mods.contains(Modifiers::SHIFT) {
                self.ivars().shift_cancelled.set(true);
            }
            return;
        }
        // 优先用设备位（NX_DEVICELSHIFTKEYMASK=0x02 / NX_DEVICERSHIFTKEYMASK=0x04）精确区分左右 Shift
        const NX_DEVICELSHIFTKEYMASK: u64 = 0x0000_0002;
        const NX_DEVICERSHIFTKEYMASK: u64 = 0x0000_0004;
        let device_bits = raw_flags & (NX_DEVICELSHIFTKEYMASK | NX_DEVICERSHIFTKEYMASK);
        let down = if device_bits != 0 {
            if key_code == virtual_key::SHIFT_LEFT {
                raw_flags & NX_DEVICELSHIFTKEYMASK != 0
            } else {
                raw_flags & NX_DEVICERSHIFTKEYMASK != 0
            }
        } else {
            event.modifierFlags().contains(NSEventModifierFlags::Shift)
        };
        if down {
            self.ivars().shift_cancelled.set(other_mod);
            if other_mod {
                return;
            }
        } else if other_mod || self.ivars().shift_cancelled.replace(false) {
            return;
        }
        let keysym = if key_code == virtual_key::SHIFT_LEFT {
            keysym::SHIFT_L
        } else {
            keysym::SHIFT_R
        };
        let sensitive = secure_input();
        let hints = if sensitive {
            key_hints::NO_LEARN | key_hints::NO_TRANSLATE
        } else {
            0
        };
        let key = make_key(
            keysym,
            mods.raw() & !modifier::SHIFT,
            !down,
            None,
            None,
            hints,
            key_code as u32,
            false,
            monotonic_ms(),
        );
        let frame = {
            let mut input = self.ivars().input.borrow_mut();
            match input.as_mut() {
                Some(input) => input.key(&key),
                None => return,
            }
        };
        self.apply_frame(&frame, client);
    }

    /// 把会话的结果写回输入框和候选框。
    fn apply_frame(&self, frame: &archtype_core::session::Frame, client: &AnyObject) {
        if let Some(text) = &frame.commit {
            insert_text(client, text);
        }
        if frame.cursor_delta != 0 {
            let steps = frame.cursor_delta.unsigned_abs().min(8);
            self.ivars()
                .synthetic_arrows
                .set(self.ivars().synthetic_arrows.get().saturating_add(steps));
            move_caret(frame.cursor_delta);
        }
        if frame.delete_next {
            delete_forward(client);
        }
        self.schedule_wake(frame.wake_after_ms);

        let marked = (
            frame.preedit.clone(),
            utf16_offset(&frame.preedit, frame.preedit_cursor),
        );
        if marked.0.is_empty() {
            self.clear_marked(client);
        } else if *self.ivars().last_marked.borrow() != marked {
            let ns = NSString::from_str(&marked.0);
            let selection = NSRange::new(marked.1.min(marked.0.len()), 0);
            let range = NSRange::new(NSNotFound as usize, 0);
            unsafe {
                let _: () = msg_send![client, setMarkedText: &*ns, selectionRange: selection, replacementRange: range];
            }
            *self.ivars().last_marked.borrow_mut() = marked;
        }

        self.update_panel(frame, client);
        // 工具栏打开时也看一眼剪贴板（和切换输入框时一样，只在内存里）
        if matches!(frame.panel, archtype_core::session::Panel::Tool) {
            self.sample_clipboard();
        }
    }

    fn clear_marked(&self, client: &AnyObject) {
        if self.ivars().last_marked.borrow().0.is_empty() {
            return;
        }
        let empty = NSString::from_str("");
        let range = NSRange::new(NSNotFound as usize, 0);
        unsafe {
            let _: () = msg_send![client, setMarkedText: &*empty, selectionRange: range, replacementRange: range];
        }
        *self.ivars().last_marked.borrow_mut() = (String::new(), 0);
    }

    /// 候选框：会话给的一页，画在光标下面。
    fn update_panel(&self, frame: &archtype_core::session::Frame, client: &AnyObject) {
        let page = {
            let mut input = self.ivars().input.borrow_mut();
            let Some(input) = input.as_mut() else {
                return;
            };
            if !input.has_active_ui() {
                self.hide_panel();
                return;
            }
            let config = input.config().clone();
            let shown = input.shown();
            archtype_shell::view::page_from_frame(frame, shown, &config)
        };
        if page.is_empty() {
            self.hide_panel();
            return;
        }

        let mut panel = self.ivars().panel.borrow_mut();
        if panel.is_none() {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let created = CandidatePanel::new(mtm);
            created.set_target(self.as_any());
            *panel = Some(created);
        }
        if let Some(panel) = panel.as_ref() {
            panel.show(&page, caret_rect(client));
        }
    }

    fn hide_panel(&self) {
        if let Some(panel) = self.ivars().panel.borrow().as_ref() {
            panel.hide();
        }
    }

    /// 把还没上屏的输入按当前状态交出去（切输入法、提交）。
    fn flush(&self, client: Option<&AnyObject>) {
        let frame = {
            let mut input = self.ivars().input.borrow_mut();
            match input.as_mut() {
                Some(input) => input.reset(true),
                None => return,
            }
        };
        if let Some(client) = client {
            self.apply_frame(&frame, client);
        }
    }
}

/// 语音提示：「正在听… 波形」后面接最后识别到的几个字，让用户边看边说。
fn voice_hint(status: &str, wave: &str, text: &str) -> String {
    const TAIL: usize = 12;
    let text = text.trim();
    if text.is_empty() {
        return if wave.is_empty() {
            status.to_string()
        } else {
            format!("{status} {wave}")
        };
    }
    let count = text.chars().count();
    let tail: String = if count <= TAIL {
        text.to_string()
    } else {
        text.chars().skip(count - TAIL).collect()
    };
    if wave.is_empty() {
        format!("{status} {tail}")
    } else {
        format!("{status} {wave} {tail}")
    }
}

/// 编辑区的光标：核心给的是 UTF-8 字节偏移，`setMarkedText` 要 UTF-16 码元偏移。
fn utf16_offset(text: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(text.len());
    let mut boundary = clamped;
    while boundary > 0 && !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    text[..boundary].encode_utf16().count()
}

/// 外部命令回给命令行的模式名（和 Linux 的 SetMode 一样）。
fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Chinese => "zh",
        Mode::English => "en",
        Mode::Translate => "translate",
    }
}

/// 往输入框里上屏一段文字。
fn insert_text(client: &AnyObject, text: &str) {
    let ns = NSString::from_str(text);
    let range = NSRange::new(NSNotFound as usize, 0);
    unsafe {
        let _: () = msg_send![client, insertText: &*ns, replacementRange: range];
    }
}

/// 复制文本到系统剪贴板（`VoiceCopy=True`）。
fn copy_to_pasteboard(text: &str) {
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    let ns = NSString::from_str(text);
    let kind = unsafe { NSPasteboardTypeString };
    let _ = pasteboard.setString_forType(&ns, kind);
}

/// 读取插入点前后的单个字符（供 AutoSpace、数字后标点与自动配对上下文判断）。
fn chars_around_caret(client: &AnyObject) -> (Option<char>, Option<char>, bool) {
    let responds_sel: bool = unsafe { msg_send![client, respondsToSelector: sel!(selectedRange)] };
    let responds_sub: bool =
        unsafe { msg_send![client, respondsToSelector: sel!(attributedSubstringFromRange:)] };
    if !responds_sel || !responds_sub {
        return (None, None, false);
    }
    let sel: NSRange = unsafe { msg_send![client, selectedRange] };
    if sel.location == NSNotFound as usize {
        return (None, None, false);
    }
    let responds_len: bool = unsafe { msg_send![client, respondsToSelector: sel!(length)] };
    let doc_len: Option<usize> = if responds_len {
        Some(unsafe { msg_send![client, length] })
    } else {
        None
    };
    let read_char = |loc: usize, take_last: bool| -> Option<char> {
        let len = if take_last {
            2usize.min(loc)
        } else {
            match doc_len {
                Some(total) => 2usize.min(total.saturating_sub(loc)),
                None => 2usize,
            }
        };
        let start = if take_last { loc - len } else { loc };
        if len == 0 {
            return None;
        }
        let range = NSRange::new(start, len);
        let attr: Option<Retained<AnyObject>> =
            unsafe { msg_send![client, attributedSubstringFromRange: range] };
        let attr = attr?;
        let text: Option<Retained<NSString>> = unsafe { msg_send![&*attr, string] };
        let s = text?.to_string();
        if take_last {
            s.chars().next_back()
        } else {
            s.chars().next()
        }
    };
    let prev = if sel.location > 0 {
        read_char(sel.location, true)
    } else {
        None
    };
    let next = read_char(sel.location.saturating_add(sel.length), false);
    (prev, next, true)
}

/// 系统现在是不是安全输入（密码框、终端的安全键盘输入）：统计和学习都不记。
fn secure_input() -> bool {
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn IsSecureEventInputEnabled() -> u8;
    }
    unsafe { IsSecureEventInputEnabled() != 0 }
}

/// 单调递增毫秒时钟（供按键与 `wakeTick:` 共用同一时间基）。
fn monotonic_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// 当前输入法进程是否已获得 macOS 辅助功能权限（发 CGEvent 移动光标的前提）。
fn ax_trusted() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> u8;
    }
    unsafe { AXIsProcessTrusted() != 0 }
}

/// 通过 CoreGraphics 发送一次虚拟键按下与松开（用于自动配对挪光标 / 删右标点）。
fn post_virtual_key(key_code: u16) {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreateKeyboardEvent(
            source: *const std::ffi::c_void,
            virtual_key: u16,
            key_down: bool,
        ) -> *mut std::ffi::c_void;
        fn CGEventPost(tap: u32, event: *mut std::ffi::c_void);
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const std::ffi::c_void);
    }
    const K_CG_HID_EVENT_TAP: u32 = 0;
    unsafe {
        let down = CGEventCreateKeyboardEvent(std::ptr::null(), key_code, true);
        if !down.is_null() {
            CGEventPost(K_CG_HID_EVENT_TAP, down);
            CFRelease(down);
        }
        let up = CGEventCreateKeyboardEvent(std::ptr::null(), key_code, false);
        if !up.is_null() {
            CGEventPost(K_CG_HID_EVENT_TAP, up);
            CFRelease(up);
        }
    }
}

/// 按 `frame.cursor_delta` 左右移动光标（负数左移、正数右移）。
fn move_caret(delta: i32) {
    const VK_LEFT: u16 = 0x7b;
    const VK_RIGHT: u16 = 0x7c;
    let key = if delta < 0 { VK_LEFT } else { VK_RIGHT };
    let steps = delta.unsigned_abs().min(8);
    for _ in 0..steps {
        post_virtual_key(key);
    }
}

/// 成对退格时删除光标右侧的配对标点（优先用 IMK `replacementRange`，不可用时发 Forward Delete）。
fn delete_forward(client: &AnyObject) {
    const VK_FORWARD_DELETE: u16 = 0x75;
    let responds_sel: bool = unsafe { msg_send![client, respondsToSelector: sel!(selectedRange)] };
    if responds_sel {
        let sel: NSRange = unsafe { msg_send![client, selectedRange] };
        if sel.location != NSNotFound as usize {
            let (_, next_char, _) = chars_around_caret(client);
            let del_len = next_char.map_or(1, char::len_utf16);
            let empty = NSString::from_str("");
            let range = NSRange::new(sel.location, del_len);
            unsafe {
                let _: () = msg_send![client, insertText: &*empty, replacementRange: range];
            }
            return;
        }
    }
    post_virtual_key(VK_FORWARD_DELETE);
}

/// 光标（插入点）的屏幕矩形，候选框画在它下面。
fn caret_rect(client: &AnyObject) -> NSRect {
    let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
    unsafe {
        let _: *mut AnyObject = msg_send![
            client,
            attributesForCharacterIndex: 0usize,
            lineHeightRectangle: &mut rect
        ];
    }
    rect
}

/// 输入法菜单里的「设置…」：另起一个进程打开设置窗口（输入法进程里开窗口会和输入框抢焦点）。
/// 另起设置窗口（输入法进程里开窗口会和输入框抢焦点）。`page` 是 NSH 的页名（general/words/voice）。
fn open_settings_app(page: Option<&str>) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut command = std::process::Command::new(exe);
    command.arg("--settings");
    if let Some(page) = page {
        command.arg(page);
    }
    let _ = command.spawn();
}

fn show_message(title: &str, text: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(text));
    alert.runModal();
}

fn show_about_panel() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("ArchType 输入法"));
    let text = format!("版本 {}（{}）", app::version(), app::bundle_id());
    alert.setInformativeText(&NSString::from_str(&text));
    alert.runModal();
}

/// 向 Objective-C 运行时显式注册 `ArchTypeController`（供 `IMKServer` 按 Info.plist 查找）。
pub fn register() {
    let _ = Controller::class();
}
