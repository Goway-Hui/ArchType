//! Windows 的键表：虚拟键码（VK）+ `ToUnicodeEx` 的字符 → core 的键码。
//!
//! `modifiers` 由平台层从 `GetKeyState(VK_SHIFT / VK_CONTROL / VK_MENU / VK_CAPITAL)` 组合；
//! 这个模块是纯数据，Linux 上也能编、能测。

use super::{keysym, KeyInput, Modifiers};

/// Win32 的虚拟键码（`winuser.h` 的 `VK_*`），只列用到的。
pub mod virtual_key {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0d;
    pub const ESCAPE: u16 = 0x1b;
    pub const SPACE: u16 = 0x20;
    pub const PRIOR: u16 = 0x21;
    pub const NEXT: u16 = 0x22;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const DELETE: u16 = 0x2e;
    pub const LSHIFT: u16 = 0xa0;
    pub const RSHIFT: u16 = 0xa1;
    pub const LWIN: u16 = 0x5b;
    pub const RWIN: u16 = 0x5c;
    pub const APPS: u16 = 0x5d;
    pub const NUMPAD0: u16 = 0x60;
    pub const NUMPAD9: u16 = 0x69;
    pub const MULTIPLY: u16 = 0x6a;
    pub const ADD: u16 = 0x6b;
    pub const SUBTRACT: u16 = 0x6d;
    pub const DECIMAL: u16 = 0x6e;
    pub const DIVIDE: u16 = 0x6f;
    pub const LCONTROL: u16 = 0xa2;
    pub const RCONTROL: u16 = 0xa3;
    pub const LMENU: u16 = 0xa4;
    pub const RMENU: u16 = 0xa5;
    pub const F1: u16 = 0x70;
    pub const F12: u16 = 0x7b;
    pub const OEM_1: u16 = 0xba; // ;:
    pub const OEM_PLUS: u16 = 0xbb; // =+
    pub const OEM_COMMA: u16 = 0xbc; // ,<
    pub const OEM_MINUS: u16 = 0xbd; // -_
    pub const OEM_PERIOD: u16 = 0xbe; // .>
    pub const OEM_2: u16 = 0xbf; // /?
    pub const OEM_3: u16 = 0xc0; // `~
    pub const OEM_4: u16 = 0xdb; // [{
    pub const OEM_5: u16 = 0xdc; // \|
    pub const OEM_6: u16 = 0xdd; // ]}
    pub const OEM_7: u16 = 0xde; // '"
}

/// 一次 keyDown → `KeyInput`。`characters` 是 `ToUnicodeEx` 的结果（考虑 Shift 和布局）；
/// 功能键、小键盘与修饰键走特殊键表，Ctrl/Alt 组合回退按 VK 映射 ASCII（`ToUnicodeEx`
/// 在按 Ctrl 时常返回控制字符或空）。拿不到可见 ASCII 时返回 None（交给应用）。
pub fn translate_key_down(
    vk: u16,
    characters: Option<&str>,
    modifiers: Modifiers,
) -> Option<KeyInput> {
    translate_key_down_ex(vk, false, characters, modifiers)
}

/// 带扩展键标志（`lparam` bit 24）的 Windows 键翻译：可区分小键盘回车（`KP_ENTER`）。
pub fn translate_key_down_ex(
    vk: u16,
    extended: bool,
    characters: Option<&str>,
    modifiers: Modifiers,
) -> Option<KeyInput> {
    let special: Option<u32> = match vk {
        virtual_key::BACK => Some(keysym::BACKSPACE),
        virtual_key::TAB => Some(keysym::TAB),
        virtual_key::RETURN => Some(if extended {
            keysym::KP_ENTER
        } else {
            keysym::RETURN
        }),
        virtual_key::ESCAPE => Some(keysym::ESCAPE),
        virtual_key::SPACE => Some(0x20),
        virtual_key::PRIOR => Some(keysym::PAGE_UP),
        virtual_key::NEXT => Some(keysym::PAGE_DOWN),
        virtual_key::END => Some(keysym::END),
        virtual_key::HOME => Some(keysym::HOME),
        virtual_key::LEFT => Some(keysym::LEFT),
        virtual_key::UP => Some(keysym::UP),
        virtual_key::RIGHT => Some(keysym::RIGHT),
        virtual_key::DOWN => Some(keysym::DOWN),
        virtual_key::DELETE => Some(keysym::DELETE),
        virtual_key::NUMPAD0..=virtual_key::NUMPAD9 => {
            Some(u32::from(b'0') + u32::from(vk - virtual_key::NUMPAD0))
        }
        virtual_key::MULTIPLY => Some(u32::from(b'*')),
        virtual_key::ADD => Some(u32::from(b'+')),
        virtual_key::SUBTRACT => Some(u32::from(b'-')),
        virtual_key::DECIMAL => Some(u32::from(b'.')),
        virtual_key::DIVIDE => Some(u32::from(b'/')),
        _ => None,
    };
    if let Some(symbol) = special {
        return Some(KeyInput::new(symbol, modifiers, false));
    }

    if let Some(text) = characters {
        let mut chars = text.chars();
        if let Some(first) = chars.next() {
            if chars.next().is_none() {
                let value = first as u32;
                if (0x20..=0x7e).contains(&value) {
                    return Some(KeyInput::new(value, modifiers, false));
                }
            }
        }
    }

    // 按住 Ctrl / Alt 时 ToUnicodeEx 常返回控制字符（如 \x03）或空串，按标准美式 VK 回退，
    // 让 Ctrl+. / Ctrl+Shift+Y / Ctrl+Shift+Space 等快捷键稳定命中。
    if modifiers.contains(Modifiers::CTRL) || modifiers.contains(Modifiers::ALT) {
        if let Some(ascii) = vk_fallback_ascii(vk, modifiers.contains(Modifiers::SHIFT)) {
            return Some(KeyInput::new(u32::from(ascii), modifiers, false));
        }
    }
    None
}

fn vk_fallback_ascii(vk: u16, shift: bool) -> Option<u8> {
    match vk {
        0x30..=0x39 => Some(vk as u8),
        0x41..=0x5a => Some(if shift { vk as u8 } else { (vk + 32) as u8 }),
        virtual_key::OEM_1 => Some(if shift { b':' } else { b';' }),
        virtual_key::OEM_PLUS => Some(if shift { b'+' } else { b'=' }),
        virtual_key::OEM_COMMA => Some(if shift { b'<' } else { b',' }),
        virtual_key::OEM_MINUS => Some(if shift { b'_' } else { b'-' }),
        virtual_key::OEM_PERIOD => Some(if shift { b'>' } else { b'.' }),
        virtual_key::OEM_2 => Some(if shift { b'?' } else { b'/' }),
        virtual_key::OEM_3 => Some(if shift { b'~' } else { b'`' }),
        virtual_key::OEM_4 => Some(if shift { b'{' } else { b'[' }),
        virtual_key::OEM_5 => Some(if shift { b'|' } else { b'\\' }),
        virtual_key::OEM_6 => Some(if shift { b'}' } else { b']' }),
        virtual_key::OEM_7 => Some(if shift { b'"' } else { b'\'' }),
        _ => None,
    }
}

/// 语音键：设置里的 VoiceKey 用 fcitx5 的键名，这里翻成 Windows 的 VK。
/// 修饰键（右 Option 对应的 Alt_R、右 Control）由平台看 `GetKeyState` 的左右键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceKey {
    /// Win32 虚拟键码
    pub vk: u16,
    /// 设置里写的键名
    pub name: &'static str,
}

impl VoiceKey {
    /// 留空、none、Windows 上没有的键（Menu）返回 None，语音输入就不用热键。
    pub fn parse(name: &str) -> Option<Self> {
        let (vk, name) = match name {
            "Alt_R" => (virtual_key::RMENU, "Alt_R"),
            "Alt_L" => (virtual_key::LMENU, "Alt_L"),
            "Control_R" => (virtual_key::RCONTROL, "Control_R"),
            "Control_L" => (virtual_key::LCONTROL, "Control_L"),
            "Super_R" => (virtual_key::RWIN, "Super_R"),
            "Super_L" => (virtual_key::LWIN, "Super_L"),
            "Menu" => (virtual_key::APPS, "Menu"),
            "F1" => (0x70, "F1"),
            "F2" => (0x71, "F2"),
            "F3" => (0x72, "F3"),
            "F4" => (0x73, "F4"),
            "F5" => (0x74, "F5"),
            "F6" => (0x75, "F6"),
            "F7" => (0x76, "F7"),
            "F8" => (0x77, "F8"),
            "F9" => (0x78, "F9"),
            "F10" => (0x79, "F10"),
            "F11" => (0x7a, "F11"),
            "F12" => (0x7b, "F12"),
            _ => return None,
        };
        Some(Self { vk, name })
    }

    pub fn is_modifier(&self) -> bool {
        matches!(
            self.vk,
            virtual_key::LMENU
                | virtual_key::RMENU
                | virtual_key::LCONTROL
                | virtual_key::RCONTROL
                | virtual_key::LWIN
                | virtual_key::RWIN
        )
    }

    /// 设置窗口里能选的（和 spec/config.json 里 VoiceKey 的 presets 一样）。
    pub const PRESETS: [(&'static str, &'static str); 5] = [
        ("右 Alt", "Alt_R"),
        ("右 Control", "Control_R"),
        ("F8", "F8"),
        ("F9", "F9"),
        ("F10", "F10"),
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_keys_map_to_core_keysyms() {
        let key = translate_key_down(virtual_key::LEFT, None, Modifiers::NONE).unwrap();
        assert_eq!(key.keysym, keysym::LEFT);
        let key = translate_key_down(virtual_key::RETURN, None, Modifiers::NONE).unwrap();
        assert_eq!(key.keysym, keysym::RETURN);
        let key = translate_key_down(virtual_key::DELETE, None, Modifiers::NONE).unwrap();
        assert_eq!(key.keysym, keysym::DELETE);
    }

    #[test]
    fn characters_keep_modifiers() {
        let key = translate_key_down(0x41, Some("A"), Modifiers::SHIFT).unwrap();
        assert_eq!(key.keysym, 'A' as u32);
        assert_eq!(key.modifiers, Modifiers::SHIFT);
        // 中文、非 ASCII：不处理，交给应用
        assert!(translate_key_down(0x41, Some("中"), Modifiers::NONE).is_none());
        assert!(translate_key_down(0x41, None, Modifiers::NONE).is_none());
    }

    #[test]
    fn voice_key_names() {
        let key = VoiceKey::parse("Alt_R").unwrap();
        assert_eq!(key.vk, virtual_key::RMENU);
        assert!(key.is_modifier());
        let key = VoiceKey::parse("F8").unwrap();
        assert!(!key.is_modifier());
        let key = VoiceKey::parse("Menu").unwrap();
        assert_eq!(key.vk, virtual_key::APPS);
        assert!(!key.is_modifier());
        assert!(VoiceKey::parse("UnknownKey").is_none());
        for (_, name) in VoiceKey::PRESETS {
            assert!(VoiceKey::parse(name).is_some(), "{name} 解析不了");
        }
    }

    #[test]
    fn ctrl_shortcuts_and_numpad_map_without_unicode() {
        // Ctrl+.（EmojiKey 默认）ToUnicodeEx 在 Windows 下常返回 None
        let dot = translate_key_down(virtual_key::OEM_PERIOD, None, Modifiers::CTRL).unwrap();
        assert_eq!(dot.keysym, b'.' as u32);
        assert_eq!(dot.modifiers, Modifiers::CTRL);
        // Ctrl+Shift+Y（TranslateModeKey）
        let y = translate_key_down(0x59, Some("\x19"), Modifiers::CTRL.union(Modifiers::SHIFT))
            .unwrap();
        assert_eq!(y.keysym, b'Y' as u32);
        // 小键盘数字与小键盘回车
        assert_eq!(
            translate_key_down(virtual_key::NUMPAD0 + 5, None, Modifiers::NONE)
                .unwrap()
                .keysym,
            b'5' as u32
        );
        assert_eq!(
            translate_key_down_ex(virtual_key::RETURN, true, None, Modifiers::NONE)
                .unwrap()
                .keysym,
            keysym::KP_ENTER
        );
    }

    #[test]
    fn editing_and_navigation_keys_keep_their_core_meanings() {
        for (vk, expected) in [
            (virtual_key::BACK, keysym::BACKSPACE),
            (virtual_key::DELETE, keysym::DELETE),
            (virtual_key::LEFT, keysym::LEFT),
            (virtual_key::RIGHT, keysym::RIGHT),
            (virtual_key::UP, keysym::UP),
            (virtual_key::DOWN, keysym::DOWN),
            (virtual_key::HOME, keysym::HOME),
            (virtual_key::END, keysym::END),
            (virtual_key::PRIOR, keysym::PAGE_UP),
            (virtual_key::NEXT, keysym::PAGE_DOWN),
        ] {
            assert_eq!(
                translate_key_down(vk, None, Modifiers::NONE)
                    .unwrap()
                    .keysym,
                expected,
                "VK {vk:#04x}"
            );
        }
    }

    #[test]
    fn return_key_still_maps_when_unicode_reports_carriage_return() {
        assert_eq!(virtual_key::RETURN, 0x0d);
        assert_eq!(
            translate_key_down(virtual_key::RETURN, Some("\r"), Modifiers::NONE)
                .unwrap()
                .keysym,
            keysym::RETURN
        );
    }
}
