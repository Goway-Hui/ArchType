//! Windows 平台通用工具：诊断日志、剪贴板读写与敏感过滤、前景窗口标识及 `--mode` 跨进程消息。

use std::cell::Cell;
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::OnceLock;

use archtype_shell::window_mode::WindowFocus;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetForegroundWindow, GetWindowThreadProcessId, PostMessageW,
    RegisterWindowMessageW, HWND_MESSAGE,
};

/// `CF_UNICODETEXT` 标准剪贴板格式号。
const CF_UNICODETEXT: u32 = 13;

/// 日志文件最大体积（超出后截断重写，避免无限增长）。
const MAX_LOG_BYTES: u64 = 512 * 1024;

/// 写入 `%LOCALAPPDATA%\ArchType\archtype.log`（DLL 在 GUI 宿主里 `eprintln!` 不可见）。
pub(crate) fn log(msg: &str) {
    let dir = crate::paths::local_data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("archtype.log");
    let truncate = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES);
    let mut opts = OpenOptions::new();
    opts.create(true).write(true);
    if truncate {
        opts.truncate(true);
    } else {
        opts.append(true);
    }
    if let Ok(mut file) = opts.open(&path) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let pid = std::process::id();
        let _ = writeln!(file, "[{secs} pid={pid}] {msg}");
    }
}

/// 跨进程模式切换消息号（`archtype.exe --mode` → 前景窗口 TSF 线程消息窗口）。
pub fn mode_switch_message() -> u32 {
    static MSG: OnceLock<u32> = OnceLock::new();
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("ArchTypeModeSwitch")) })
}

pub const MODE_CODE_ZH: usize = 1;
pub const MODE_CODE_EN: usize = 2;
pub const MODE_CODE_TRANSLATE: usize = 3;
pub const MODE_CODE_TOGGLE: usize = 4;

/// 把 `--mode` 文本翻成消息 `WPARAM` 编码。
pub fn parse_mode_code(mode: &str) -> Option<usize> {
    match mode.trim() {
        "zh" => Some(MODE_CODE_ZH),
        "en" => Some(MODE_CODE_EN),
        "translate" => Some(MODE_CODE_TRANSLATE),
        "toggle" => Some(MODE_CODE_TOGGLE),
        _ => None,
    }
}

/// 向当前前景线程（若前景无 TSF 消息窗则向全部活跃的 `ArchTypeTSFMessages` 窗）投递模式切换消息。
pub fn post_mode_switch(mode_code: usize) -> bool {
    let msg = mode_switch_message();
    if msg == 0 {
        return false;
    }
    unsafe {
        let fg = GetForegroundWindow();
        let fg_tid = if !fg.is_invalid() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let mut all = Vec::new();
        let mut target = None;
        let mut cur = HWND::default();
        loop {
            let Ok(next) =
                FindWindowExW(HWND_MESSAGE, cur, w!("ArchTypeTSFMessages"), PCWSTR::null())
            else {
                break;
            };
            if next.is_invalid() {
                break;
            }
            let tid = GetWindowThreadProcessId(next, None);
            if fg_tid != 0 && tid == fg_tid {
                target = Some(next);
            }
            all.push(next);
            cur = next;
        }
        if let Some(hwnd) = target {
            return PostMessageW(hwnd, msg, WPARAM(mode_code), LPARAM(0)).is_ok();
        }
        let mut sent = false;
        for hwnd in all {
            if PostMessageW(hwnd, msg, WPARAM(mode_code), LPARAM(0)).is_ok() {
                sent = true;
            }
        }
        sent
    }
}

/// 当前前景窗口标识（`WindowMode` 用：同窗口内切输入框不变，换窗口/换应用则变化）。
pub(crate) fn foreground_window_key() -> Option<String> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        Some(WindowFocus::key(
            &format!("pid:{pid}"),
            Some(hwnd.0 as isize),
        ))
    }
}

/// 把文字写入系统剪贴板（UTF-16 `CF_UNICODETEXT`，`VoiceCopy` 语音自动复制用）。
pub(crate) fn copy_text_to_clipboard(owner: HWND, text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();
    unsafe {
        if OpenClipboard(owner).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) else {
            let _ = CloseClipboard();
            return false;
        };
        let dst = GlobalLock(hmem);
        if dst.is_null() {
            let _ = GlobalFree(hmem);
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, dst as *mut u8, bytes);
        let _ = GlobalUnlock(hmem);
        let ok = SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_ok();
        if !ok {
            let _ = GlobalFree(hmem);
        }
        let _ = CloseClipboard();
        ok
    }
}

/// 剪贴板序号变化时采样一次纯文本进 `archtype_core::clipboard`（自动跳过密码管理器敏感标记）。
pub(crate) fn sample_clipboard_if_changed(last_seq: &Cell<u32>) {
    let seq = unsafe { GetClipboardSequenceNumber() };
    if seq == 0 || seq == last_seq.get() {
        return;
    }

    // 密码管理器（KeePass / 1Password / Bitwarden / Windows 剪贴板保护）设置的敏感格式：
    // - ExcludeClipboardContentFromMonitorProcessing / Clipboard Viewer Ignore：存在即跳过
    // - CanIncludeInClipboardHistory：按微软规范携带 DWORD(0=禁止，1=允许)，仅在值为 0 时跳过
    //   （Edge / Chrome / Windows Terminal / WinUI 普通复制常附带 DWORD(1)，不能只看格式是否存在）
    static EXCLUDE_PRESENCE: OnceLock<[u32; 2]> = OnceLock::new();
    static CAN_INCLUDE_FMT: OnceLock<u32> = OnceLock::new();
    let exclude = EXCLUDE_PRESENCE.get_or_init(|| unsafe {
        [
            RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
            RegisterClipboardFormatW(w!("Clipboard Viewer Ignore")),
        ]
    });
    let can_include_fmt = *CAN_INCLUDE_FMT
        .get_or_init(|| unsafe { RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")) });
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
            last_seq.set(seq);
            return;
        }
        for &fmt in exclude {
            if fmt != 0 && IsClipboardFormatAvailable(fmt).is_ok() {
                last_seq.set(seq);
                return;
            }
        }
        if OpenClipboard(HWND::default()).is_err() {
            return;
        }
        // OpenClipboard 成功后才记录序号，避免被其他进程短暂占锁时永久漏采这一次复制。
        last_seq.set(seq);
        if can_include_fmt != 0 && IsClipboardFormatAvailable(can_include_fmt).is_ok() {
            let disallowed = GetClipboardData(can_include_fmt)
                .ok()
                .is_some_and(|handle| {
                    let hmem = HGLOBAL(handle.0);
                    let ptr = GlobalLock(hmem) as *const u32;
                    if ptr.is_null() {
                        false
                    } else {
                        let allowed = *ptr != 0;
                        let _ = GlobalUnlock(hmem);
                        !allowed
                    }
                });
            if disallowed {
                let _ = CloseClipboard();
                return;
            }
        }
        let text = GetClipboardData(CF_UNICODETEXT).ok().and_then(|handle| {
            let hmem = HGLOBAL(handle.0);
            let ptr = GlobalLock(hmem) as *const u16;
            if ptr.is_null() {
                return None;
            }
            // 安全上限：最多扫 8192 个 UTF-16 单元，避免超大剪贴板卡顿
            let mut len = 0usize;
            while len < 8192 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hmem);
            Some(text)
        });
        let _ = CloseClipboard();
        if let Some(text) = text {
            if !text.trim().is_empty() {
                archtype_core::clipboard::remember(&text);
            }
        }
    }
}
