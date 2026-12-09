//! 引擎和文件路径：词库、语言模型、用户词库、输入习惯、自定义词、整句增强模型。
//!
//! 平台无关：Linux 上也能编、能测（macOS 层把 NSBundle 里的资源目录传进来）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use archtype_core::lm::{load_lm, BigramLm, LanguageModel};
use archtype_core::{Engine, Lexicon, MemoryLexicon};

use crate::config::Config;

struct EngineState {
    engine: Engine,
    user_dict_unread: AtomicBool,
    history_unread: AtomicBool,
    /// 串行化快照生成、损坏文件备份与提交给后台保存线程，防止多线程竞态导致旧快照覆盖新快照。
    save_lock: Mutex<()>,
}

/// 进程里共用的一份引擎：外壳在启动时（后台线程）载入，之后所有输入框共用。
///
/// 由 `Box::leak` 放出 `'static` 共享引用，永不释放（进程活多久它活多久）。
/// `Engine` 内部所有可变状态（配置、词库、历史、繁简表、五笔码表等）均由锁保护，
/// 多线程宿主（Windows TSF 各线程）可以安全并发读写，不再需要 `&mut Engine`。
#[derive(Clone, Copy)]
pub struct EngineStore {
    state: &'static EngineState,
}

impl EngineStore {
    pub fn new(engine: Engine) -> Self {
        Self::with_unread(engine, false, false)
    }

    pub fn with_unread(engine: Engine, user_dict_unread: bool, history_unread: bool) -> Self {
        Self {
            state: Box::leak(Box::new(EngineState {
                engine,
                user_dict_unread: AtomicBool::new(user_dict_unread),
                history_unread: AtomicBool::new(history_unread),
                save_lock: Mutex::new(()),
            })),
        }
    }

    pub fn get(&self) -> &'static Engine {
        &self.state.engine
    }

    /// 安全保存用户词库与输入习惯：若启动时原文件存在但读取失败，先备份为 `.bad-<时间戳>`
    /// 再写入，避免静默覆盖丢失用户积累的自学词与习惯；整个过程加锁串行化。
    pub fn save_learning(&self, layout: &Layout) {
        let _guard = self
            .state
            .save_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let user_path = layout.user_dict_path();
        if self.state.user_dict_unread.load(Ordering::Acquire) {
            if backup_corrupt_file(&user_path) {
                self.state.user_dict_unread.store(false, Ordering::Release);
            } else {
                // 备份失败时宁可跳过覆盖，保住磁盘原文件
                return;
            }
        }
        let _ = self.state.engine.save_user_dict_async(user_path);

        let history_path = layout.history_path();
        if self.state.history_unread.load(Ordering::Acquire) {
            if backup_corrupt_file(&history_path) {
                self.state.history_unread.store(false, Ordering::Release);
            } else {
                return;
            }
        }
        let _ = self.state.engine.save_history_async(history_path);
    }

    /// 仅在本进程确实产生过新的学习/忘词改动时才落盘，避免 Windows 多进程宿主失焦时互相用旧快照覆盖磁盘。
    pub fn save_learning_if_dirty(&self, layout: &Layout) {
        if self.state.engine.take_learning_dirty() {
            self.save_learning(layout);
        }
    }
}

fn backup_corrupt_file(path: &std::path::Path) -> bool {
    if !path.exists() {
        return true;
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = PathBuf::from(format!("{}.bad-{ts}", path.display()));
    match std::fs::rename(path, &backup) {
        Ok(()) => {
            eprintln!(
                "ArchType: 原文件读取失败，已备份到 {} 后再保存",
                backup.display()
            );
            true
        }
        Err(e) => {
            eprintln!(
                "ArchType: 备份损坏文件 {} 失败：{e}，跳过覆盖",
                path.display()
            );
            false
        }
    }
}

/// 安装包里的数据和用户数据在哪儿。
#[derive(Clone, Debug)]
pub struct Layout {
    /// 安装包里的数据（词库、英文词表、语言模型、五笔码表、简繁表）。macOS 上是
    /// `ArchType.app/Contents/Resources`（由 NSBundle 给出）。
    pub resource_dir: PathBuf,
    /// 用户数据：`~/Library/Application Support/ArchType`（`ARCHTYPE_DATA_DIR` 可以换，
    /// 自检和测试用）。
    pub support_dir: PathBuf,
}

impl Layout {
    pub fn new(resource_dir: impl Into<PathBuf>, support_dir: impl Into<PathBuf>) -> Self {
        Self {
            resource_dir: resource_dir.into(),
            support_dir: support_dir.into(),
        }
    }

    pub fn ensure_support_dir(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.support_dir)
    }

    pub fn resource(&self, name: &str) -> Option<PathBuf> {
        let path = self.resource_dir.join(name);
        path.is_file().then_some(path)
    }

    pub fn config_path(&self) -> PathBuf {
        self.support_dir.join("archtype.conf")
    }

    pub fn user_dict_path(&self) -> PathBuf {
        self.support_dir.join("user.tsv")
    }

    pub fn history_path(&self) -> PathBuf {
        self.support_dir.join("history.tsv")
    }

    pub fn custom_words_path(&self) -> PathBuf {
        self.support_dir.join("custom.tsv")
    }

    /// 用户导入的整句增强模型（微信输入法的 nlrgpt2_nnlm.bin）
    pub fn imported_nnlm_path(&self) -> PathBuf {
        self.support_dir.join("wetype").join("nlrgpt2_nnlm.bin")
    }

    /// 实际用哪个词库：设置里的 Lexicon（文件在才用）> 安装包里的雾凇词库。
    ///
    /// 安装包里的词库旁边会写一份快照（`.wcache`，下次启动快很多）；安装包是签过名的，
    /// 不能往里写，所以在数据目录放一个指向安装包里词库的链接，快照就落在数据目录。
    pub fn lexicon_path(&self, config: &Config) -> Option<PathBuf> {
        if !config.lexicon.is_empty() {
            let configured = expand_tilde(&config.lexicon);
            if configured.is_file() {
                return Some(configured);
            }
        }
        let bundled = self.resource_dir.join("lexicon.tsv");
        if !bundled.is_file() {
            return None;
        }
        // Windows 上 .wcache 统一写在 %LOCALAPPDATA%\ArchType\cache（见 core::lexicon），
        // 直接读安装目录里的只读 lexicon.tsv 即可，不再往 %APPDATA% 复制 50MB 副本，
        // 避免每次启动重复拷贝和多进程删文件竞争。
        #[cfg(windows)]
        {
            Some(bundled)
        }
        #[cfg(not(windows))]
        {
            if self.ensure_support_dir().is_err() {
                return Some(bundled);
            }
            let link = self.support_dir.join("lexicon.tsv");
            match std::fs::read_link(&link) {
                Ok(target) if target == bundled => Some(link),
                Ok(_) => {
                    let _ = std::fs::remove_file(&link);
                    match std::os::unix::fs::symlink(&bundled, &link) {
                        Ok(()) => Some(link),
                        Err(_) => Some(bundled),
                    }
                }
                Err(_) => {
                    // 仅当路径不存在或是坏软链时才创建软链；绝不删除用户自己放在支持目录里的常规文件
                    if let Ok(meta) = std::fs::symlink_metadata(&link) {
                        if !meta.file_type().is_symlink() {
                            return Some(bundled);
                        }
                        let _ = std::fs::remove_file(&link);
                    }
                    match std::os::unix::fs::symlink(&bundled, &link) {
                        Ok(()) => Some(link),
                        Err(_) => Some(bundled),
                    }
                }
            }
        }
    }

    /// 整句增强模型：设置窗口导入的微信输入法模型优先，没有再用安装包里的 nnlm.bin
    /// （ArchType 自己训的，随包带上）；都没有是 None。
    pub fn nnlm_path(&self) -> Option<PathBuf> {
        let imported = self.imported_nnlm_path();
        if imported.is_file() {
            return Some(imported);
        }
        self.resource("nnlm.bin")
    }
}

/// 载入结果：除了引擎本身，还记录启动时 `user.tsv` / `history.tsv` 是否存在但读取失败。
pub struct LoadedEngine {
    pub engine: Engine,
    pub user_dict_unread: bool,
    pub history_unread: bool,
}

/// 载入引擎：词库、语言模型、英文词表、领域词级模型、整句增强模型、用户词库、输入习惯、自定义词。
///
/// 返回的错误是一整句话，外壳记日志用。词库读不进来才算失败；用户词库、输入习惯、
/// 自定义词缺失是正常的（第一次用还没有）。
pub fn load_engine(layout: &Layout, config: &Config) -> Result<Engine, String> {
    load_engine_checked(layout, config).map(|loaded| loaded.engine)
}

/// 同 [`load_engine`]，并回报用户词库 / 输入习惯是否读取失败（用于保护原文件不被空表覆盖）。
pub fn load_engine_checked(layout: &Layout, config: &Config) -> Result<LoadedEngine, String> {
    let _ = layout.ensure_support_dir();
    let lexicon_path = layout
        .lexicon_path(config)
        .ok_or_else(|| "安装包里没有 lexicon.tsv".to_string())?;
    let lexicon = match MemoryLexicon::from_tsv_path_cached(&lexicon_path) {
        Ok(lex) => lex,
        Err(e) if !config.lexicon.trim().is_empty() => {
            // 自定义词库（或外部下载的词库包）格式不兼容/损坏时，自动回退到安装包自带词库，避免无法打字
            eprintln!(
                "ArchType: 载入词库失败 {}：{e:#}，回退到内置默认词库",
                lexicon_path.display()
            );
            let fallback = layout
                .lexicon_path(&Config::default())
                .ok_or_else(|| format!("载入词库失败 {}：{e:#}", lexicon_path.display()))?;
            MemoryLexicon::from_tsv_path_cached(&fallback)
                .map_err(|fe| format!("载入默认词库失败 {}：{fe:#}", fallback.display()))?
        }
        Err(e) => return Err(format!("载入词库失败 {}：{e:#}", lexicon_path.display())),
    };
    let lexicon: Arc<dyn Lexicon> = Arc::new(lexicon);

    let lm: Arc<dyn LanguageModel> = match layout.resource("words.lm") {
        Some(path) => match load_lm(&path) {
            Ok(lm) => lm,
            Err(e) => {
                eprintln!(
                    "ArchType: 语言模型载入失败 {}：{e:#}，按默认权重排序",
                    path.display()
                );
                Arc::new(BigramLm::default())
            }
        },
        None => Arc::new(BigramLm::default()),
    };

    let mut engine = Engine::new(lexicon, lm);
    // 模糊音索引（兜底默认开）也在这时建好，不留到第一次按键
    engine.prepare_fuzzy();

    if let Some(english) = layout.resource("english.txt") {
        let _ = engine.load_english(&english);
    }

    // 用户自己训的领域词级模型（可选），和 words.lm 混着用
    let domain = layout.support_dir.join("words.domain.lm");
    if domain.is_file() {
        match load_lm(&domain) {
            Ok(model) => engine.set_domain_lm(Some(model)),
            Err(e) => eprintln!("ArchType: 领域词级模型载入失败 {}：{e:#}", domain.display()),
        }
    }

    if let Some(nnlm) = layout.nnlm_path() {
        match engine.load_nnlm(&nnlm) {
            Ok(vocab) => {
                if vocab > 0 {
                    eprintln!(
                        "ArchType: 载入整句增强模型 {}（字表 {vocab}）",
                        nnlm.display()
                    );
                }
            }
            Err(e) => eprintln!("ArchType: 整句增强模型载入失败 {}：{e:#}", nnlm.display()),
        }
    }

    let user_path = layout.user_dict_path();
    let user_dict_unread = match engine.load_user_dict(&user_path) {
        Ok(_) => false,
        Err(e) => {
            if user_path.exists() {
                eprintln!("ArchType: 读取用户词库失败 {}：{e:#}", user_path.display());
                true
            } else {
                false
            }
        }
    };
    let history_path = layout.history_path();
    let history_unread = match engine.load_history(&history_path) {
        Ok(_) => false,
        Err(e) => {
            if history_path.exists() {
                eprintln!(
                    "ArchType: 读取输入习惯失败 {}：{e:#}",
                    history_path.display()
                );
                true
            } else {
                false
            }
        }
    };
    let _ = engine.load_custom_words(layout.custom_words_path());
    // 按配置在后台加载线程预载简繁表和五笔码表，避免首次按键在宿主 UI 线程同步读盘
    if config.traditional {
        if let Some(s2t) = layout.resource("s2t.tsv") {
            let _ = engine.load_conversion(&s2t);
        }
    }
    if config.wubi() {
        if let Some(wubi) = layout.resource("wubi86.tsv") {
            let _ = engine.load_wubi(&wubi);
        }
    }
    engine.clear_learning_dirty();
    Ok(LoadedEngine {
        engine,
        user_dict_unread,
        history_unread,
    })
}

/// 设置里管引擎的部分（模糊音、纠错、双拼、生僻字、繁体、五笔码表），和 Linux 的 applyCoreSettings 一样。
///
/// 返回要记日志的问题（不认识的双拼方案、简繁表或五笔码表载入失败）。
pub fn apply_engine_settings(engine: &Engine, config: &Config, layout: &Layout) -> Vec<String> {
    let mut problems = Vec::new();
    engine.set_fuzzy(config.fuzzy);
    engine.set_fuzzy_groups(config.fuzzy_groups());
    engine.set_shuangpin(config.shuangpin());
    match archtype_core::shuangpin::Scheme::from_name(&config.shuangpin_scheme) {
        Some(scheme) => engine.set_shuangpin_scheme(scheme),
        None => {
            problems.push(format!(
                "不认识双拼方案 {}，用自然码",
                config.shuangpin_scheme
            ));
            engine.set_shuangpin_scheme(archtype_core::shuangpin::Scheme::Ziranma);
        }
    }
    engine.set_shuangpin_abbrev(config.shuangpin_abbrev);
    engine.set_typo_correction(config.typo_correction);
    engine.set_rare_ext_chars(config.rare_ext_chars);

    let mut conversion_loaded = engine.conversion_len() > 0;
    if config.traditional && !conversion_loaded {
        match layout.resource("s2t.tsv") {
            Some(path) => match engine.load_conversion(&path) {
                Ok(len) if len > 0 => conversion_loaded = true,
                Ok(_) => problems.push(format!("简繁表是空的 {}", path.display())),
                Err(e) => problems.push(format!("简繁表载入失败 {}：{e:#}", path.display())),
            },
            None => problems.push("简繁表载入失败（没有 s2t.tsv）".to_string()),
        }
    }
    engine.set_traditional(config.traditional && conversion_loaded);

    if config.wubi() && engine.wubi().is_none() {
        match layout.resource("wubi86.tsv") {
            Some(path) => {
                if let Err(e) = engine.load_wubi(&path) {
                    problems.push(format!(
                        "五笔码表载入失败 {}：{e:#}，先按全拼打",
                        path.display()
                    ));
                }
            }
            None => problems.push("五笔码表载入失败（没有 wubi86.tsv），先按全拼打".to_string()),
        }
    }
    problems
}

fn expand_tilde(path: &str) -> PathBuf {
    archtype_core::llama::expand_home(path)
}

#[cfg(test)]
mod tests {
    // 测试里先 Default 再改一两项更好读
    #![allow(clippy::field_reassign_with_default)]
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("archtype-macos-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const LEXICON: &str = "ni hao\t你好\t900000\nhao\t好\t8000\nshi jian\t时间\t7000\n";

    #[test]
    fn loads_a_lexicon_and_applies_settings() {
        let resource = temp_dir("resource");
        let support = temp_dir("support");
        std::fs::write(resource.join("lexicon.tsv"), LEXICON).unwrap();
        let layout = Layout::new(&resource, &support);
        let config = Config::default();
        let engine = load_engine(&layout, &config).expect("载入引擎");

        #[cfg(unix)]
        assert!(layout.support_dir.join("lexicon.tsv").is_symlink());

        let problems = apply_engine_settings(&engine, &config, &layout);
        assert!(problems.is_empty(), "{problems:?}");
        let _ = std::fs::remove_dir_all(&resource);
        let _ = std::fs::remove_dir_all(&support);
    }

    #[test]
    fn configured_lexicon_wins_when_it_exists() {
        let resource = temp_dir("resource2");
        let support = temp_dir("support2");
        std::fs::write(resource.join("lexicon.tsv"), LEXICON).unwrap();
        let custom = support.join("my-lexicon.tsv");
        std::fs::write(&custom, "ni hao\t拟好\t1\n").unwrap();
        let mut config = Config::default();
        config.lexicon = custom.to_string_lossy().to_string();
        let layout = Layout::new(&resource, &support);
        assert!(load_engine(&layout, &config).is_ok());
        let _ = std::fs::remove_dir_all(&resource);
        let _ = std::fs::remove_dir_all(&support);
    }

    #[test]
    fn missing_lexicon_is_an_error() {
        let resource = temp_dir("resource3");
        let support = temp_dir("support3");
        let layout = Layout::new(&resource, &support);
        assert!(load_engine(&layout, &Config::default()).is_err());
        let _ = std::fs::remove_dir_all(&resource);
        let _ = std::fs::remove_dir_all(&support);
    }
}
