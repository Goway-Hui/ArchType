//! Windows 候选窗口与模式提示浮条：Direct2D + DirectWrite 自绘（支持彩色 Emoji、
//! Win11 原生圆角、阴影、深浅色主题、多屏混合 DPI、悬停高亮与滚轮/按钮翻页），
//! 并在 Direct2D 不可用时平滑回退到 GDI 绘制。
//!
//! 排版（横/竖排、6 列展开网格、翻页命中）在 `archtype_shell::panel`，
//! 这里负责文字测量、绘制、窗口定位与鼠标交互。

use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant, SystemTime};

use archtype_shell::panel::{
    hit_test, label_for, layout, Hit, Layout, Page, TextMeasurer, LABEL_GAP, LABEL_SCALE,
    NAV_BUTTON_W, PADDING_X, PADDING_Y, PILL_PAD_X, PILL_PAD_Y, RADIUS,
};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, EndPaint, FillRect, GetDC, GetMonitorInfoW,
    GetStockObject, GetTextExtentPoint32W, InvalidateRect, MonitorFromRect, ReleaseDC, RoundRect,
    SelectObject, SetBkMode, SetTextAlign, SetTextColor, TextOutW, ValidateRect, CLEARTYPE_QUALITY,
    DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL, HDC, HFONT, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, NULL_PEN, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY,
    TA_LEFT, TA_TOP, TRANSPARENT,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    GetAwarenessFromDpiAwarenessContext, GetDpiForMonitor, GetDpiForWindow,
    GetThreadDpiAwarenessContext, DPI_AWARENESS_PER_MONITOR_AWARE, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetSystemMetrics, KillTimer,
    LoadCursorW, PostMessageW, RegisterClassW, SetCursor, SetTimer, SetWindowPos, ShowWindow,
    CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, IDC_ARROW, MA_NOACTIVATE,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_HIDE, WM_APP, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_POPUP,
};

/// 候选框回传给 TSF 的鼠标动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateAction {
    Click(usize),
    PrevPage,
    NextPage,
}

const WM_ARCHTYPE_ACTION: u32 = WM_APP + 1;
const ACTION_CLICK: usize = 1;
const ACTION_PREV: usize = 2;
const ACTION_NEXT: usize = 3;

const CLASS_NAME: PCWSTR = w!("ArchTypeCandidate");
const TOAST_CLASS_NAME: PCWSTR = w!("ArchTypeModeToast");
const TIMER_TOAST_HIDE: usize = 1;
const TOAST_DURATION_MS: u32 = 900;

thread_local! {
    static WINDOW: RefCell<Option<CandidateWindow>> = const { RefCell::new(None) };
    static TOAST: RefCell<Option<ModeToast>> = const { RefCell::new(None) };
    static D2D_CTX: RefCell<Option<D2dFactories>> = const { RefCell::new(None) };
    static THEME_CACHE: RefCell<ThemeCache> = RefCell::new(ThemeCache::default());
}

struct D2dFactories {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
}

#[derive(Default)]
struct ThemeCache {
    dark: bool,
    pink: bool,
    state_shade: Option<bool>,
    state_mtime: Option<SystemTime>,
    checked_at: Option<Instant>,
}

#[derive(Clone, Copy)]
struct Palette {
    bg: (u8, u8, u8),
    border: (u8, u8, u8),
    text: (u8, u8, u8),
    muted: (u8, u8, u8),
    accent: (u8, u8, u8),
    on_accent: (u8, u8, u8),
    on_accent_muted: (u8, u8, u8),
    hover: (u8, u8, u8),
}

impl Palette {
    fn for_theme(dark: bool, pink: bool) -> Self {
        match (dark, pink) {
            (true, true) => Self {
                bg: (0x25, 0x1B, 0x21),
                border: (0x3B, 0x2B, 0x34),
                text: (0xF7, 0xEE, 0xF2),
                muted: (0xA6, 0x8E, 0x9B),
                accent: (0xF4, 0x72, 0x9C),
                on_accent: (0xFF, 0xFF, 0xFF),
                on_accent_muted: (0xFF, 0xD6, 0xE5),
                hover: (0x35, 0x24, 0x2E),
            },
            (false, true) => Self {
                bg: (0xFF, 0xFF, 0xFF),
                border: (0xF1, 0xE2, 0xE8),
                text: (0x26, 0x18, 0x20),
                muted: (0x7C, 0x66, 0x72),
                accent: (0xE5, 0x53, 0x81),
                on_accent: (0xFF, 0xFF, 0xFF),
                on_accent_muted: (0xFF, 0xE0, 0xEA),
                hover: (0xFC, 0xEB, 0xF1),
            },
            (true, false) => Self {
                bg: (0x1B, 0x22, 0x2E),
                border: (0x2A, 0x34, 0x46),
                text: (0xEC, 0xF1, 0xF8),
                muted: (0x8C, 0x9A, 0xB0),
                accent: (0x4B, 0x8B, 0xFF),
                on_accent: (0xFF, 0xFF, 0xFF),
                on_accent_muted: (0xDB, 0xEA, 0xFE),
                hover: (0x22, 0x2B, 0x3A),
            },
            (false, false) => Self {
                bg: (0xFF, 0xFF, 0xFF),
                border: (0xE2, 0xE8, 0xF2),
                text: (0x15, 0x1D, 0x2B),
                muted: (0x62, 0x70, 0x86),
                accent: (0x2F, 0x6F, 0xED),
                on_accent: (0xFF, 0xFF, 0xFF),
                on_accent_muted: (0xDC, 0xE8, 0xFF),
                hover: (0xEA, 0xF1, 0xFE),
            },
        }
    }
}

fn d2d_color((r, g, b): (u8, u8, u8), a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

fn colorref((r, g, b): (u8, u8, u8)) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

/// 磅（pt）转 DIP（96 DPI 下的逻辑像素）：`1 pt = 96/72 = 4/3 DIP`。
fn pt_to_dip(pt: f64) -> f64 {
    (pt * 96.0 / 72.0).max(10.0)
}

struct CandidateWindow {
    hwnd: HWND,
    target: Option<ID2D1HwndRenderTarget>,
    page: Page,
    layout: Layout,
    scale: f64,
    dark: bool,
    pink: bool,
    hovered: Option<Hit>,
    tracking_mouse: bool,
    on_action: Option<Box<dyn Fn(CandidateAction)>>,
}

struct ModeToast {
    hwnd: HWND,
    target: Option<ID2D1HwndRenderTarget>,
    label: String,
    scale: f64,
    dark: bool,
    pink: bool,
}

fn empty_layout() -> Layout {
    Layout {
        widths: Vec::new(),
        positions: Vec::new(),
        size: (1.0, 1.0),
        row_height: 1.0,
        top_height: 0.0,
        line_height: 1.0,
        prev_rect: None,
        next_rect: None,
    }
}

fn ensure_factories() -> Option<D2dFactories> {
    D2D_CTX.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            let d2d: ID2D1Factory =
                unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }.ok()?;
            let dwrite: IDWriteFactory =
                unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.ok()?;
            *slot = Some(D2dFactories { d2d, dwrite });
        }
        slot.as_ref().map(|ctx| D2dFactories {
            d2d: ctx.d2d.clone(),
            dwrite: ctx.dwrite.clone(),
        })
    })
}

/// 判断候选框的深浅与蓝/粉配色：读 `%APPDATA%\ArchType\state.json` 的 `candidateShade` 与 `palette`，
/// 深浅未设或为 `"system"` 时跟随 Windows 系统深浅色（`AppsUseLightTheme`）。
fn current_theme() -> (bool, bool) {
    THEME_CACHE.with(|slot| {
        let mut cache = slot.borrow_mut();
        if let Some(t) = cache.checked_at {
            if t.elapsed() < Duration::from_millis(800) {
                return (cache.dark, cache.pink);
            }
        }
        let state_path = crate::paths::support_dir().join("state.json");
        let mtime = std::fs::metadata(&state_path)
            .and_then(|m| m.modified())
            .ok();
        if cache.checked_at.is_none() || mtime != cache.state_mtime {
            let text = std::fs::read_to_string(&state_path).unwrap_or_default();
            cache.state_shade = parse_state_str(&text, "candidateShade").and_then(|v| match v {
                "dark" => Some(true),
                "light" => Some(false),
                _ => None,
            });
            cache.pink = parse_state_str(&text, "palette") == Some("pink");
            cache.state_mtime = mtime;
        }
        let dark = cache.state_shade.unwrap_or_else(windows_system_dark);
        cache.dark = dark;
        cache.checked_at = Some(Instant::now());
        (dark, cache.pink)
    })
}

fn parse_state_str<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let idx = text.find(&needle)?;
    let after = text[idx + needle.len()..].trim_start();
    let after = after.strip_prefix(':')?.trim_start();
    let rest = after.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn windows_system_dark() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut value: u32 = 1;
        let mut size = std::mem::size_of::<u32>() as u32;
        let mut kind = REG_DWORD;
        let ok = RegQueryValueExW(
            hkey,
            w!("AppsUseLightTheme"),
            None,
            Some(&mut kind),
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok && value == 0
    }
}

/// 根据目标光标所在显示器取工作区与有效 DPI，避免多屏混合 DPI 首帧缩放错乱。
fn monitor_work_and_scale(caret: RECT, fallback_hwnd: HWND) -> ((i32, i32, i32, i32), f64) {
    unsafe {
        let monitor = MonitorFromRect(&caret, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            let r = info.rcWork;
            (r.left, r.top, r.right, r.bottom)
        } else {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            (vx, vy, vx + vw, vy + vh)
        };
        let per_monitor = GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext())
            == DPI_AWARENESS_PER_MONITOR_AWARE;
        let mut dpi_x = 0u32;
        let mut dpi_y = 0u32;
        let dpi = if per_monitor
            && GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
            && dpi_x > 0
        {
            dpi_x
        } else {
            GetDpiForWindow(fallback_hwnd)
        };
        let scale = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
        (work, scale)
    }
}

pub fn show(page: &Page, caret: RECT, on_action: Box<dyn Fn(CandidateAction)>) {
    let (dark, pink) = current_theme();
    let factories = ensure_factories();

    // 在释放 WINDOW 的 RefCell 借用后再调 SetWindowPos / InvalidateRect，
    // 防止 Win32 同步重入 wndproc 触发 RefCell BorrowError 崩溃宿主进程。
    let placement = WINDOW.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            let hwnd = create_popup_window(CLASS_NAME, wndproc)?;
            *slot = Some(CandidateWindow {
                hwnd,
                target: None,
                page: Page::default(),
                layout: empty_layout(),
                scale: 1.0,
                dark,
                pink,
                hovered: None,
                tracking_mouse: false,
                on_action: None,
            });
        }
        let window = slot.as_mut().unwrap();
        let ((left, top, right, bottom), scale) = monitor_work_and_scale(caret, window.hwnd);

        let computed = if let Some(ctx) = &factories {
            let measurer = DWriteMeasurer::new(&ctx.dwrite, page.font_size);
            layout(page, &measurer)
        } else {
            let measurer = GdiMeasurer { scale };
            layout(page, &measurer)
        };

        window.page = page.clone();
        window.layout = computed;
        window.scale = scale;
        window.dark = dark;
        window.pink = pink;
        window.hovered = None;
        window.on_action = Some(on_action);

        let max_w = (right - left - 16).max(200);
        let natural_w = (window.layout.size.0 * scale).ceil().max(1.0) as i32;
        let width = natural_w.min(max_w);
        if width < natural_w {
            // 窗口被屏幕宽度夹紧时把 ‹/› 翻页按钮同步收回可见右缘，避免被裁切出窗外
            let clamped_dip = width as f64 / scale;
            let next_x = (clamped_dip - PADDING_X - NAV_BUTTON_W).max(PADDING_X);
            let prev_x = (next_x - NAV_BUTTON_W - 2.0).max(PADDING_X);
            if let Some(ref mut r) = window.layout.next_rect {
                r.0 = next_x;
            }
            if let Some(ref mut r) = window.layout.prev_rect {
                r.0 = prev_x;
            }
        }
        let height = (window.layout.size.1 * scale).ceil().max(1.0) as i32;
        let gap = (6.0 * scale).round() as i32;

        let x = caret.left.clamp(left, (right - width).max(left));
        let mut y = caret.bottom + gap;
        if y + height > bottom {
            y = caret.top - height - gap;
        }
        let y = y.clamp(top, (bottom - height).max(top));

        Some((window.hwnd, x, y, width, height, dark))
    });

    if let Some((hwnd, x, y, width, height, dark)) = placement {
        apply_dwm_style(hwnd, dark);
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(hwnd, None, BOOL::from(false));
        }
    }
}

pub fn hide() {
    let hwnd = WINDOW.with(|slot| {
        let mut slot = slot.borrow_mut();
        slot.as_mut().map(|w| {
            w.hovered = None;
            w.on_action = None;
            w.tracking_mouse = false;
            w.page = Page::default();
            w.hwnd
        })
    });
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// 停用文本服务时销毁线程局部的候选窗与模式提示浮条，释放 HWND、D2D 目标与闭包引用。
pub fn destroy() {
    let win_hwnd = WINDOW.with(|slot| slot.borrow_mut().take().map(|w| w.hwnd));
    let toast_hwnd = TOAST.with(|slot| slot.borrow_mut().take().map(|t| t.hwnd));
    unsafe {
        if let Some(hwnd) = win_hwnd {
            let _ = DestroyWindow(hwnd);
        }
        if let Some(hwnd) = toast_hwnd {
            let _ = KillTimer(hwnd, TIMER_TOAST_HIDE);
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// 在光标旁短暂弹出模式提示浮条（`中` / `英` / `译`），约 0.9 秒后自动隐藏。
pub fn show_mode_toast(label: &str, caret: RECT) {
    if label.is_empty() {
        return;
    }
    let (dark, pink) = current_theme();
    let placement = TOAST.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            let hwnd = create_popup_window(TOAST_CLASS_NAME, toast_wndproc)?;
            *slot = Some(ModeToast {
                hwnd,
                target: None,
                label: String::new(),
                scale: 1.0,
                dark,
                pink,
            });
        }
        let toast = slot.as_mut().unwrap();
        let ((left, top, right, bottom), scale) = monitor_work_and_scale(caret, toast.hwnd);
        toast.label = label.to_string();
        toast.scale = scale;
        toast.dark = dark;
        toast.pink = pink;

        let width = (38.0 * scale).ceil() as i32;
        let height = (34.0 * scale).ceil() as i32;
        let gap = (8.0 * scale).round() as i32;
        let x = (caret.left).clamp(left, (right - width).max(left));
        let mut y = caret.bottom + gap;
        if y + height > bottom {
            y = caret.top - height - gap;
        }
        let y = y.clamp(top, (bottom - height).max(top));
        Some((toast.hwnd, x, y, width, height, dark))
    });

    if let Some((hwnd, x, y, width, height, dark)) = placement {
        apply_dwm_style(hwnd, dark);
        unsafe {
            let _ = KillTimer(hwnd, TIMER_TOAST_HIDE);
            let _ = SetTimer(hwnd, TIMER_TOAST_HIDE, TOAST_DURATION_MS, None);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(hwnd, None, BOOL::from(false));
        }
    }
}

#[allow(dead_code)]
pub fn hide_mode_toast() {
    let hwnd = TOAST.with(|slot| slot.borrow().as_ref().map(|t| t.hwnd));
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = KillTimer(hwnd, TIMER_TOAST_HIDE);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

fn apply_dwm_style(hwnd: HWND, dark: bool) {
    unsafe {
        let pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&pref as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            std::mem::size_of_val(&pref) as u32,
        );
        let dark_flag = BOOL::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark_flag as *const BOOL).cast(),
            std::mem::size_of_val(&dark_flag) as u32,
        );
    }
}

fn create_popup_window(
    class_name: PCWSTR,
    proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) -> Option<HWND> {
    unsafe {
        let hinst = crate::dll_hinstance();
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: Some(proc),
            hInstance: hinst,
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("ArchType"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            hinst,
            None,
        )
        .ok()?;
        let _ = ShowWindow(hwnd, SW_HIDE);
        Some(hwnd)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    catch_unwind(AssertUnwindSafe(|| {
        handle_wndproc(hwnd, msg, wparam, lparam)
    }))
    .unwrap_or_else(|_| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}

fn handle_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => unsafe {
            if let Ok(cursor) = LoadCursorW(HINSTANCE::default(), IDC_ARROW) {
                let _ = SetCursor(cursor);
            }
            LRESULT(1)
        },
        WM_PAINT => {
            WINDOW.with(|slot| {
                let mut slot = slot.borrow_mut();
                if let Some(window) = slot.as_mut() {
                    if window.hwnd == hwnd {
                        paint(window);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xffff) as i16 as f64;
            let y = ((lparam.0 >> 16) & 0xffff) as i16 as f64;
            let (changed, need_track) = WINDOW.with(|slot| {
                let mut slot = slot.borrow_mut();
                let Some(window) = slot.as_mut() else {
                    return (false, false);
                };
                if window.hwnd != hwnd {
                    return (false, false);
                }
                let hit = hit_test(&window.layout, x / window.scale, y / window.scale);
                let changed = hit != window.hovered;
                window.hovered = hit;
                let need_track = !window.tracking_mouse;
                window.tracking_mouse = true;
                (changed, need_track)
            });
            if need_track {
                unsafe {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            if changed {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, BOOL::from(false));
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let changed = WINDOW.with(|slot| {
                let mut slot = slot.borrow_mut();
                let Some(window) = slot.as_mut() else {
                    return false;
                };
                if window.hwnd != hwnd {
                    return false;
                }
                window.tracking_mouse = false;
                window.hovered.take().is_some()
            });
            if changed {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, BOOL::from(false));
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xffff) as i16 as f64;
            let y = ((lparam.0 >> 16) & 0xffff) as i16 as f64;
            let hit = WINDOW.with(|slot| {
                let slot = slot.borrow();
                let window = slot.as_ref()?;
                if window.hwnd != hwnd {
                    return None;
                }
                hit_test(&window.layout, x / window.scale, y / window.scale)
            });
            if let Some(hit) = hit {
                let (kind, arg) = match hit {
                    Hit::Item(index) => (ACTION_CLICK, index as isize),
                    Hit::PrevPage => (ACTION_PREV, 0),
                    Hit::NextPage => (ACTION_NEXT, 0),
                };
                unsafe {
                    let _ = PostMessageW(hwnd, WM_ARCHTYPE_ACTION, WPARAM(kind), LPARAM(arg));
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xffff) as i16;
            if delta != 0 {
                let kind = if delta > 0 { ACTION_PREV } else { ACTION_NEXT };
                unsafe {
                    let _ = PostMessageW(hwnd, WM_ARCHTYPE_ACTION, WPARAM(kind), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_ARCHTYPE_ACTION => {
            let action = match wparam.0 {
                ACTION_CLICK => Some(CandidateAction::Click(lparam.0.max(0) as usize)),
                ACTION_PREV => Some(CandidateAction::PrevPage),
                ACTION_NEXT => Some(CandidateAction::NextPage),
                _ => None,
            };
            if let Some(action) = action {
                // 暂时取出回调，执行完如未被新的 show() 替换则放回，避免连续点击失效且不持 RefCell 借用。
                let cb =
                    WINDOW.with(|slot| slot.borrow_mut().as_mut().and_then(|w| w.on_action.take()));
                if let Some(callback) = cb {
                    callback(action);
                    WINDOW.with(|slot| {
                        if let Some(window) = slot.borrow_mut().as_mut() {
                            if window.on_action.is_none() {
                                window.on_action = Some(callback);
                            }
                        }
                    });
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn toast_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    catch_unwind(AssertUnwindSafe(|| {
        handle_toast_wndproc(hwnd, msg, wparam, lparam)
    }))
    .unwrap_or_else(|_| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}

fn handle_toast_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER if wparam.0 == TIMER_TOAST_HIDE => {
            unsafe {
                let _ = KillTimer(hwnd, TIMER_TOAST_HIDE);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            TOAST.with(|slot| {
                let mut slot = slot.borrow_mut();
                if let Some(toast) = slot.as_mut() {
                    if toast.hwnd == hwnd {
                        paint_toast(toast);
                    }
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint(window: &mut CandidateWindow) {
    if let Some(factories) = ensure_factories() {
        if paint_d2d(window, &factories) {
            unsafe {
                let _ = ValidateRect(window.hwnd, None);
            }
            return;
        }
        // 渲染目标失效（如设备丢失）时丢弃以便下次重建，本次先用 GDI 兜底
        window.target = None;
    }
    paint_gdi(window);
}

fn ensure_hwnd_target(
    target_slot: &mut Option<ID2D1HwndRenderTarget>,
    d2d: &ID2D1Factory,
    hwnd: HWND,
    width: u32,
    height: u32,
    scale: f64,
) -> Option<ID2D1HwndRenderTarget> {
    unsafe {
        if target_slot.is_none() {
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES::default();
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width, height },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let rt = d2d.CreateHwndRenderTarget(&rt_props, &hwnd_props).ok()?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
            *target_slot = Some(rt);
        }
        let rt = target_slot.as_ref()?.clone();
        let size = rt.GetPixelSize();
        if (size.width != width || size.height != height)
            && rt.Resize(&D2D_SIZE_U { width, height }).is_err()
        {
            *target_slot = None;
            return None;
        }
        let dpi = (scale * 96.0) as f32;
        rt.SetDpi(dpi, dpi);
        Some(rt)
    }
}

fn make_text_format(
    dwrite: &IDWriteFactory,
    size_dip: f32,
    semibold: bool,
) -> Option<IDWriteTextFormat> {
    unsafe {
        let weight = if semibold {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let fmt = dwrite
            .CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_dip.max(8.0),
                w!("zh-CN"),
            )
            .ok()?;
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        Some(fmt)
    }
}

fn paint_d2d(window: &mut CandidateWindow, ctx: &D2dFactories) -> bool {
    unsafe {
        let mut rect = RECT::default();
        let _ = GetClientRect(window.hwnd, &mut rect);
        let pw = (rect.right - rect.left).max(1) as u32;
        let ph = (rect.bottom - rect.top).max(1) as u32;
        let Some(rt) = ensure_hwnd_target(
            &mut window.target,
            &ctx.d2d,
            window.hwnd,
            pw,
            ph,
            window.scale,
        ) else {
            return false;
        };
        let w_dip = pw as f32 / window.scale as f32;
        let h_dip = ph as f32 / window.scale as f32;
        let pal = Palette::for_theme(window.dark, window.pink);

        let main_dip = pt_to_dip(window.page.font_size) as f32;
        let label_dip = pt_to_dip(window.page.font_size * LABEL_SCALE) as f32;
        let Some(main_fmt) = make_text_format(&ctx.dwrite, main_dip, false) else {
            return false;
        };
        let Some(label_fmt) = make_text_format(&ctx.dwrite, label_dip, false) else {
            return false;
        };
        let Some(aux_fmt) = make_text_format(&ctx.dwrite, label_dip, false) else {
            return false;
        };
        if let Ok(ellipsis) = ctx.dwrite.CreateEllipsisTrimmingSign(&aux_fmt) {
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            let _ = aux_fmt.SetTrimming(&trimming, &ellipsis);
        }
        let Some(nav_fmt) = make_text_format(&ctx.dwrite, label_dip, true) else {
            return false;
        };
        let _ = nav_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);

        let Ok(brush_border) = rt.CreateSolidColorBrush(&d2d_color(pal.border, 1.0), None) else {
            return false;
        };
        let Ok(brush_text) = rt.CreateSolidColorBrush(&d2d_color(pal.text, 1.0), None) else {
            return false;
        };
        let Ok(brush_muted) = rt.CreateSolidColorBrush(&d2d_color(pal.muted, 1.0), None) else {
            return false;
        };
        let Ok(brush_accent) = rt.CreateSolidColorBrush(&d2d_color(pal.accent, 1.0), None) else {
            return false;
        };
        let Ok(brush_on_accent) = rt.CreateSolidColorBrush(&d2d_color(pal.on_accent, 1.0), None)
        else {
            return false;
        };
        let Ok(brush_on_accent_muted) =
            rt.CreateSolidColorBrush(&d2d_color(pal.on_accent_muted, 1.0), None)
        else {
            return false;
        };
        let Ok(brush_hover) = rt.CreateSolidColorBrush(&d2d_color(pal.hover, 1.0), None) else {
            return false;
        };

        rt.BeginDraw();
        rt.Clear(Some(&d2d_color(pal.bg, 1.0)));
        // 细边框（Win11 DWM 会沿窗口边缘做原生抗锯齿圆角裁切，Win10 则保持清爽方角细边）
        rt.DrawRectangle(
            &D2D_RECT_F {
                left: 0.5,
                top: 0.5,
                right: (w_dip - 0.5).max(0.5),
                bottom: (h_dip - 0.5).max(0.5),
            },
            &brush_border,
            1.0,
            None,
        );

        let line_h = window.layout.line_height as f32;
        let pill_h = line_h + (PILL_PAD_Y * 2.0) as f32;
        let pill_r = (RADIUS - 2.0).max(4.0) as f32;

        // 上方提示行
        if let Some(aux) = &window.page.aux_top {
            let aux_w = utf16(aux);
            rt.DrawText(
                &aux_w,
                &aux_fmt,
                &D2D_RECT_F {
                    left: PADDING_X as f32,
                    top: PADDING_Y as f32,
                    right: (w_dip - PADDING_X as f32).max(PADDING_X as f32),
                    bottom: PADDING_Y as f32 + line_h,
                },
                &brush_muted,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        // 候选条目
        for (index, text) in window.page.texts.iter().enumerate() {
            let (left, top) = window.layout.positions[index];
            let item_w = window.layout.widths[index] as f32;
            let pill_rect = D2D_RECT_F {
                left: (left - PILL_PAD_X) as f32,
                top: (top - PILL_PAD_Y) as f32,
                right: (left + item_w as f64 + PILL_PAD_X) as f32,
                bottom: (top - PILL_PAD_Y) as f32 + pill_h,
            };
            let selected = window.page.cursor == Some(index);
            let hovered = window.hovered == Some(Hit::Item(index));
            if selected {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: pill_rect,
                        radiusX: pill_r,
                        radiusY: pill_r,
                    },
                    &brush_accent,
                );
            } else if hovered {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: pill_rect,
                        radiusX: pill_r,
                        radiusY: pill_r,
                    },
                    &brush_hover,
                );
            }

            let text_brush = if selected {
                &brush_on_accent
            } else {
                &brush_text
            };
            let sub_brush = if selected {
                &brush_on_accent_muted
            } else {
                &brush_muted
            };

            let mut x = left as f32;
            let y_top = top as f32;
            let y_bot = y_top + line_h;

            if let Some(label) = label_for(&window.page, index) {
                let lw = dwrite_measure_with(&ctx.dwrite, &label_fmt, &label).0 as f32;
                let label_w = utf16(&label);
                rt.DrawText(
                    &label_w,
                    &label_fmt,
                    &D2D_RECT_F {
                        left: x,
                        top: y_top,
                        right: x + lw + 4.0,
                        bottom: y_bot,
                    },
                    sub_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
                x += lw + LABEL_GAP as f32;
            }

            let tw = dwrite_measure_with(&ctx.dwrite, &main_fmt, text).0 as f32;
            let text_w = utf16(text);
            rt.DrawText(
                &text_w,
                &main_fmt,
                &D2D_RECT_F {
                    left: x,
                    top: y_top,
                    right: x + tw + 6.0,
                    bottom: y_bot,
                },
                text_brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
            x += tw;

            if let Some(comment) = window.page.comments.get(index) {
                if !comment.is_empty() {
                    x += LABEL_GAP as f32;
                    let cw = dwrite_measure_with(&ctx.dwrite, &label_fmt, comment).0 as f32;
                    let comment_w = utf16(comment);
                    rt.DrawText(
                        &comment_w,
                        &label_fmt,
                        &D2D_RECT_F {
                            left: x,
                            top: y_top,
                            right: x + cw + 4.0,
                            bottom: y_bot,
                        },
                        sub_brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        // 翻页按钮（‹ / ›）
        for (hit, rect_opt, sym) in [
            (Hit::PrevPage, window.layout.prev_rect, "‹"),
            (Hit::NextPage, window.layout.next_rect, "›"),
        ] {
            if let Some((rx, ry, rw, rh)) = rect_opt {
                let r = D2D_RECT_F {
                    left: rx as f32,
                    top: ry as f32,
                    right: (rx + rw) as f32,
                    bottom: (ry + rh) as f32,
                };
                if window.hovered == Some(hit) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: r,
                            radiusX: 5.0,
                            radiusY: 5.0,
                        },
                        &brush_hover,
                    );
                }
                let sym_w = utf16(sym);
                rt.DrawText(
                    &sym_w,
                    &nav_fmt,
                    &r,
                    &brush_muted,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // 下方提示行
        if let Some(aux) = &window.page.aux_bottom {
            let aux_w = utf16(aux);
            let y_top = h_dip - window.layout.row_height as f32 + PADDING_Y as f32;
            rt.DrawText(
                &aux_w,
                &aux_fmt,
                &D2D_RECT_F {
                    left: PADDING_X as f32,
                    top: y_top,
                    right: (w_dip - PADDING_X as f32).max(PADDING_X as f32),
                    bottom: y_top + line_h,
                },
                &brush_muted,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        rt.EndDraw(None, None).is_ok()
    }
}

fn paint_toast(toast: &mut ModeToast) {
    if let Some(ctx) = ensure_factories() {
        unsafe {
            let mut rect = RECT::default();
            let _ = GetClientRect(toast.hwnd, &mut rect);
            let pw = (rect.right - rect.left).max(1) as u32;
            let ph = (rect.bottom - rect.top).max(1) as u32;
            if let Some(rt) =
                ensure_hwnd_target(&mut toast.target, &ctx.d2d, toast.hwnd, pw, ph, toast.scale)
            {
                let w_dip = pw as f32 / toast.scale as f32;
                let h_dip = ph as f32 / toast.scale as f32;
                let pal = Palette::for_theme(toast.dark, toast.pink);
                if let (Some(fmt), Ok(brush_text), Ok(brush_border)) = (
                    make_text_format(&ctx.dwrite, 16.0, true),
                    rt.CreateSolidColorBrush(&d2d_color(pal.on_accent, 1.0), None),
                    rt.CreateSolidColorBrush(&d2d_color(pal.accent, 1.0), None),
                ) {
                    let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    let text_w = utf16(&toast.label);
                    rt.BeginDraw();
                    rt.Clear(Some(&d2d_color(pal.accent, 1.0)));
                    rt.DrawRectangle(
                        &D2D_RECT_F {
                            left: 0.5,
                            top: 0.5,
                            right: (w_dip - 0.5).max(0.5),
                            bottom: (h_dip - 0.5).max(0.5),
                        },
                        &brush_border,
                        1.0,
                        None,
                    );
                    rt.DrawText(
                        &text_w,
                        &fmt,
                        &D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: w_dip,
                            bottom: h_dip,
                        },
                        &brush_text,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                    if rt.EndDraw(None, None).is_ok() {
                        let _ = ValidateRect(toast.hwnd, None);
                        return;
                    }
                    toast.target = None;
                }
            }
        }
    }
    // GDI 兜底
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(toast.hwnd, &mut ps);
        let mut rect = RECT::default();
        let _ = GetClientRect(toast.hwnd, &mut rect);
        let pal = Palette::for_theme(toast.dark, toast.pink);
        let bg = CreateSolidBrush(colorref(pal.accent));
        let _ = FillRect(hdc, &rect, bg);
        let _ = DeleteObject(HGDIOBJ(bg.0));
        let _ = SetBkMode(hdc, TRANSPARENT);
        let _ = SetTextColor(hdc, colorref(pal.on_accent));
        let font = font_for(16.0 * toast.scale, 600);
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let (tw, th) = measure_with(hdc, font, &toast.label);
        let x = ((rect.right - rect.left) as f64 - tw) / 2.0;
        let y = ((rect.bottom - rect.top) as f64 - th) / 2.0;
        let _ = TextOutW(
            hdc,
            x.round() as i32,
            y.round() as i32,
            &utf16(&toast.label),
        );
        let _ = SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(font.0));
        let _ = EndPaint(toast.hwnd, &ps);
    }
}

/// Direct2D 不可用时的 GDI 兜底绘制（已修复黑角、选中黑边、字体测量与深色主题）。
fn paint_gdi(window: &CandidateWindow) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(window.hwnd, &mut ps);
        let mut rect = RECT::default();
        let _ = GetClientRect(window.hwnd, &mut rect);
        let width = (rect.right - rect.left).max(1);
        let height = (rect.bottom - rect.top).max(1);
        let pal = Palette::for_theme(window.dark, window.pink);

        let mem = CreateCompatibleDC(hdc);
        let bitmap = CreateCompatibleBitmap(hdc, width, height);
        let old_bitmap = SelectObject(mem, HGDIOBJ(bitmap.0));
        SetBkMode(mem, TRANSPARENT);

        let bg_brush = CreateSolidBrush(colorref(pal.bg));
        let _ = FillRect(mem, &rect, bg_brush);
        let border_pen = CreatePen(PS_SOLID, 1, colorref(pal.border));
        let old_pen = SelectObject(mem, HGDIOBJ(border_pen.0));
        let old_brush = SelectObject(mem, HGDIOBJ(bg_brush.0));
        let _ = RoundRect(mem, 0, 0, width, height, 0, 0);
        let _ = SelectObject(mem, old_pen);
        let _ = SelectObject(mem, old_brush);
        let _ = DeleteObject(HGDIOBJ(bg_brush.0));
        let _ = DeleteObject(HGDIOBJ(border_pen.0));

        let scale = window.scale;
        let main_px = pt_to_dip(window.page.font_size) * scale;
        let label_px = pt_to_dip(window.page.font_size * LABEL_SCALE) * scale;
        let main_font = font_for(main_px, FW_NORMAL.0 as i32);
        let label_font = font_for(label_px, FW_NORMAL.0 as i32);
        let null_pen = GetStockObject(NULL_PEN);
        let _ = SetTextAlign(mem, TA_LEFT | TA_TOP);

        let line_h_px = window.layout.line_height * scale;
        let pill_h_px = (window.layout.line_height + PILL_PAD_Y * 2.0) * scale;
        let label_y_off = ((line_h_px - label_px) / 2.0).max(0.0);

        for (index, text) in window.page.texts.iter().enumerate() {
            let (left, top) = window.layout.positions[index];
            let left_px = left * scale;
            let top_px = top * scale;
            let item_w_px = window.layout.widths[index] * scale;
            let selected = window.page.cursor == Some(index);
            let hovered = window.hovered == Some(Hit::Item(index));
            if selected || hovered {
                let brush =
                    CreateSolidBrush(colorref(if selected { pal.accent } else { pal.hover }));
                let old_b = SelectObject(mem, HGDIOBJ(brush.0));
                let old_p = SelectObject(mem, null_pen);
                let r = ((RADIUS - 2.0).max(4.0) * scale) as i32;
                let _ = RoundRect(
                    mem,
                    ((left - PILL_PAD_X) * scale) as i32,
                    ((top - PILL_PAD_Y) * scale) as i32,
                    ((left + window.layout.widths[index] + PILL_PAD_X) * scale) as i32,
                    ((top - PILL_PAD_Y) * scale + pill_h_px) as i32,
                    r * 2,
                    r * 2,
                );
                let _ = SelectObject(mem, old_p);
                let _ = SelectObject(mem, old_b);
                let _ = DeleteObject(HGDIOBJ(brush.0));
            }
            let _ = item_w_px;

            let mut x = left_px;
            if let Some(label) = label_for(&window.page, index) {
                let _ = SetTextColor(
                    mem,
                    colorref(if selected {
                        pal.on_accent_muted
                    } else {
                        pal.muted
                    }),
                );
                let old = SelectObject(mem, HGDIOBJ(label_font.0));
                let _ = TextOutW(mem, x as i32, (top_px + label_y_off) as i32, &utf16(&label));
                let (w, _) = measure_current(mem, &label);
                let _ = SelectObject(mem, old);
                x += w + LABEL_GAP * scale;
            }
            let _ = SetTextColor(
                mem,
                colorref(if selected { pal.on_accent } else { pal.text }),
            );
            let old = SelectObject(mem, HGDIOBJ(main_font.0));
            let _ = TextOutW(mem, x as i32, top_px as i32, &utf16(text));
            let (w, _) = measure_current(mem, text);
            let _ = SelectObject(mem, old);
            x += w;
            if let Some(comment) = window.page.comments.get(index) {
                if !comment.is_empty() {
                    let _ = SetTextColor(
                        mem,
                        colorref(if selected {
                            pal.on_accent_muted
                        } else {
                            pal.muted
                        }),
                    );
                    let old = SelectObject(mem, HGDIOBJ(label_font.0));
                    let _ = TextOutW(
                        mem,
                        (x + LABEL_GAP * scale) as i32,
                        (top_px + label_y_off) as i32,
                        &utf16(comment),
                    );
                    let _ = SelectObject(mem, old);
                }
            }
        }

        if let Some(text) = &window.page.aux_top {
            let old = SelectObject(mem, HGDIOBJ(label_font.0));
            let _ = SetTextColor(mem, colorref(pal.muted));
            let _ = TextOutW(
                mem,
                (PADDING_X * scale) as i32,
                (PADDING_Y * scale + label_y_off) as i32,
                &utf16(text),
            );
            let _ = SelectObject(mem, old);
        }
        if let Some(text) = &window.page.aux_bottom {
            let old = SelectObject(mem, HGDIOBJ(label_font.0));
            let _ = SetTextColor(mem, colorref(pal.muted));
            let y = (height as f64) - window.layout.row_height * scale
                + PADDING_Y * scale
                + label_y_off;
            let _ = TextOutW(mem, (PADDING_X * scale) as i32, y as i32, &utf16(text));
            let _ = SelectObject(mem, old);
        }

        // GDI 回退同样绘制 ‹ / › 翻页按钮，与点击命中区对齐
        for (glyph, rect) in [
            ("‹", window.layout.prev_rect),
            ("›", window.layout.next_rect),
        ] {
            if let Some((rx, ry, rw, rh)) = rect {
                let old = SelectObject(mem, HGDIOBJ(label_font.0));
                let _ = SetTextColor(mem, colorref(pal.muted));
                let gx = (rx + rw * 0.3) * scale;
                let gy = (ry + rh * 0.15) * scale;
                let _ = TextOutW(mem, gx as i32, gy as i32, &utf16(glyph));
                let _ = SelectObject(mem, old);
            }
        }

        let _ = DeleteObject(HGDIOBJ(main_font.0));
        let _ = DeleteObject(HGDIOBJ(label_font.0));
        let _ = BitBlt(hdc, 0, 0, width, height, mem, 0, 0, SRCCOPY);
        let _ = SelectObject(mem, old_bitmap);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(mem);
        let _ = EndPaint(window.hwnd, &ps);
    }
}

struct DWriteMeasurer<'a> {
    dwrite: &'a IDWriteFactory,
    main_pt: f64,
    main_fmt: Option<IDWriteTextFormat>,
    label_fmt: Option<IDWriteTextFormat>,
}

impl<'a> DWriteMeasurer<'a> {
    fn new(dwrite: &'a IDWriteFactory, main_pt: f64) -> Self {
        let main_fmt = make_text_format(dwrite, pt_to_dip(main_pt) as f32, false);
        let label_fmt = make_text_format(dwrite, pt_to_dip(main_pt * LABEL_SCALE) as f32, false);
        Self {
            dwrite,
            main_pt,
            main_fmt,
            label_fmt,
        }
    }
}

impl TextMeasurer for DWriteMeasurer<'_> {
    fn measure(&self, text: &str, font_size: f64) -> (f64, f64) {
        if (font_size - self.main_pt).abs() < 0.01 {
            if let Some(fmt) = &self.main_fmt {
                return dwrite_measure_with(self.dwrite, fmt, text);
            }
        } else if (font_size - self.main_pt * LABEL_SCALE).abs() < 0.01 {
            if let Some(fmt) = &self.label_fmt {
                return dwrite_measure_with(self.dwrite, fmt, text);
            }
        }
        dwrite_measure(self.dwrite, text, font_size)
    }
}

fn dwrite_measure_with(dwrite: &IDWriteFactory, fmt: &IDWriteTextFormat, text: &str) -> (f64, f64) {
    let wide = utf16(text);
    unsafe {
        if let Ok(layout) = dwrite.CreateTextLayout(&wide, fmt, 4096.0, 256.0) {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                return (
                    metrics.widthIncludingTrailingWhitespace as f64,
                    metrics.height as f64,
                );
            }
        }
    }
    let size_dip = unsafe { fmt.GetFontSize() } as f64;
    (text.chars().count() as f64 * size_dip, size_dip * 1.3)
}

fn dwrite_measure(dwrite: &IDWriteFactory, text: &str, font_size_pt: f64) -> (f64, f64) {
    let size_dip = pt_to_dip(font_size_pt) as f32;
    let Some(fmt) = make_text_format(dwrite, size_dip, false) else {
        return (
            text.chars().count() as f64 * size_dip as f64,
            size_dip as f64 * 1.3,
        );
    };
    dwrite_measure_with(dwrite, &fmt, text)
}

struct GdiMeasurer {
    scale: f64,
}

impl TextMeasurer for GdiMeasurer {
    fn measure(&self, text: &str, font_size: f64) -> (f64, f64) {
        unsafe {
            let hdc = GetDC(None);
            if hdc.is_invalid() {
                let dip = pt_to_dip(font_size);
                return (text.chars().count() as f64 * dip, dip * 1.3);
            }
            let font = font_for(pt_to_dip(font_size) * self.scale, FW_NORMAL.0 as i32);
            let (width, height) = measure_with(hdc, font, text);
            let _ = DeleteObject(HGDIOBJ(font.0));
            let _ = ReleaseDC(None, hdc);
            (width / self.scale, height / self.scale)
        }
    }
}

fn measure_current(hdc: HDC, text: &str) -> (f64, f64) {
    unsafe {
        let mut size = windows::Win32::Foundation::SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, &utf16(text), &mut size);
        (size.cx as f64, size.cy as f64)
    }
}

fn measure_with(hdc: HDC, font: HFONT, text: &str) -> (f64, f64) {
    unsafe {
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let res = measure_current(hdc, text);
        let _ = SelectObject(hdc, old);
        res
    }
}

fn font_for(size_px: f64, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -(size_px.round() as i32).max(1),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            0,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            w!("Microsoft YaHei UI"),
        )
    }
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
