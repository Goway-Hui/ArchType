//! 最小的下载与校验工具（curl + SHA256SUMS）及共享 INI 读写：命令行、外壳和设置界面共用。

pub mod ini;

use sha2::{Digest, Sha256};
use std::io::Read;
use std::process::Command;

/// 隐藏 Windows 控制台黑框（`CREATE_NO_WINDOW`）。
pub fn hide_console(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// 下载到 path（先写 .part）。失败返回原因。
pub fn download(url: &str, path: &str) -> Result<(), String> {
    let part = format!("{path}.part");
    if let Some(parent) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut cmd = Command::new("curl");
    hide_console(&mut cmd);
    let status = cmd
        .args([
            "-sSL",
            "--fail",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "1800",
            "-A",
            &format!("ArchType/{}", env!("CARGO_PKG_VERSION")),
            "-o",
            &part,
            "--",
            url,
        ])
        .status()
        .map_err(|error| format!("跑不了 curl：{error}"))?;
    if !status.success() {
        let _ = std::fs::remove_file(&part);
        return Err("下载失败".to_string());
    }
    std::fs::rename(&part, path).map_err(|error| format!("换不到位置：{error}"))
}

/// 取 URL 的文本内容。
pub fn fetch(url: &str) -> Result<String, String> {
    let mut cmd = Command::new("curl");
    hide_console(&mut cmd);
    let output = cmd
        .args([
            "-sSL",
            "--fail",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "20",
            "-A",
            &format!("ArchType/{}", env!("CARGO_PKG_VERSION")),
            "--",
            url,
        ])
        .output()
        .map_err(|error| format!("跑不了 curl：{error}"))?;
    if !output.status.success() {
        return Err("联网失败".to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

const NULL_DEVICE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// 最新发布版的版本号（不带 v）；`include_beta` 为 true 时也看预发布版本（经 releases.atom，不走 API 限流）。
pub fn latest_release_tag_with_beta(include_beta: bool) -> Option<String> {
    if include_beta {
        if let Ok(atom) = fetch("https://github.com/Goway-Hui/ArchType/releases.atom") {
            if let Some(tag) = parse_latest_atom_tag(&atom) {
                return Some(tag);
            }
        }
    }
    latest_release_tag()
}

/// 从 GitHub `releases.atom` 里挑版本号最大的应用发布标签（仅认 `v<数字>` 开头，
/// 跳过 `nnlm-*`、`lm-*` 等数据资产发布标签）。
fn parse_latest_atom_tag(atom: &str) -> Option<String> {
    let marker = "/releases/tag/";
    let mut rest = atom;
    let mut best: Option<String> = None;
    while let Some(idx) = rest.find(marker) {
        let after = &rest[idx + marker.len()..];
        let Some(end) = after.find(['"', '\'', '<', ' ', '\n', '\r']) else {
            break;
        };
        let raw = after[..end].trim();
        if let Some(stripped) = raw.strip_prefix('v') {
            if stripped.starts_with(|c: char| c.is_ascii_digit())
                && parse_semver(stripped).is_some()
                && best
                    .as_deref()
                    .is_none_or(|cur| is_newer_version(stripped, cur))
            {
                best = Some(stripped.to_string());
            }
        }
        rest = &after[end..];
    }
    best
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PrePart {
    Num(u64),
    Text(String),
}

impl Ord for PrePart {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (PrePart::Num(a), PrePart::Num(b)) => a.cmp(b),
            (PrePart::Text(a), PrePart::Text(b)) => a.cmp(b),
            // SemVer：数字标识排在字母标识前面（如 beta.1 < beta.rc）
            (PrePart::Num(_), PrePart::Text(_)) => std::cmp::Ordering::Less,
            (PrePart::Text(_), PrePart::Num(_)) => std::cmp::Ordering::Greater,
        }
    }
}

impl PartialOrd for PrePart {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedVersion {
    nums: Vec<u64>,
    /// `None` 表示正式版（高于同主版本号的任何预发布 / `~git` 快照版）。
    prerelease: Option<Vec<PrePart>>,
}

impl Ord for ParsedVersion {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let max_len = self.nums.len().max(other.nums.len());
        for i in 0..max_len {
            let a = self.nums.get(i).copied().unwrap_or(0);
            let b = other.nums.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                std::cmp::Ordering::Equal => continue,
                ord => return ord,
            }
        }
        match (&self.prerelease, &other.prerelease) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(_), None) => std::cmp::Ordering::Less,
            (Some(a), Some(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for ParsedVersion {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn tokenize_prerelease(pre: &str) -> Vec<PrePart> {
    let mut parts = Vec::new();
    let bytes = pre.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if let Ok(n) = pre[start..i].parse::<u64>() {
                parts.push(PrePart::Num(n));
            }
        } else if bytes[i].is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            parts.push(PrePart::Text(pre[start..i].to_ascii_lowercase()));
        } else {
            i += 1;
        }
    }
    parts
}

fn parse_semver(text: &str) -> Option<ParsedVersion> {
    let s = text.trim().trim_start_matches(['v', 'V']);
    if s.is_empty() || s.eq_ignore_ascii_case("dev") {
        return None;
    }
    // 去掉 build metadata (+...)
    let s = s.split('+').next().unwrap_or(s);
    let split_at = s.find(['-', '~']);
    let (core, pre) = match split_at {
        Some(idx) => (&s[..idx], Some(&s[idx + 1..])),
        None => (s, None),
    };
    if core.is_empty() {
        return None;
    }
    let mut nums = Vec::new();
    for seg in core.split('.') {
        if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        nums.push(seg.parse::<u64>().ok()?);
    }
    if nums.is_empty() {
        return None;
    }
    let prerelease = pre.map(tokenize_prerelease);
    Some(ParsedVersion { nums, prerelease })
}

/// 统一的版本号比较：`latest` 是否严格新于 `current`。
///
/// - 两边均可带 `v` 前缀；
/// - 正式版高于同主版本号的预发布版（`0.9.7 > 0.9.7-beta.1`）；
/// - 预发布版按段比较数字（`0.9.7-beta.10 > 0.9.7-beta.2`、`0.9.7-rc.1 > 0.9.7-beta.9`）；
/// - 任一侧为 `dev`、空串或非版本号（如 `nnlm-2026.12.01`）时返回 `false`。
pub fn is_newer_version(latest: &str, current: &str) -> bool {
    let (Some(latest), Some(current)) = (parse_semver(latest), parse_semver(current)) else {
        return false;
    };
    latest > current
}

/// 最新发布版的版本号（不带 v），只用网页：`releases/latest` 会跳到 `/releases/tag/vX.Y.Z`。
/// 不查 GitHub 接口，接口限流（403/429）也不影响检查更新。
pub fn latest_release_tag() -> Option<String> {
    let mut cmd = Command::new("curl");
    hide_console(&mut cmd);
    let output = cmd
        .args([
            "-sS",
            "-L",
            "--max-time",
            "20",
            "-A",
            &format!("ArchType/{}", env!("CARGO_PKG_VERSION")),
            "-o",
            NULL_DEVICE,
            "-w",
            "%{url_effective}",
            "https://github.com/Goway-Hui/ArchType/releases/latest",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let effective = String::from_utf8_lossy(&output.stdout);
    let (_, tail) = effective.rsplit_once("/tag/")?;
    let tag = tail.trim().trim_start_matches('v');
    if tag.is_empty() || !tag.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(tag.to_string())
}

/// 文件里某一行的 SHA256（`<摘要>  <文件名>`）。
pub fn expected_digest(sums: &str, name: &str) -> Option<String> {
    for line in sums.lines() {
        let mut fields = line.split_whitespace();
        // 空行、注释行、字段不全的行直接跳过；以前用 `?` 会让整个查找提前返回 None
        let (Some(digest), Some(file)) = (fields.next(), fields.next()) else {
            continue;
        };
        let file = file.trim_start_matches('*');
        if file == name && digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(digest.to_lowercase());
        }
    }
    None
}

/// 流式计算文件 SHA256（大文件不占整块内存）。
pub fn sha256(path: &str) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// 像 `12.3 MB`。
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_skips_blank_and_malformed_lines() {
        let sums = "\n# comment\nabc\n0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  pkg.deb\n";
        assert_eq!(
            expected_digest(sums, "pkg.deb"),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string())
        );
        assert_eq!(expected_digest("", "pkg.deb"), None);
    }

    #[test]
    fn digest_accepts_binary_marker() {
        let sums = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef *pkg.deb\n";
        assert!(expected_digest(sums, "pkg.deb").is_some());
    }

    #[test]
    fn semver_and_prerelease_comparison() {
        assert!(is_newer_version("0.9.7", "0.9.6"));
        assert!(is_newer_version("0.9.7-beta.1", "0.9.6"));
        assert!(is_newer_version("0.9.7-beta.2", "0.9.7-beta.1"));
        assert!(is_newer_version("0.9.7-beta.10", "0.9.7-beta.2"));
        assert!(is_newer_version("0.9.7-rc.1", "0.9.7-beta.9"));
        assert!(is_newer_version("0.9.7", "0.9.7-beta.1"));
        assert!(is_newer_version("0.9.7", "0.9.7-beta1"));
        assert!(is_newer_version("0.9.7", "0.9.7~git20261205.abcdef0"));
        assert!(!is_newer_version("0.9.7-beta.1", "0.9.7"));
        assert!(!is_newer_version("0.9.7", "0.9.7"));
        assert!(!is_newer_version("0.9.7", "dev"));
        assert!(!is_newer_version("nnlm-2026.12.01", "0.9.6"));
    }

    #[test]
    fn atom_skips_data_tags_and_picks_highest_app_tag() {
        let atom = r#"
            <entry><link href="https://github.com/Goway-Hui/ArchType/releases/tag/nnlm-2026.12.05"/></entry>
            <entry><link href="https://github.com/Goway-Hui/ArchType/releases/tag/lm-2026.12.04"/></entry>
            <entry><link href="https://github.com/Goway-Hui/ArchType/releases/tag/v0.9.6"/></entry>
            <entry><link href="https://github.com/Goway-Hui/ArchType/releases/tag/v0.9.7-beta.1"/></entry>
        "#;
        assert_eq!(parse_latest_atom_tag(atom).as_deref(), Some("0.9.7-beta.1"));
    }
}
