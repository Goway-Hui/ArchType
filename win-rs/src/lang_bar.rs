//! Windows 任务栏 / 语言栏输入模式按钮（`ITfLangBarItemButton` + `ITfSource`）。
//!
//! 在 Windows 10/11 任务栏通知区域显示原生 `中` / `英` / `译` 图标：
//! - 左键点击：在中英文模式间切换；
//! - 右键点击：弹出菜单（切换中/英、打开 ArchType 设置、自定义词库、检查更新）。

use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};

use archtype_core::session::Mode;
use windows::core::{implement, IUnknown, Interface, Result, BSTR, GUID, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, E_FAIL, E_INVALIDARG, HWND, LPARAM, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE,
    DT_VCENTER, FW_SEMIBOLD, HBITMAP, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
    REG_VALUE_TYPE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::TextServices::{
    ITfLangBarItemButton, ITfLangBarItemButton_Impl, ITfLangBarItemSink, ITfLangBarItem_Impl,
    ITfMenu, ITfSource, ITfSource_Impl, TfLBIClick, TF_LANGBARITEMINFO, TF_LBI_CLK_LEFT,
    TF_LBI_CLK_RIGHT, TF_LBI_ICON, TF_LBI_STATUS, TF_LBI_STYLE_BTN_BUTTON,
    TF_LBI_STYLE_SHOWNINTRAY, TF_LBI_TEXT, TF_LBI_TOOLTIP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyMenu, GetSystemMetrics, PostMessageW,
    SetForegroundWindow, TrackPopupMenuEx, HICON, ICONINFO, MF_SEPARATOR, MF_STRING, SM_CXSMICON,
    SM_CYSMICON, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    WM_NULL,
};

use crate::{CLSID_TEXTSERVICE, GUID_LBI_INPUTMODE};

const MENU_TOGGLE_MODE: u32 = 101;
const MENU_OPEN_SETTINGS: u32 = 102;
const MENU_OPEN_CUSTOM_WORDS: u32 = 103;
const MENU_CHECK_UPDATE: u32 = 104;

const SINK_COOKIE: u32 = 1;

/// 任务栏语言栏图标内部共享状态，供 `TextService` 更新当前模式并通知系统重绘。
pub(crate) struct LangBarInner {
    mode: Cell<Mode>,
    msg_hwnd: Cell<HWND>,
    toggle_msg: u32,
    sink: RefCell<Option<ITfLangBarItemSink>>,
}

impl LangBarInner {
    pub(crate) fn new(msg_hwnd: HWND, toggle_msg: u32) -> Self {
        Self {
            mode: Cell::new(Mode::Chinese),
            msg_hwnd: Cell::new(msg_hwnd),
            toggle_msg,
            sink: RefCell::new(None),
        }
    }

    pub(crate) fn set_msg_hwnd(&self, hwnd: HWND) {
        self.msg_hwnd.set(hwnd);
    }

    pub(crate) fn set_mode(&self, mode: Mode) {
        if self.mode.replace(mode) == mode {
            return;
        }
        // 先克隆出 sink 并释放 RefCell 借用，防止 OnUpdate 回调重入 UnadviseSink/AdviseSink 触发 BorrowMutError。
        let sink = self.sink.borrow().clone();
        if let Some(sink) = sink {
            unsafe {
                let _ = sink.OnUpdate(TF_LBI_ICON | TF_LBI_TOOLTIP | TF_LBI_TEXT | TF_LBI_STATUS);
            }
        }
    }

    pub(crate) fn clear_sink(&self) {
        *self.sink.borrow_mut() = None;
    }

    fn mode_char(&self) -> &'static str {
        match self.mode.get() {
            Mode::Chinese => "中",
            Mode::English => "英",
            Mode::Translate => "译",
        }
    }

    fn tooltip(&self) -> &'static str {
        match self.mode.get() {
            Mode::Chinese => "ArchType · 中文输入（点击切换）",
            Mode::English => "ArchType · 英文输入（点击切换）",
            Mode::Translate => "ArchType · 翻译模式（点击切换）",
        }
    }

    fn request_toggle(&self) {
        let hwnd = self.msg_hwnd.get();
        if !hwnd.is_invalid() {
            unsafe {
                let _ = PostMessageW(hwnd, self.toggle_msg, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn handle_menu_id(&self, id: u32) {
        match id {
            MENU_TOGGLE_MODE => self.request_toggle(),
            MENU_OPEN_SETTINGS => launch_settings(None),
            MENU_OPEN_CUSTOM_WORDS => launch_settings(Some("--page words")),
            MENU_CHECK_UPDATE => launch_settings(Some("--page update")),
            _ => {}
        }
    }
}

#[implement(ITfLangBarItemButton, ITfSource)]
pub(crate) struct LangBarButton {
    pub(crate) inner: std::rc::Rc<LangBarInner>,
}

impl LangBarButton {
    pub(crate) fn new(inner: std::rc::Rc<LangBarInner>) -> Self {
        Self { inner }
    }
}

impl ITfLangBarItem_Impl for LangBarButton_Impl {
    fn GetInfo(&self, pinfo: *mut TF_LANGBARITEMINFO) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            if pinfo.is_null() {
                return Err(E_INVALIDARG.into());
            }
            let mut info = TF_LANGBARITEMINFO {
                clsidService: CLSID_TEXTSERVICE,
                guidItem: GUID_LBI_INPUTMODE,
                dwStyle: TF_LBI_STYLE_BTN_BUTTON | TF_LBI_STYLE_SHOWNINTRAY,
                ulSort: 0,
                szDescription: [0; 32],
            };
            for (slot, unit) in info
                .szDescription
                .iter_mut()
                .zip("ArchType 输入模式".encode_utf16())
            {
                *slot = unit;
            }
            unsafe { *pinfo = info };
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn GetStatus(&self) -> Result<u32> {
        Ok(0)
    }

    fn Show(&self, _fshow: windows::Win32::Foundation::BOOL) -> Result<()> {
        Ok(())
    }

    fn GetTooltipString(&self) -> Result<BSTR> {
        catch_unwind(AssertUnwindSafe(|| {
            Ok(BSTR::from(self.this.inner.tooltip()))
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }
}

impl ITfLangBarItemButton_Impl for LangBarButton_Impl {
    fn OnClick(&self, click: TfLBIClick, pt: &POINT, _prcarea: *const RECT) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            if click == TF_LBI_CLK_LEFT {
                self.this.inner.request_toggle();
            } else if click == TF_LBI_CLK_RIGHT {
                show_context_menu(&self.this.inner, *pt);
            }
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn InitMenu(&self, pmenu: Option<&ITfMenu>) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            let Some(menu) = pmenu else {
                return Ok(());
            };
            let toggle_label = match self.this.inner.mode.get() {
                Mode::Chinese => "切换到英文模式",
                Mode::English | Mode::Translate => "切换到中文模式",
            };
            add_tf_menu_item(menu, MENU_TOGGLE_MODE, toggle_label);
            add_tf_menu_item(menu, MENU_OPEN_SETTINGS, "打开 ArchType 设置");
            add_tf_menu_item(menu, MENU_OPEN_CUSTOM_WORDS, "自定义词库");
            add_tf_menu_item(menu, MENU_CHECK_UPDATE, "检查更新");
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn OnMenuSelect(&self, wid: u32) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            self.this.inner.handle_menu_id(wid);
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn GetIcon(&self) -> Result<HICON> {
        catch_unwind(AssertUnwindSafe(|| {
            render_mode_icon(self.this.inner.mode_char()).ok_or_else(|| E_FAIL.into())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn GetText(&self) -> Result<BSTR> {
        catch_unwind(AssertUnwindSafe(|| {
            Ok(BSTR::from(self.this.inner.mode_char()))
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }
}

impl ITfSource_Impl for LangBarButton_Impl {
    fn AdviseSink(&self, riid: *const GUID, punk: Option<&IUnknown>) -> Result<u32> {
        catch_unwind(AssertUnwindSafe(|| {
            if riid.is_null() {
                return Err(E_INVALIDARG.into());
            }
            if unsafe { *riid } != ITfLangBarItemSink::IID {
                return Err(E_INVALIDARG.into());
            }
            let Some(punk) = punk else {
                return Err(E_INVALIDARG.into());
            };
            let sink: ITfLangBarItemSink = punk.cast()?;
            *self.this.inner.sink.borrow_mut() = Some(sink);
            Ok(SINK_COOKIE)
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn UnadviseSink(&self, dwcookie: u32) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            if dwcookie == SINK_COOKIE {
                *self.this.inner.sink.borrow_mut() = None;
            }
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }
}

fn add_tf_menu_item(menu: &ITfMenu, id: u32, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let _ = menu.AddMenuItem(
            id,
            0,
            HBITMAP::default(),
            HBITMAP::default(),
            &wide,
            std::ptr::null_mut(),
        );
    }
}

fn show_context_menu(inner: &LangBarInner, pt: POINT) {
    let hwnd = inner.msg_hwnd.get();
    if hwnd.is_invalid() {
        return;
    }
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let toggle = match inner.mode.get() {
            Mode::Chinese => "切换到英文模式",
            Mode::English | Mode::Translate => "切换到中文模式",
        };
        append_menu(menu, MENU_TOGGLE_MODE, toggle);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_menu(menu, MENU_OPEN_SETTINGS, "打开 ArchType 设置");
        append_menu(menu, MENU_OPEN_CUSTOM_WORDS, "自定义词库");
        append_menu(menu, MENU_CHECK_UPDATE, "检查更新");

        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(
            menu,
            (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        );
        // MSDN：弹出托盘右键菜单后投递 WM_NULL，保证点外部空白处能立刻收起菜单
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        if cmd.0 > 0 {
            inner.handle_menu_id(cmd.0 as u32);
        }
    }
}

fn append_menu(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, id: u32, text: &str) {
    let w = crate::paths::wide(text);
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(w.as_ptr()));
    }
}

fn launch_settings(args: Option<&str>) {
    let exe = crate::paths::install_dir().join("ArchType 设置.exe");
    if !exe.is_file() {
        return;
    }
    let verb = crate::paths::wide("open");
    let file = crate::paths::wide(&exe.to_string_lossy());
    let params = args.map(crate::paths::wide);
    let dir = crate::paths::wide(&crate::paths::install_dir().to_string_lossy());
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            params
                .as_ref()
                .map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr())),
            PCWSTR(dir.as_ptr()),
            SW_SHOWNORMAL,
        );
    }
}

/// 探测 Windows 任务栏是否浅色主题（决定托盘 `中/英/译` 文字是深色还是白色）。
fn taskbar_is_light() -> bool {
    let sub = crate::paths::wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = crate::paths::wide("SystemUsesLightTheme");
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            0,
            KEY_READ,
            &mut key,
        )
        .is_err()
        {
            return false;
        }
        let mut kind = REG_DWORD;
        let mut value = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut kind as *mut REG_VALUE_TYPE),
            Some(&mut value as *mut u32 as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(key);
        ok && kind == REG_DWORD && value != 0
    }
}

/// 生成清晰的任务栏单字图标（32bpp 带透明通道的 `HICON`，浅色任务栏用深灰字，深色任务栏用白字）。
fn render_mode_icon(glyph: &str) -> Option<HICON> {
    unsafe {
        let w = GetSystemMetrics(SM_CXSMICON).clamp(16, 64);
        let h = GetSystemMetrics(SM_CYSMICON).clamp(16, 64);
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(color_bmp) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let mut mask_bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(mask_bmp) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut mask_bits, None, 0)
        else {
            let _ = DeleteObject(color_bmp);
            let _ = DeleteDC(dc);
            return None;
        };

        let old_bmp = SelectObject(dc, color_bmp);
        let pixel_count = (w * h) as usize;
        // 先填黑底再画白字，以此亮度作为 alpha 通道，随后把文字 RGB 设为浅/深主题前景色。
        std::ptr::write_bytes(bits as *mut u8, 0, pixel_count * 4);
        std::ptr::write_bytes(mask_bits as *mut u8, 0, pixel_count * 4);

        let face = crate::paths::wide("Microsoft YaHei UI");
        let mut face_buf = [0u16; 32];
        for (slot, unit) in face_buf.iter_mut().zip(face.iter().copied()) {
            *slot = unit;
        }
        let font_px = -((h as f32 * 0.82).round() as i32);
        let font = CreateFontW(
            font_px,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            ANTIALIASED_QUALITY.0 as u32,
            0,
            PCWSTR(face_buf.as_ptr()),
        );
        let old_font = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FF_FFFF));
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        let mut wide: Vec<u16> = glyph.encode_utf16().collect();
        DrawTextW(
            dc,
            &mut wide,
            &mut rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        let _ = SelectObject(dc, old_font);
        let _ = SelectObject(dc, old_bmp);
        let _ = DeleteObject(font);
        let _ = DeleteDC(dc);

        // 把灰度亮度转为预乘 BGRA alpha 通道
        let (fg_r, fg_g, fg_b): (u32, u32, u32) = if taskbar_is_light() {
            (0x18, 0x18, 0x18)
        } else {
            (0xFF, 0xFF, 0xFF)
        };
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, pixel_count);
        for px in pixels.iter_mut() {
            let r = (*px >> 16) & 0xff;
            let g = (*px >> 8) & 0xff;
            let b = *px & 0xff;
            let alpha = ((r * 30 + g * 59 + b * 11) / 100).min(255);
            if alpha == 0 {
                *px = 0;
            } else {
                let pr = (fg_r * alpha) / 255;
                let pg = (fg_g * alpha) / 255;
                let pb = (fg_b * alpha) / 255;
                *px = (alpha << 24) | (pr << 16) | (pg << 8) | pb;
            }
        }

        let icon_info = ICONINFO {
            fIcon: windows::Win32::Foundation::TRUE,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&icon_info).ok();
        let _ = DeleteObject(color_bmp);
        let _ = DeleteObject(mask_bmp);
        icon
    }
}
