//! 进程级共用状态：配置热重载、后台载引擎、引擎/翻译器/统计单例、退出时保存。
//!
//! 平台外壳只提供资源目录和数据目录（`Layout`），其余逻辑 macOS 与 Windows 共用。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use archtype_core::sync::mutex_lock;
use archtype_core::translate::Translator;
use archtype_core::{Lexicon, MemoryLexicon};

use crate::config::Config;
use crate::engine::{load_engine_checked, EngineStore, Layout};
use crate::stats::Stats;
use crate::translate::{translate_config, TranslatorStore};

/// 配置文件热重载节流间隔：连打期间每 500ms 最多 `stat()` 一次磁盘。
const WATCH_THROTTLE: Duration = Duration::from_millis(500);

/// 收到 SIGTERM / 关机一类的终止请求：主线程看到后保存再退。
static TERMINATE: AtomicBool = AtomicBool::new(false);

pub fn request_terminate() {
    TERMINATE.store(true, Ordering::SeqCst);
}

pub fn terminate_requested() -> bool {
    TERMINATE.load(Ordering::SeqCst)
}

struct WatchState {
    config_stamp: Option<SystemTime>,
    custom_stamp: Option<SystemTime>,
    key_stamp: Option<SystemTime>,
    lexicon_path: Option<PathBuf>,
    lexicon_stamp: Option<SystemTime>,
    nnlm_path: Option<PathBuf>,
    nnlm_stamp: Option<SystemTime>,
    last_check: Option<Instant>,
}

pub struct Runtime {
    pub layout: Layout,
    config: Mutex<Config>,
    config_generation: AtomicU64,
    watch: Mutex<WatchState>,
    engine: OnceLock<EngineStore>,
    translator: TranslatorStore,
    stats: Stats,
    engine_error: Mutex<Option<String>>,
}

impl Runtime {
    pub fn new(layout: Layout) -> Self {
        let config = Config::load(&layout.config_path().to_string_lossy());
        let config_stamp = modified(&layout.config_path());
        let custom_stamp = modified(&layout.custom_words_path());
        let key_stamp = modified(&layout.support_dir.join("translate.key"));
        let lexicon_path = layout.lexicon_path(&config);
        let lexicon_stamp = lexicon_path.as_deref().and_then(modified);
        let nnlm_path = layout.nnlm_path();
        let nnlm_stamp = nnlm_path.as_deref().and_then(modified);
        let translator = TranslatorStore::new();
        translator
            .get()
            .configure(translate_config(&config, &layout));
        let stats = Stats::new(
            &crate::stats::stats_path(&layout.support_dir),
            config.typing_stats,
        )
        .unwrap_or_else(Stats::disabled);
        archtype_core::recent_emoji::set_path(
            &layout
                .support_dir
                .join("emoji-recent.txt")
                .to_string_lossy(),
        );
        Self {
            layout,
            config: Mutex::new(config),
            config_generation: AtomicU64::new(1),
            watch: Mutex::new(WatchState {
                config_stamp,
                custom_stamp,
                key_stamp,
                lexicon_path,
                lexicon_stamp,
                nnlm_path,
                nnlm_stamp,
                last_check: None,
            }),
            engine: OnceLock::new(),
            translator,
            stats,
            engine_error: Mutex::new(None),
        }
    }

    /// 后台载入词库和引擎；载入完成前输入控制器不接按键。
    pub fn start_loading(&'static self) {
        if self.engine.get().is_some() || mutex_lock(&self.engine_error).is_some() {
            return;
        }
        let layout = self.layout.clone();
        let config = self.config();
        std::thread::spawn(move || match load_engine_checked(&layout, &config) {
            Ok(loaded) => {
                let _ = self.engine.set(EngineStore::with_unread(
                    loaded.engine,
                    loaded.user_dict_unread,
                    loaded.history_unread,
                ));
            }
            Err(error) => {
                eprintln!("ArchType: {error}");
                *mutex_lock(&self.engine_error) = Some(error);
            }
        });
    }

    pub fn engine(&self) -> Option<EngineStore> {
        self.engine.get().copied()
    }

    pub fn translator(&self) -> &'static Translator {
        self.translator.get()
    }

    /// 打字统计（统计关着也建，开着时才开始记）。
    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    pub fn engine_error(&self) -> Option<String> {
        mutex_lock(&self.engine_error).clone()
    }

    pub fn config(&self) -> Config {
        mutex_lock(&self.config).clone()
    }

    pub fn config_generation(&self) -> u64 {
        self.config_generation.load(Ordering::Acquire)
    }

    /// 检查 `archtype.conf`、`custom.tsv`、`translate.key` 是否有更新。
    /// `throttle = true` 时每 500ms 最多访问一次磁盘。
    fn refresh_if_changed(&self, throttle: bool) -> Option<Config> {
        let now = Instant::now();
        let mut watch = mutex_lock(&self.watch);
        if throttle {
            if let Some(last) = watch.last_check {
                if now.duration_since(last) < WATCH_THROTTLE {
                    return None;
                }
            }
        }
        watch.last_check = Some(now);

        let custom_path = self.layout.custom_words_path();
        let custom_stamp = modified(&custom_path);
        if watch.custom_stamp != custom_stamp {
            watch.custom_stamp = custom_stamp;
            if let Some(engine) = self.engine() {
                let _ = engine.get().load_custom_words(&custom_path);
            }
        }

        let conf_path = self.layout.config_path();
        let key_path = self.layout.support_dir.join("translate.key");
        let conf_stamp = modified(&conf_path);
        let key_stamp = modified(&key_path);
        let conf_changed = watch.config_stamp != conf_stamp || watch.key_stamp != key_stamp;
        if conf_changed {
            watch.config_stamp = conf_stamp;
            watch.key_stamp = key_stamp;
        }

        // 同时监测 NNLM 模型文件增删/替换（设置页导入/删除 nlrgpt2_nnlm.bin 不一定会改 archtype.conf）
        let nnlm_now = self.layout.nnlm_path();
        let nnlm_stamp = nnlm_now.as_deref().and_then(modified);
        let nnlm_changed = watch.nnlm_path != nnlm_now || watch.nnlm_stamp != nnlm_stamp;
        if nnlm_changed {
            watch.nnlm_path = nnlm_now.clone();
            watch.nnlm_stamp = nnlm_stamp;
        }
        drop(watch);

        if nnlm_changed {
            if let Some(store) = self.engine() {
                std::thread::spawn(move || match nnlm_now {
                    Some(path) => match store.get().load_nnlm(&path) {
                        Ok(vocab) => {
                            eprintln!(
                                "ArchType: 热重载整句增强模型 {}（字表 {vocab}）",
                                path.display()
                            );
                        }
                        Err(e) => {
                            eprintln!("ArchType: 热重载整句增强模型失败 {}：{e:#}", path.display());
                        }
                    },
                    None => {
                        store.get().set_nnlm(None);
                        eprintln!("ArchType: 已卸载整句增强模型");
                    }
                });
            }
        }

        if !conf_changed {
            return None;
        }

        let config = Config::load(&conf_path.to_string_lossy());
        self.translator
            .get()
            .configure(translate_config(&config, &self.layout));
        self.stats().set_enabled(config.typing_stats);
        *mutex_lock(&self.config) = config.clone();
        self.config_generation.fetch_add(1, Ordering::AcqRel);

        // 若主词库路径或文件时间戳变了（切雾凇/万象或覆盖词库），在后台线程热替换基础词库
        let lex_now = self.layout.lexicon_path(&config);
        let lex_stamp = lex_now.as_deref().and_then(modified);
        let lex_changed = {
            let mut watch = mutex_lock(&self.watch);
            if watch.lexicon_path != lex_now || watch.lexicon_stamp != lex_stamp {
                watch.lexicon_path = lex_now.clone();
                watch.lexicon_stamp = lex_stamp;
                true
            } else {
                false
            }
        };
        if lex_changed {
            if let (Some(store), Some(path)) = (self.engine(), lex_now) {
                std::thread::spawn(move || match MemoryLexicon::from_tsv_path_cached(&path) {
                    Ok(lex) => {
                        let lex: Arc<dyn Lexicon> = Arc::new(lex);
                        store.get().set_base_lexicon(lex);
                        eprintln!("ArchType: 热重载词库 {}", path.display());
                    }
                    Err(e) => {
                        eprintln!("ArchType: 热重载词库失败 {}：{e:#}", path.display());
                    }
                });
            }
        }

        Some(config)
    }

    /// 配置文件变了就重读；返回新的设置（没变返回 None）。
    pub fn reload_config_if_changed(&self) -> Option<Config> {
        self.refresh_if_changed(false)
    }

    /// 多线程宿主（如 Windows TSF 各 UI 线程）用的配置同步：
    /// 磁盘检查按 500ms 节流，只要进程内任意线程读到了新配置，其它线程凭版本号也能拿到最新配置。
    pub fn sync_config(&self, seen_generation: &mut u64) -> Option<Config> {
        let _ = self.refresh_if_changed(true);
        let current = self.config_generation.load(Ordering::Acquire);
        if current != *seen_generation {
            *seen_generation = current;
            Some(self.config())
        } else {
            None
        }
    }

    /// 写回设置（设置窗口改的是磁盘上的文件；外壳这边也跟上）。
    pub fn store_config(&self, config: Config) {
        let path = self.layout.config_path();
        let stamp = modified(&path);
        mutex_lock(&self.watch).config_stamp = stamp;
        *mutex_lock(&self.config) = config;
        self.config_generation.fetch_add(1, Ordering::AcqRel);
    }
}

/// 退出前把学习数据交出去（系统可能随时杀掉输入法进程）。
pub fn shutdown(runtime: &Runtime) {
    if let Some(store) = runtime.engine() {
        store.save_learning(&runtime.layout);
        let _ = store.get().save_wait(Some(Duration::from_secs(3)));
    }
    runtime.stats().flush();
    runtime.stats().wait(3000);
}

fn modified(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}
