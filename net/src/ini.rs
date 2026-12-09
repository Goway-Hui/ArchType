//! fcitx5 风格的顶层 INI 配置读写（`Key=Value`）。
//!
//! 命令行（`cli`）、外壳（`shell`）和设置界面（`settings-nsh`）共用这一份，
//! 遵循 `spec/config.json` 的 `readRules`：
//! - 忽略空行与 `#` / `;` 注释；
//! - 只读写顶层键，碰到 `[分组]` 停止，分组内同名键不触碰；
//! - 同一顶层键出现多次时以最后一次为准；
//! - 带引号的值按 `\"` / `\\` / `\n` 反转义，写回时按需加引号并原子替换。

use std::path::Path;

/// 去掉 INI 值的外层双引号并还原 `\"` / `\\` / `\n`。
pub fn unquote(value: &str) -> String {
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        let inner = &value[1..value.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        out
    } else {
        value.to_string()
    }
}

/// 必要时给 INI 值加双引号并转义 `\` / `"` / `\n`。
pub fn quote(value: &str) -> String {
    let needs_quote = value.starts_with(|c: char| c.is_whitespace())
        || value.ends_with(|c: char| c.is_whitespace())
        || value.contains(['"', '\\', '\n']);
    if !needs_quote {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// 读取顶层 `key` 的值（同键多次出现取最后一次，遇到 `[分组]` 停止）。
pub fn get_key_in_str(text: &str, key: &str) -> Option<String> {
    let mut found = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') {
            break;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == key {
                found = Some(unquote(v.trim()));
            }
        }
    }
    found
}

/// 更新顶层 `key=value`，保留注释、未知键和 `[分组]` 区块；
/// 分组内同名键不触碰，新增键插在首个分组前；若顶层有重复同名键则折叠为单行。
pub fn set_key_in_str(text: &str, key: &str, value: &str) -> String {
    let encoded = quote(value);
    let mut out: Vec<String> = Vec::new();
    let mut found = false;
    let mut in_section = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !in_section && trimmed.starts_with('[') {
            if !found {
                out.push(format!("{key}={encoded}"));
                found = true;
            }
            in_section = true;
            out.push(line.to_string());
            continue;
        }
        if !in_section
            && !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && !trimmed.starts_with(';')
        {
            if let Some((k, _)) = trimmed.split_once('=') {
                if k.trim() == key {
                    if !found {
                        out.push(format!("{key}={encoded}"));
                        found = true;
                    }
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }
    if !found {
        out.push(format!("{key}={encoded}"));
    }
    let mut result = out.join("\n");
    result.push('\n');
    result
}

/// 原子写文件（自动建父目录，先写带 PID 与序号的 `.tmp` 再改名，避免同进程多线程撞名）。
pub fn atomic_write(path: &Path, text: &str) -> bool {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(format!(".{}.{seq}.tmp", std::process::id()));
    let tmp_path = Path::new(&tmp);
    if std::fs::write(tmp_path, text).is_err() {
        return false;
    }
    if std::fs::rename(tmp_path, path).is_err() {
        let _ = std::fs::remove_file(tmp_path);
        return false;
    }
    true
}

/// 读取配置文件中的顶层 `key`，不存在或读不到返回空串。
pub fn get_key_in_file(path: &Path, key: &str) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    get_key_in_str(&text, key).unwrap_or_default()
}

/// 原子更新配置文件中的顶层 `key=value`。
pub fn set_key_in_file(path: &Path, key: &str, value: &str) -> bool {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let updated = set_key_in_str(&text, key, value);
    atomic_write(path, &updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_and_unquote_round_trip() {
        for raw in [
            "simple",
            "/tmp/a \"b\"\\c.tsv",
            " leading",
            "trailing ",
            "line1\nline2",
        ] {
            assert_eq!(unquote(&quote(raw)), raw);
        }
    }

    #[test]
    fn top_level_ignores_sections_and_uses_last_duplicate() {
        let text = "# comment\nPageSize=5\nPageSize=7\n[Other]\nPageSize=3\nTraditional=True\n";
        assert_eq!(get_key_in_str(text, "PageSize").as_deref(), Some("7"));
        assert_eq!(get_key_in_str(text, "Traditional"), None);

        let updated = set_key_in_str(text, "PageSize", "9");
        assert_eq!(get_key_in_str(&updated, "PageSize").as_deref(), Some("9"));
        assert!(updated.contains("[Other]\nPageSize=3\n"));
        assert_eq!(updated.matches("PageSize=9").count(), 1);

        let inserted = set_key_in_str(&updated, "Traditional", "False");
        assert_eq!(
            get_key_in_str(&inserted, "Traditional").as_deref(),
            Some("False")
        );
        let trad_pos = inserted.find("Traditional=False").unwrap();
        let sec_pos = inserted.find("[Other]").unwrap();
        assert!(trad_pos < sec_pos);
        assert!(inserted.contains("[Other]\nPageSize=3\nTraditional=True\n"));
    }
}
