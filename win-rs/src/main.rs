//! `archtype.exe`：注册/卸载、自检、版本（和 macOS 的 `ArchType --selftest` 一个意思）。

#![cfg(windows)]

use archtype_shell::config::Config;
use archtype_shell::engine::Layout;
use archtype_shell::input::{make_key, Input};

fn main() {
    let command = std::env::args().nth(1).unwrap_or_default();
    match command.as_str() {
        "--register" => finish(register_for_current_user()),
        "--unregister" => finish(archtype_tsf::unregister()),
        "--enable-profile" => finish(archtype_tsf::enable_profile()),
        "--disable-profile" => finish(archtype_tsf::disable_profile()),
        "--version" | "-V" => println!("ArchType {}", env!("CARGO_PKG_VERSION")),
        "--selftest" => std::process::exit(if selftest() { 0 } else { 1 }),
        "--check-update" => {
            let current = env!("CARGO_PKG_VERSION");
            let cfg = Config::load(
                &archtype_tsf::paths::layout()
                    .config_path()
                    .to_string_lossy(),
            );
            match archtype_shell::update::latest_version_for(cfg.beta_updates) {
                Some(latest) if archtype_shell::update::is_newer(&latest, current) => {
                    println!("有新版本 {latest}（当前 {current}）")
                }
                Some(_) => println!("已是最新（{current}）"),
                None => {
                    println!("检查更新失败");
                    std::process::exit(1);
                }
            }
        }
        "--install-update" => std::process::exit(install_update()),
        "--settings" => std::process::exit(open_settings(std::env::args().nth(2).as_deref())),
        "--mode" => {
            let mode = std::env::args().nth(2).unwrap_or_else(|| "toggle".into());
            let Some(code) = archtype_tsf::win_util::parse_mode_code(&mode) else {
                eprintln!("未知模式：{mode}（支持 zh|en|translate|toggle）");
                std::process::exit(1);
            };
            let ok = archtype_tsf::win_util::post_mode_switch(code);
            std::process::exit(if ok { 0 } else { 1 });
        }
        "--install-lexicon" | "--use-lexicon" => {
            let layout = archtype_tsf::paths::layout();
            let env = LexiconEnv { layout };
            let argument = std::env::args().nth(2).unwrap_or_default();
            let code = if command == "--use-lexicon" {
                archtype_lexicon::use_lexicon(&env, &argument)
            } else {
                archtype_lexicon::install_lexicon(&env, &argument)
            };
            std::process::exit(code);
        }
        _ => {
            println!(
                "用法：archtype <--register|--unregister|--selftest|--settings [页面]|--version|\
                 --check-update|--install-update|\
                 --install-lexicon [wanxiang|文件.tar.gz]|--use-lexicon rime-ice|wanxiang|\
                 --mode zh|en|translate|toggle|--enable-profile|--disable-profile>"
            );
        }
    }
}

/// 注册 HKLM 之后顺手把当前用户加进输入法列表：手动/源码安装也不用再去语言设置里添加。
/// 没装中文语言时只提示，不把注册判失败（MSI 的 Active Setup 会在各用户登录时再试）。
fn register_for_current_user() -> Result<(), String> {
    archtype_tsf::register()?;
    if let Err(error) = archtype_tsf::enable_profile() {
        eprintln!("ArchType: {error}；装好中文语言后运行 archtype --enable-profile");
    }
    Ok(())
}

fn finish(result: Result<(), String>) {
    match result {
        Ok(()) => println!("OK"),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

/// 下载并安装新版 MSI（自动通过 UAC `runas` 提权运行 `msiexec`）。
fn install_update() -> i32 {
    let current = env!("CARGO_PKG_VERSION");
    let cfg = Config::load(
        &archtype_tsf::paths::layout()
            .config_path()
            .to_string_lossy(),
    );
    let Some(latest) = archtype_shell::update::latest_version_for(cfg.beta_updates) else {
        eprintln!("检查更新失败");
        return 1;
    };
    if !archtype_shell::update::is_newer(&latest, current) {
        println!("已是最新（{current}）");
        return 0;
    }
    let base = format!("https://github.com/Goway-Hui/ArchType/releases/download/v{latest}");
    let name = format!("ArchType-{latest}-x64.msi");
    let dir = std::env::temp_dir().join("archtype-update");
    let msi = match archtype_shell::update::download_verified(&name, &base, &dir) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("下载安装包失败：{error}");
            return 1;
        }
    };
    println!("下载完成：{}", msi.display());
    match run_msiexec_elevated(&msi) {
        Ok(0) => {
            println!("已安装 {latest}");
            0
        }
        // 3010 = ERROR_SUCCESS_REBOOT_REQUIRED：TSF DLL 正被宿主占用，已排队待重启/注销替换
        Ok(3010) => {
            println!("已安装 {latest}（需要注销或重启电脑后生效）");
            0
        }
        Ok(code) => {
            eprintln!("msiexec 失败：退出码 {code}");
            1
        }
        Err(error) => {
            eprintln!("启动提权安装失败：{error}");
            1
        }
    }
}

fn run_msiexec_elevated(msi: &std::path::Path) -> Result<u32, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = "msiexec.exe\0".encode_utf16().collect();
    let params_str = format!("/i \"{}\" /qb /norestart\0", msi.to_string_lossy());
    let params: Vec<u16> = params_str.encode_utf16().collect();

    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info).map_err(|e| format!("UAC 提权被取消或失败：{e}"))?;
        let proc = info.hProcess;
        if proc.is_invalid() {
            return Err("未获得安装进程句柄".into());
        }
        let _ = WaitForSingleObject(proc, INFINITE);
        let mut code = 0u32;
        let _ = GetExitCodeProcess(proc, &mut code);
        let _ = CloseHandle(proc);
        Ok(code)
    }
}

/// 打开「ArchType 设置.exe」（与 macOS 的 `ArchType --settings [页面]` 对齐）。
fn open_settings(page: Option<&str>) -> i32 {
    let exe = archtype_tsf::paths::install_dir().join("ArchType 设置.exe");
    if !exe.is_file() {
        eprintln!("找不到设置程序：{}", exe.display());
        return 1;
    }
    let mut cmd = std::process::Command::new(&exe);
    if let Some(page) = page {
        cmd.arg("--page").arg(page);
    }
    match cmd.spawn() {
        Ok(_) => 0,
        Err(error) => {
            eprintln!("启动设置失败：{error}");
            1
        }
    }
}

/// 词库包（万象）安装/切换用的环境：数据目录与 archtype.conf。
struct LexiconEnv {
    layout: Layout,
}

impl archtype_lexicon::Env for LexiconEnv {
    fn data_dir(&self) -> String {
        self.layout.support_dir.to_string_lossy().into_owned()
    }

    fn get(&self, key: &str) -> String {
        Config::load(&self.layout.config_path().to_string_lossy())
            .value(key)
            .unwrap_or_default()
    }

    fn set(&self, key: &str, value: &str) -> bool {
        Config::set_key_in_file(&self.layout.config_path(), key, value)
    }

    fn reload(&self) -> bool {
        true
    }
}

/// 载入资源目录里的词库打 `nihao`，和 macOS 的自检同一套。
fn selftest() -> bool {
    let layout = archtype_tsf::paths::layout();
    println!("资源目录 {}", layout.resource_dir.display());
    println!("数据目录 {}", layout.support_dir.display());
    println!("配置文件 {}", layout.config_path().display());
    let config = Config::load(&layout.config_path().to_string_lossy());
    let mut input = match Input::load(layout.clone(), config) {
        Ok(input) => input,
        Err(error) => {
            println!("FAIL {error}");
            return false;
        }
    };
    for name in [
        "lexicon.tsv",
        "english.txt",
        "words.lm",
        "s2t.tsv",
        "wubi86.tsv",
        "nnlm.bin",
    ] {
        println!(
            "  {name}：{}",
            if layout.resource(name).is_some() {
                "有"
            } else {
                "没有"
            }
        );
    }

    let mut frame = input.frame(false);
    for c in ['n', 'i', 'h', 'a', 'o'] {
        frame = input.key(&make_key(c as u32, 0, false, None, None, 0, 0, false, 0));
    }
    let first = input
        .shown()
        .first()
        .map(|c| c.text.clone())
        .unwrap_or_default();
    println!("nihao → 第一个候选「{first}」，编辑区「{}」", frame.preedit);
    let frame = input.key(&make_key(0x20, 0, false, None, None, 0, 0, false, 0));
    let committed = frame.commit.unwrap_or_default();
    println!("nihao 空格 → 上屏「{committed}」");
    committed == "你好"
}
