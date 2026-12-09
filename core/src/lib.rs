//! ArchType 拼音引擎骨架。
//!
//! 流水线：
//! 输入预处理 -> 音节图 -> 束搜索（词典 + 二元 LM） -> 特征/线性打分 -> 候选。
//! LTR / 神经重排 / MixRank 只在接口上预留，尚未接入真实模型。

pub mod autospace;
pub mod beam;
pub mod calc;
pub mod clipboard;
pub(crate) mod compose;
pub mod convert;
pub mod datamark;
pub mod datetime;
pub mod emoji;
pub mod ffi;
pub mod fsutil;
pub mod graph;
pub mod learn;
pub mod lexicon;
mod lexstore;
pub mod llama;
pub mod lm;
pub mod nnlm;
pub(crate) mod postprocess;
pub mod preedit;
mod query;
pub mod rank;
pub mod recent_emoji;
pub mod saver;
pub mod session;
pub mod session_ffi;
pub mod shuangpin;
pub mod stats;
pub mod stats_ffi;
pub mod syllable;
pub mod symbols;
pub mod sync;
pub mod train;
pub mod translate;
pub mod translate_ffi;
#[cfg(feature = "voice")]
pub mod voice_ffi;
#[cfg(not(feature = "voice"))]
pub mod voice_stub;
pub mod wordlm;
pub mod wubi;

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;

pub use crate::beam::{beam_search, BeamConfig, BeamPath, BeamWord};
pub(crate) use crate::compose::is_raw_candidate;
pub use crate::convert::Converter;
pub use crate::graph::{Edge, EdgeKind, GraphMode, GraphOptions, SyllableGraph};
pub use crate::learn::{LearnedLm, UserPairs};
pub use crate::lexicon::{
    FuzzyLexicon, LexEntry, Lexicon, MemoryLexicon, SyllableKey, UserLexicon,
};
pub use crate::lm::{ArpaLm, BigramLm, LanguageModel};
pub use crate::postprocess::{candidate_tier, CandidateTier};
pub use crate::rank::{
    Feature, FeatureWeights, LinearRanker, LtrModel, Ranker, FEATURE_COUNT, FEATURE_NAMES,
};
pub use crate::syllable::{
    is_valid, parse, split, ParseError, ParsedInput, Syllable, SyllableId, SyllableQuery, SYLLABLES,
};

/// 最终候选。
#[derive(Clone, Debug)]
pub struct Candidate {
    pub text: String,
    pub pinyin: String,
    pub score: f64,
    pub features: Feature,
    pub words: Vec<CandidateWord>,
    /// 这个候选用掉了原始输入的前多少字节。
    ///
    /// 整句候选等于输入长度；句首词候选（长句先选「你好」，剩下的接着打）更短，
    /// 前端上屏后应把剩余部分留在输入框里继续转换。
    pub consumed: usize,
}

impl Candidate {
    /// 这个候选所属的显式分层（精确 / 补全 / 简拼 / 模糊音兜底 / 纠错 / 兜底原串）。
    pub fn tier(&self) -> CandidateTier {
        candidate_tier(self)
    }
}

/// 候选内的一个分词。
#[derive(Clone, Debug)]
pub struct CandidateWord {
    pub text: String,
    pub pinyin: String,
    pub freq: f64,
    pub known: bool,
}

/// 引擎配置。
#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub beam: BeamConfig,
    pub max_candidates: usize,
    /// 全拼走不通时是否尝试简拼（zg -> 中国）。
    pub jianpin_fallback: bool,
    /// 是否启用模糊音（总开关）。
    pub fuzzy: bool,
    /// 打开的模糊音分组（`syllable::fuzzy::*` 位掩码），默认平翘舌 + 前后鼻音。
    pub fuzzy_groups: u32,
    /// 每用一处模糊音（一个声母或韵母）多出的代价（自然对数），越大越靠后。
    pub fuzzy_penalty: f64,
    /// 模糊音关着时的兜底：精确读音只能凑出硬拼的结果（yingai -> 因该），而按模糊音
    /// 是个常用词（应该）时，把这个词也给出来。见 [`Engine::fuzzy_fallback`]。
    pub fuzzy_fallback: bool,
    /// 是否使用双拼。
    pub shuangpin: bool,
    /// 双拼方案（自然码、小鹤……）。
    pub shuangpin_scheme: crate::shuangpin::Scheme,
    /// 双拼的简拼：每个键都是声母时（`sm` -> 什么）也当成只打了声母的全拼简拼。
    /// 同样的键按双拼读得通、有词时（小鹤的 `zg` 是 zeng），双拼读出来的排在前面，简拼的词只往后加，
    /// 见 [`Engine::shuangpin_candidates`]。还要 [`EngineConfig::jianpin_fallback`] 开着。
    pub shuangpin_abbrev: bool,
    /// 是否在候选末尾追加原始输入（英文/未登录串）。
    pub english_candidate: bool,
    /// 是否把候选转成繁体。
    pub traditional: bool,
    /// 选词达到阈值后自动加入用户词库。
    pub auto_learn: bool,
    /// 自动学习阈值（选多少次后进用户词库）。
    pub auto_learn_threshold: u32,
    /// 按错键纠错（相邻键、两键按反、多按/漏按）。双拼下不生效。
    pub typo_correction: bool,
    /// 句首词候选最多几个（0 表示不给）。长句打错时可以先选开头的词。
    pub prefix_candidates: usize,
    /// 前面几页之后把剩下的词全补上（整个输入的同音词、句首词、单字），直到
    /// `max_candidates`。关掉时只给最可能的那几页。
    pub more_candidates: bool,
    /// 有神经语言模型时，按束搜索分数取前几条整句用它重排（0 表示不用）。
    pub nnlm_rerank: usize,
}

/// 上文末尾和候选连起来本身是一个词（我 + 要 = 我要）时，上文排序特征至少给这么多
/// （自然对数，和语言模型的分数同一个尺度）。见 [`Engine::word_lm_context_score`]。
pub const MERGED_PAIR_SCORE: f64 = 1.5;

/// 分几次选出来的词，多长以内当成用户造的词（人名、术语、成语大多在四个字以内）。
pub const COMPOSED_WORD_MAX_CHARS: usize = 4;

/// 能拿来联想的词：都是字母、数字、汉字（没有标点、符号、`</s>` 这类记号），不是单个英文字母。
/// 有字级神经语言模型时，联想先从词级模型取这么多个后续词（差不多是前一个词的全部后续词），
/// 按字级模型给第一个字的概率留下 [`ASSOCIATE_RESCORE`] 个，再算整词的概率排出一页。
const ASSOCIATE_POOL: usize = 2000;
/// 见 [`ASSOCIATE_POOL`]：整词的概率每个要算一两步前向（约 1 ms 一步），留得太多上屏时会卡。
const ASSOCIATE_RESCORE: usize = 12;
/// 字级模型认为「下一个字是这个词的第一个字」的 log 概率低于这个（约 1/400）就不拿来联想（学到的搭配不受限）。
const ASSOCIATE_MIN_LOGPROB: f64 = -6.0;

fn associable(word: &str) -> bool {
    let n = word.chars().count();
    n > 0 && word.chars().all(char::is_alphanumeric) && !(n == 1 && word.is_ascii())
}

/// 热度够不够收词：一会儿工夫连着选三次，热度会因为这几毫秒的衰减差一点点到 3，不能因此不收。
fn reached(heat: f64, threshold: f64) -> bool {
    heat + 0.01 >= threshold
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            beam: BeamConfig::default(),
            max_candidates: 10,
            jianpin_fallback: true,
            fuzzy: false,
            fuzzy_groups: crate::syllable::fuzzy::DEFAULT,
            fuzzy_penalty: 2.5,
            fuzzy_fallback: true,
            shuangpin: false,
            shuangpin_scheme: crate::shuangpin::Scheme::Ziranma,
            shuangpin_abbrev: true,
            english_candidate: true,
            traditional: false,
            auto_learn: true,
            auto_learn_threshold: 3,
            typo_correction: true,
            prefix_candidates: 16,
            more_candidates: true,
            nnlm_rerank: 8,
        }
    }
}

/// 用户历史里的一条记录。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HistoryEntry {
    /// 热度：上次使用时的次数，已经按半衰期衰减过，可以带小数。到某个时刻的热度用 [`learn::decayed`] 算。
    pub count: f64,
    /// 上次使用时间（epoch 毫秒）。
    pub last_used_ms: u64,
}

/// 当前时间（epoch 毫秒）。
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 拼音引擎。
pub struct Engine {
    /// 基础词库 + 用户词的合并视图，束搜索实际用它。
    lexicon: Arc<UserLexicon>,
    /// 实际用的词级语言模型：通用模型，或者混上了领域模型（[`Engine::set_domain_lm`]）。
    lm: Arc<dyn LanguageModel>,
    /// 通用模型本身：换掉、去掉领域模型时从它重新混。
    general_lm: Arc<dyn LanguageModel>,
    ranker: Arc<dyn Ranker>,
    config: RwLock<EngineConfig>,
    /// 用户选词历史：候选文本 -> (次数, 上次时间)。
    history: RwLock<HashMap<String, HistoryEntry>>,
    /// 光标前已上屏的文本，用于上下文 bigram 特征。
    context: RwLock<String>,
    /// 用户学到的词搭配（上一个词 -> 这个词）。
    pairs: RwLock<UserPairs>,
    /// 最近一次选的词的最后一个词；光标前的文本以它结尾时，下一个词和它组成搭配。
    last_word: RwLock<String>,
    /// 上上个词的最后一个词：联想时当弱上下文（多词联想，见 [`Engine::associate`]）。
    prev_word: RwLock<String>,
    /// 上一次 input() 给出的候选：文本 -> 分词，选词时用它知道整句是哪几个词。
    /// 分词是词库里的写法；开着繁体时显示的文本和转换前的文本都能查到。
    last_words: RwLock<HashMap<String, Vec<String>>>,
    /// 简繁字符映射表。
    converter: RwLock<Arc<Converter>>,
    /// 英文词表：小写编码 -> 上屏形式（github -> GitHub）。
    english: RwLock<Arc<HashMap<String, String>>>,
    /// 字级神经语言模型（微信输入法的 nlrgpt2，本机有才加载），给整句候选重排。
    nnlm: RwLock<Option<Arc<nnlm::Nnlm>>>,
    /// 五笔码表（选了五笔才载入，见 [`Engine::load_wubi`]）。
    wubi: RwLock<Option<Arc<wubi::WubiTable>>>,
    /// 候选新词：分几次选出来拼成、第一次出现的词，第二次再拼出来才收进用户词库。
    new_words: RwLock<HashMap<String, learn::NewWord>>,
    /// 最近的学习改动（[`Engine::undo_learning`] 用）。
    journal: Mutex<learn::Journal>,
    /// 后台存盘（[`Engine::save_user_dict_async`]）。引擎释放时先写完。
    saver: saver::Saver,
    /// 学习数据（选词热度、搭配、自动学词或忘词）是否自上次存盘后有变化。
    learning_dirty: std::sync::atomic::AtomicBool,
}

impl Engine {
    pub fn new(lexicon: Arc<dyn Lexicon>, lm: Arc<dyn LanguageModel>) -> Self {
        let merged = Arc::new(UserLexicon::new(lexicon));
        Self {
            lexicon: merged,
            general_lm: lm.clone(),
            lm,
            ranker: Arc::new(LinearRanker::default()),
            config: RwLock::new(EngineConfig::default()),
            history: RwLock::new(HashMap::new()),
            context: RwLock::new(String::new()),
            pairs: RwLock::new(UserPairs::default()),
            last_word: RwLock::new(String::new()),
            prev_word: RwLock::new(String::new()),
            last_words: RwLock::new(HashMap::new()),
            converter: RwLock::new(Arc::new(Converter::new())),
            english: RwLock::new(Arc::new(HashMap::new())),
            nnlm: RwLock::new(None),
            wubi: RwLock::new(None),
            new_words: RwLock::new(HashMap::new()),
            journal: Mutex::new(learn::Journal::default()),
            saver: saver::Saver::default(),
            learning_dirty: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// 取出并清零学习脏标记：返回上次存盘后是否有新的学习改动需要落盘。
    pub fn take_learning_dirty(&self) -> bool {
        self.learning_dirty
            .swap(false, std::sync::atomic::Ordering::AcqRel)
    }

    /// 手动清零学习脏标记（直接调了 `save_*` 后使用）。
    pub fn clear_learning_dirty(&self) {
        self.learning_dirty
            .store(false, std::sync::atomic::Ordering::Release);
    }

    /// 加载微信输入法的字级神经语言模型（`nlrgpt2_nnlm.bin`），返回字表大小。
    /// 模型不随 ArchType 分发，见 `docs/DATA.md`。
    pub fn load_nnlm<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let model = nnlm::Nnlm::load(path)?;
        let size = model.vocab_size();
        self.set_nnlm(Some(Arc::new(model)));
        Ok(size)
    }

    pub fn set_nnlm(&self, model: Option<Arc<nnlm::Nnlm>>) {
        if let Ok(mut slot) = self.nnlm.write() {
            *slot = model;
        }
    }

    /// 混上一个领域词级模型（用户拿自己的语料用 `archtype-lmbuild` 训的），None 去掉。
    /// 再设一次是换掉上一个，不会一层层叠着混。权重是 [`lm::DOMAIN_LM_WEIGHT`]。
    pub fn set_domain_lm(&mut self, model: Option<Arc<dyn LanguageModel>>) {
        self.lm = match model {
            Some(domain) => Arc::new(lm::MixedLm::new(
                self.general_lm.clone(),
                domain,
                lm::DOMAIN_LM_WEIGHT,
            )),
            None => self.general_lm.clone(),
        };
    }

    pub fn has_nnlm(&self) -> bool {
        self.nnlm.read().map(|m| m.is_some()).unwrap_or(false)
    }

    /// 设置光标前的文本（上一次上屏的内容）。
    pub fn set_context(&self, text: &str) {
        if let Ok(mut slot) = self.context.write() {
            slot.clear();
            slot.push_str(text);
        }
    }

    pub fn context(&self) -> String {
        self.context.read().map(|s| s.clone()).unwrap_or_default()
    }

    /// 记录一次选词，用于历史特征。时间戳取当前时间。
    pub fn record_selection(&self, word: &str) {
        self.record_selection_at(word, now_ms());
    }

    /// 记录选词；当同一个词选够次数后自动加入用户词库。
    ///
    /// pinyin 是这次上屏时输入的拼音（用于生成用户词条）。词库里已有的词也会被
    /// 加成用户词——这等价于「记住用户的偏好」，不会覆盖原词条。
    /// 「选够次数」看的是衰减后的热度（[`learn::decayed`]），很久以前零零散散选过几次的不算。
    /// 是候选新词（[`Engine::record_composed_word`] 第一次拼出来的）时，这是第二次用，也收进去。
    pub fn record_selection_with_pinyin(&self, word: &str, pinyin: Option<&str>) {
        self.record_selection_with_pinyin_at(word, pinyin, now_ms());
    }

    /// 带时间戳的 [`Engine::record_selection_with_pinyin`]。
    pub fn record_selection_with_pinyin_at(&self, word: &str, pinyin: Option<&str>, at_ms: u64) {
        let cfg = self.config();
        let word = &self.lexicon_form(word);
        let heat = self.record_selection_at(word, at_ms);
        if !cfg.auto_learn || word.is_empty() {
            return;
        }
        let Some(pinyin) = pinyin.filter(|p| !p.trim().is_empty()) else {
            return;
        };
        let threshold = f64::from(cfg.auto_learn_threshold.max(1));
        if reached(heat, threshold) {
            self.add_learned_word(word, pinyin, heat);
        } else if self.take_new_word(word, at_ms) {
            self.add_learned_word(word, pinyin, heat.max(threshold));
        }
    }

    /// 学到的词收进用户词库。heat 是选用热度，决定频次。
    fn add_learned_word(&self, word: &str, pinyin: &str, heat: f64) {
        let cfg = self.config();
        // 候选带的拼音已经是全拼（双拼也翻好了）；以前的前端会传双拼键位串（如 "vsgo"），
        // 那样的要先展开，否则用户词会带着一串无效音节存进去，永远也打不出来。
        let trimmed = pinyin.trim();
        // 会话传进来的已经是全拼：单音节词（shi、zhong）没有空格，不能再当双拼键位串展开
        // （shi -> shang'ch，zhong -> 空），否则用户词会学坏
        let pinyin =
            if cfg.shuangpin && !trimmed.contains(' ') && !crate::syllable::is_valid(trimmed) {
                crate::shuangpin::to_full_pinyin(cfg.shuangpin_scheme, trimmed)
            } else {
                pinyin.to_string()
            };
        if pinyin.trim().is_empty() {
            return;
        }
        // 频次随选用次数增长但有上限，避免用户词压过通用高频词
        let freq = (1000.0 * heat.round().max(1.0)).min(50_000.0);
        let before = self.lexicon.entry(word);
        if self.lexicon.add(&pinyin, word, freq).is_ok() {
            self.journal(vec![learn::Change::UserWord {
                word: word.to_string(),
                before,
                after: self.lexicon.entry(word),
            }]);
        }
    }

    /// 用户分几次选出来、拼成的一个词（最多 [`COMPOSED_WORD_MAX_CHARS`] 个字）（「霜」「频」「阁」→ 霜频阁）：
    /// 记一次选词；第一次只记成「候选新词」，[`learn::NEW_WORD_TTL_MS`]（30 天）里再用一次（再这样拼出来，
    /// 或者直接选了它）才收进用户词库，不用等选够 [`EngineConfig::auto_learn_threshold`] 次。
    ///
    /// 用户特意一段一段挑出来的，多半就是想要这个词；可一次就收的话，挑错一个字（「你好事竣」）
    /// 也成了用户词，所以要第二次确认。一次就打出来的整句不走这里，还是按次数学。
    /// 反馈见 https://x.com/so1v3/status/2120415675969896729
    pub fn record_composed_word(&self, word: &str, pinyin: &str) {
        self.record_composed_word_at(word, pinyin, now_ms());
    }

    /// 带时间戳的 [`Engine::record_composed_word`]。
    pub fn record_composed_word_at(&self, word: &str, pinyin: &str, at_ms: u64) {
        let word = &self.lexicon_form(word);
        // 超过四个字的多半是先选句首词、再选剩下的长句，不是要造的词：照常按次数学
        if word.chars().count() > COMPOSED_WORD_MAX_CHARS {
            self.record_selection_with_pinyin_at(word, Some(pinyin), at_ms);
            return;
        }
        let cfg = self.config();
        let heat = self.record_selection_at(word, at_ms);
        if !cfg.auto_learn || word.is_empty() || pinyin.trim().is_empty() {
            return;
        }
        // 收的时候至少给到「选够次数」那一档的频次，下次一打就排前面
        let threshold = f64::from(cfg.auto_learn_threshold.max(1));
        if self.lexicon.entry(word).is_some()
            || reached(heat, threshold)
            || self.take_new_word(word, at_ms)
        {
            self.add_learned_word(word, pinyin, heat.max(threshold));
            return;
        }
        let Ok(mut new_words) = self.new_words.write() else {
            return;
        };
        let before = new_words.get(word.as_str()).cloned();
        let after = learn::NewWord {
            pinyin: pinyin.trim().to_string(),
            at_ms,
        };
        new_words.insert(word.clone(), after.clone());
        drop(new_words);
        self.journal(vec![learn::Change::NewWord {
            word: word.clone(),
            before,
            after: Some(after),
        }]);
    }

    /// word 是候选新词：从候选新词里拿掉（第二次用了，要么收进用户词库，要么过期了重新算），
    /// 没过期时返回 true。
    fn take_new_word(&self, word: &str, at_ms: u64) -> bool {
        let Ok(mut new_words) = self.new_words.write() else {
            return false;
        };
        let Some(seen) = new_words.remove(word) else {
            return false;
        };
        drop(new_words);
        let fresh = at_ms.saturating_sub(seen.at_ms) <= learn::NEW_WORD_TTL_MS;
        self.journal(vec![learn::Change::NewWord {
            word: word.to_string(),
            before: Some(seen),
            after: None,
        }]);
        fresh
    }

    /// 是不是还在等第二次的候选新词。
    pub fn is_new_word(&self, word: &str) -> bool {
        let word = self.lexicon_form(word);
        self.new_words.read().is_ok_and(|n| n.contains_key(&word))
    }

    /// 带时间戳的选词记录（方便测试），返回这次以后的热度。
    ///
    /// 记两样：这个词的热度，和它跟前后词的搭配（见 [`learn`]）。改了什么记进学习日志，
    /// [`Engine::undo_learning`] 能退回去。
    pub fn record_selection_at(&self, word: &str, at_ms: u64) -> f64 {
        if word.is_empty() {
            return 0.0;
        }
        let word = &self.lexicon_form(word);
        let mut changes = Vec::new();
        let mut heat = 0.0;
        if let Ok(mut history) = self.history.write() {
            // 先按时间衰减再加 1：很久以前用得多的词不会一直顶着
            let before = history.get(word.as_str()).copied();
            let after = learn::bumped(before, at_ms);
            heat = after.count;
            history.insert(word.to_string(), after);
            changes.push(learn::Change::Word {
                word: word.to_string(),
                before,
                after: Some(after),
            });
        }
        // 这个候选是哪几个词拼的（整句「我发给你」= 我 | 发给 | 你）
        let words: Vec<String> = self
            .last_words
            .read()
            .ok()
            .and_then(|m| m.get(word).cloned())
            .filter(|w| !w.is_empty())
            .unwrap_or_else(|| vec![word.to_string()]);
        let start = self.start_word();
        if let Ok(mut pairs) = self.pairs.write() {
            if let Some(prev) = &start {
                changes.extend(pairs.learn(prev, &words[0], at_ms));
            }
            for pair in words.windows(2) {
                changes.extend(pairs.learn(&pair[0], &pair[1], at_ms));
            }
        }
        if let (Ok(mut last), Some(tail)) = (self.last_word.write(), words.last()) {
            if *last != *tail {
                let previous = std::mem::replace(&mut *last, tail.clone());
                // 多词联想：记住再上一个词（同一句里连续选词时更新）
                if !previous.is_empty() && previous != *tail {
                    if let Ok(mut prev) = self.prev_word.write() {
                        *prev = previous.clone();
                    }
                }
                changes.push(learn::Change::LastWord {
                    before: previous,
                    after: tail.clone(),
                });
            }
        }
        self.journal(changes);
        heat
    }

    fn journal(&self, changes: Vec<learn::Change>) {
        if changes.is_empty() {
            return;
        }
        self.learning_dirty
            .store(true, std::sync::atomic::Ordering::Release);
        if let Ok(mut journal) = self.journal.lock() {
            for change in changes {
                journal.push(change);
            }
        }
    }

    /// 学习日志的位置：学习前后各取一次，[`Engine::undo_learning`] 拿这两个数退回中间学到的。
    pub fn learn_mark(&self) -> u64 {
        self.journal.lock().map(|j| j.mark()).unwrap_or(0)
    }

    /// 撤销 [start, end)（[`Engine::learn_mark`] 取的）之间学到的东西：选词热度、搭配、自动收进用户词库的词、
    /// 候选新词都回到学之前。只改回后来没再被改过的（别的输入框接着学了同一个词，那份不动）。
    /// 不重算：学的时候记下了改之前的值。start 已经挤出日志（隔了上千条改动）时什么也不做。
    /// 返回是不是真的退了什么。
    pub fn undo_learning(&self, start: u64, end: u64) -> bool {
        let Some(changes) = self
            .journal
            .lock()
            .ok()
            .and_then(|mut j| j.take(start, end))
        else {
            return false;
        };
        let mut undone = false;
        for change in changes {
            undone |= self.revert(change);
        }
        if undone {
            self.learning_dirty
                .store(true, std::sync::atomic::Ordering::Release);
        }
        undone
    }

    /// 把一条改动改回去（现在的值还是那次改成的才改）。
    fn revert(&self, change: learn::Change) -> bool {
        match change {
            learn::Change::Word {
                word,
                before,
                after,
            } => {
                let Ok(mut history) = self.history.write() else {
                    return false;
                };
                if history.get(&word).copied() != after {
                    return false;
                }
                match before {
                    Some(entry) => history.insert(word, entry),
                    None => history.remove(&word),
                };
            }
            learn::Change::Pair {
                prev,
                cur,
                before,
                after,
            } => {
                let Ok(mut pairs) = self.pairs.write() else {
                    return false;
                };
                if pairs.get(&prev, &cur) != after {
                    return false;
                }
                pairs.set(&prev, &cur, before);
            }
            learn::Change::LastWord { before, after } => {
                let Ok(mut last) = self.last_word.write() else {
                    return false;
                };
                if *last != after {
                    return false;
                }
                *last = before;
            }
            learn::Change::UserWord {
                word,
                before,
                after,
            } => {
                if self.lexicon.entry(&word) != after {
                    return false;
                }
                match before {
                    Some((pinyin, freq)) => {
                        let _ = self.lexicon.add(&pinyin, &word, freq);
                    }
                    None => {
                        self.lexicon.remove(&word);
                    }
                }
            }
            learn::Change::NewWord {
                word,
                before,
                after,
            } => {
                let Ok(mut new_words) = self.new_words.write() else {
                    return false;
                };
                if new_words.get(&word) != after.as_ref() {
                    return false;
                }
                match before {
                    Some(seen) => new_words.insert(word, seen),
                    None => new_words.remove(&word),
                };
            }
        }
        true
    }

    /// 光标前的最后一个词：上一次选的词，而且光标前的文本正好以它结尾
    /// （中间换了输入框、删了字，就不算）。
    fn start_word(&self) -> Option<String> {
        let last = self.last_word.read().ok()?.clone();
        if last.is_empty() {
            return None;
        }
        // 记的是词库里的写法，光标前是上屏的（开着繁体就是转换过的）字
        let shown = self.shown_text(&last);
        let context = self.context.read().ok()?;
        context.trim_end().ends_with(&shown).then_some(last)
    }

    /// 候选显示的字在词库里怎么写。开着繁体时候选是转换过的，学词、记热度和搭配、
    /// 忘词都得用转换前的写法：词库、热度、搭配都按它查，关掉繁体后学过的词也照样能用。
    /// 不是上一次 input() 的候选就原样返回。
    pub fn lexicon_form(&self, shown: &str) -> String {
        if self.config().traditional {
            if let Some(words) = self
                .last_words
                .read()
                .ok()
                .and_then(|m| m.get(shown).cloned())
            {
                if !words.is_empty() {
                    return words.concat();
                }
            }
        }
        shown.to_string()
    }

    /// 词库里的写法在候选里显示成什么：开着繁体就转一次。
    pub(crate) fn shown_text(&self, text: &str) -> String {
        match self.converter.read() {
            Ok(conv) if self.config().traditional && !conv.is_empty() => conv.convert(text),
            _ => text.to_string(),
        }
    }

    /// 学到的搭配数。
    pub fn pair_count(&self) -> usize {
        self.pairs.read().map(|p| p.len()).unwrap_or(0)
    }

    /// 把用户输入习惯（词的热度、词搭配、候选新词）存到 TSV。热度已经衰减得几乎没有的不写。
    /// 在调用的线程上写完才返回（要等 fsync）；按键的线程上用 [`Engine::save_history_async`]。
    pub fn save_history<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        // 后台还排着、正在写的旧数据先写完，别等这次写好以后再盖上去
        self.saver.flush();
        let (history, pairs, new_words) = self.history_snapshot()?;
        let text = crate::learn::history_text(&history, &pairs, &new_words, now_ms());
        crate::fsutil::write_atomic(path.as_ref(), text.as_bytes())
    }

    /// 在后台存输入习惯：这里只在锁里抄一份，排成文字、写文件（两次 fsync）在存盘的线程上做。
    /// 连着几次还没写的合并成一次。[`Engine::save_wait`] 等写完。
    pub fn save_history_async<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        let (history, pairs, new_words) = self.history_snapshot()?;
        let now = now_ms();
        self.saver.submit(
            path.as_ref().to_path_buf(),
            Box::new(move || {
                Ok(crate::learn::history_text(
                    &history, &pairs, &new_words, now,
                ))
            }),
        );
        Ok(())
    }

    /// 在后台存用户词库，见 [`Engine::save_history_async`]。
    pub fn save_user_dict_async<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        let words = self.lexicon.words();
        self.saver.submit(
            path.as_ref().to_path_buf(),
            Box::new(move || Ok(crate::lexicon::user_dict_text(&words))),
        );
        Ok(())
    }

    /// 等后台存盘写完：timeout 是 None 时一直等（进程退出、换词库前），Some(0) 只看一眼。
    /// 写失败的原因只报一次。引擎释放时也会等写完。
    pub fn save_wait(&self, timeout: Option<std::time::Duration>) -> saver::SaveStatus {
        self.saver.wait(timeout)
    }

    /// 输入习惯的一份拷贝（在锁里抄，存盘用）。
    #[allow(clippy::type_complexity)]
    fn history_snapshot(
        &self,
    ) -> Result<(
        HashMap<String, HistoryEntry>,
        UserPairs,
        HashMap<String, learn::NewWord>,
    )> {
        let history = self
            .history
            .read()
            .map_err(|_| anyhow::anyhow!("history lock poisoned"))?
            .clone();
        let pairs = self
            .pairs
            .read()
            .map_err(|_| anyhow::anyhow!("pairs lock poisoned"))?
            .clone();
        let new_words = self
            .new_words
            .read()
            .map_err(|_| anyhow::anyhow!("new words lock poisoned"))?
            .clone();
        Ok((history, pairs, new_words))
    }

    /// 读回 [`Engine::save_history`] 存的输入习惯，返回条数。
    pub fn load_history<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        // 先读文件（可能慢），再拿三把写锁做合并：持锁期间做磁盘 I/O 会挡住选词、学习和联想
        let path = path.as_ref();
        let (lines, _bad) = crate::fsutil::read_lines_lossy(path)
            .map_err(|e| anyhow::anyhow!("读取 {}: {e}", path.display()))?;
        let mut history = self
            .history
            .write()
            .map_err(|_| anyhow::anyhow!("history lock poisoned"))?;
        let mut pairs = self
            .pairs
            .write()
            .map_err(|_| anyhow::anyhow!("pairs lock poisoned"))?;
        let mut new_words = self
            .new_words
            .write()
            .map_err(|_| anyhow::anyhow!("new words lock poisoned"))?;
        Ok(crate::learn::load_history_lines(
            &lines,
            &mut history,
            &mut pairs,
            &mut new_words,
        ))
    }

    /// 上次选这个词时的次数（衰减过、四舍五入），没选过是 0。
    pub fn history_count(&self, word: &str) -> u32 {
        self.history
            .read()
            .ok()
            .and_then(|h| h.get(word).map(|e| e.count.round() as u32))
            .unwrap_or(0)
    }

    /// 这个词 at_ms 时的选词热度（衰减到那时），没选过是 0。
    pub fn history_heat(&self, word: &str, at_ms: u64) -> f64 {
        self.history
            .read()
            .ok()
            .and_then(|h| h.get(word).map(|e| learn::decayed(*e, at_ms)))
            .unwrap_or(0.0)
    }

    pub fn with_config(self, config: EngineConfig) -> Self {
        if let Ok(mut slot) = self.config.write() {
            *slot = config;
        }
        self
    }

    pub fn with_ranker(mut self, ranker: Arc<dyn Ranker>) -> Self {
        self.ranker = ranker;
        self
    }

    fn update_config(&self, f: impl FnOnce(&mut EngineConfig)) {
        if let Ok(mut slot) = self.config.write() {
            f(&mut slot);
        }
    }

    pub fn set_beam_size(&self, beam_size: usize) {
        self.update_config(|c| c.beam.beam_size = beam_size.max(1));
    }

    /// 开关模糊音。
    pub fn set_fuzzy(&self, on: bool) {
        self.update_config(|c| c.fuzzy = on);
    }

    /// 把模糊音索引先建好。模糊音打开或者兜底（默认开）都要用；不先建的话，第一次碰到
    /// 要查模糊音的输入时现建，会卡一下（55 万条约 0.2 秒）。载入词库的后台线程里调。
    pub fn prepare_fuzzy(&self) {
        self.lexicon.prepare_fuzzy();
    }

    /// 模糊音关着时的兜底（见 [`EngineConfig::fuzzy_fallback`]），默认开。
    pub fn set_fuzzy_fallback(&self, on: bool) {
        self.update_config(|c| c.fuzzy_fallback = on);
    }

    /// 设置打开的模糊音分组（`syllable::fuzzy::*` 位掩码）。不用重建索引。
    pub fn set_fuzzy_groups(&self, groups: u32) {
        self.update_config(|c| c.fuzzy_groups = groups & crate::syllable::fuzzy::ALL);
    }

    pub fn set_typo_correction(&self, on: bool) {
        self.update_config(|c| c.typo_correction = on);
    }

    /// 全拼走不通时是否试简拼（见 [`EngineConfig::jianpin_fallback`]），默认开。
    pub fn set_jianpin_fallback(&self, on: bool) {
        self.update_config(|c| c.jianpin_fallback = on);
    }

    /// 是否也出 CJK 扩展 B 区及以后的单字（默认不出，常见字体显示不了；通用规范汉字表里的照常）。
    pub fn set_rare_ext_chars(&self, on: bool) {
        self.update_config(|c| c.beam.rare_ext_chars = on);
    }

    /// 开关双拼。
    pub fn set_shuangpin(&self, on: bool) {
        self.update_config(|c| c.shuangpin = on);
    }

    /// 选双拼方案（不改开关）。
    pub fn set_shuangpin_scheme(&self, scheme: crate::shuangpin::Scheme) {
        self.update_config(|c| c.shuangpin_scheme = scheme);
    }

    /// 双拼的简拼开关（见 [`EngineConfig::shuangpin_abbrev`]）。
    pub fn set_shuangpin_abbrev(&self, on: bool) {
        self.update_config(|c| c.shuangpin_abbrev = on);
    }

    /// 双拼的简拼读法（每个键当一个声母）；开关关着、不全是声母时 None。
    fn shuangpin_abbrev_reading(&self, input: &str) -> Option<crate::shuangpin::Decoded> {
        let cfg = self.config();
        (cfg.shuangpin_abbrev && cfg.jianpin_fallback)
            .then(|| crate::shuangpin::abbrev(cfg.shuangpin_scheme, input))
            .flatten()
    }

    /// 编辑区里怎么显示还没选的输入：双拼翻成全拼（`vsgo` -> `zhong'guo`），全拼返回 None。
    /// 按双拼读不通、只能当简拼时显示简拼（`sm` -> `s'm`）。
    pub fn shuangpin_display(&self, input: &str) -> Option<String> {
        let cfg = self.config();
        if !cfg.shuangpin {
            return None;
        }
        let scheme = cfg.shuangpin_scheme;
        if crate::shuangpin::decode(scheme, input).is_empty() {
            if let Some(abbrev) = self.shuangpin_abbrev_reading(input) {
                return Some(abbrev.pinyin);
            }
        }
        Some(crate::shuangpin::display(scheme, input))
    }

    /// 开关繁体输出。
    pub fn set_traditional(&self, on: bool) {
        self.update_config(|c| c.traditional = on);
    }

    /// 载入简繁映射表，返回条目数。
    /// 载入英文词表，返回词条数。
    ///
    /// 每行一个词；也直接接受 rime 的 en.dict.yaml（「上屏<TAB>编码」，
    /// 注释和 YAML 头会被跳过）。只收 2~32 个字母的编码。
    pub fn load_english<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let text = std::fs::read_to_string(path)?;
        Ok(self.load_english_str(&text))
    }

    /// 从字符串载入英文词表（追加），返回累计词条数。
    pub fn load_english_str(&self, text: &str) -> usize {
        let mut map: HashMap<String, String> = self
            .english
            .read()
            .map(|m| m.as_ref().clone())
            .unwrap_or_default();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut cols = line.split('\t');
            let word = cols.next().unwrap_or("").trim();
            let code = cols.next().map(str::trim).unwrap_or(word);
            if code.len() < 2 || code.len() > 32 || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
                continue;
            }
            if word.is_empty() || !word.eq_ignore_ascii_case(code) {
                // 缩写（January<TAB>Jan）只认上屏与编码一致的条目
                continue;
            }
            let key = code.to_ascii_lowercase();
            match map.entry(key) {
                Entry::Vacant(slot) => {
                    slot.insert(word.to_string());
                }
                Entry::Occupied(mut slot) => {
                    // 同一个词有大小写两种写法时，留全小写的（march 而不是 March）
                    if word.bytes().all(|b| !b.is_ascii_uppercase()) {
                        slot.insert(word.to_string());
                    }
                }
            }
        }
        let len = map.len();
        if let Ok(mut slot) = self.english.write() {
            *slot = Arc::new(map);
        }
        len
    }

    pub fn english_len(&self) -> usize {
        self.english.read().map(|m| m.len()).unwrap_or(0)
    }

    pub fn load_conversion<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let conv = Converter::from_tsv_path(path)?;
        let len = conv.len();
        if let Ok(mut slot) = self.converter.write() {
            *slot = Arc::new(conv);
        }
        Ok(len)
    }

    /// 直接装载一张映射表（测试或程序内生成时用）。
    pub fn install_converter(&self, conv: Converter) {
        if let Ok(mut slot) = self.converter.write() {
            *slot = Arc::new(conv);
        }
    }

    pub fn conversion_len(&self) -> usize {
        self.converter.read().map(|c| c.len()).unwrap_or(0)
    }

    /// 把候选转成繁体，并合并转换后重复的候选。分词不转，还是词库里的写法（学词用）。
    fn apply_traditional(&self, candidates: &mut Vec<Candidate>) {
        let conv = match self.converter.read() {
            Ok(slot) if !slot.is_empty() => slot.clone(),
            _ => return,
        };
        let mut best: HashMap<String, Candidate> = HashMap::new();
        for mut candidate in std::mem::take(candidates) {
            candidate.text = conv.convert(&candidate.text);
            match best.entry(candidate.text.clone()) {
                Entry::Vacant(slot) => {
                    slot.insert(candidate);
                }
                Entry::Occupied(mut slot) => {
                    if candidate.score > slot.get().score {
                        slot.insert(candidate);
                    }
                }
            }
        }
        let mut list: Vec<Candidate> = best.into_values().collect();
        list.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });
        list.truncate(self.config().max_candidates.max(1));
        *candidates = list;
    }

    /// 载入五笔码表（`wubi86.tsv`），替换上一次载入的，返回条数。
    pub fn load_wubi<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let table = wubi::WubiTable::load_tsv(path)?;
        let len = table.len();
        self.set_wubi(Some(Arc::new(table)));
        Ok(len)
    }

    /// 换五笔码表，None 卸掉。
    pub fn set_wubi(&self, table: Option<Arc<wubi::WubiTable>>) {
        if let Ok(mut slot) = self.wubi.write() {
            *slot = table;
        }
    }

    /// 载入了的五笔码表。
    pub fn wubi(&self) -> Option<Arc<wubi::WubiTable>> {
        self.wubi.read().ok().and_then(|t| t.clone())
    }

    pub fn set_max_candidates(&self, max_candidates: usize) {
        self.update_config(|c| c.max_candidates = max_candidates.max(1));
    }

    pub fn set_more_candidates(&self, on: bool) {
        self.update_config(|c| c.more_candidates = on);
    }

    pub fn lexicon(&self) -> &Arc<UserLexicon> {
        &self.lexicon
    }

    pub fn base_lexicon(&self) -> Arc<dyn Lexicon> {
        self.lexicon.base()
    }

    /// 热替换基础词库（切雾凇 / 万象词库时无需重建 Engine 或重启输入法进程）。
    pub fn set_base_lexicon(&self, lexicon: Arc<dyn Lexicon>) {
        lexicon.prepare_fuzzy();
        self.lexicon.set_base(lexicon);
    }

    /// 添加用户词（拼音可以是 ni hao / nihao / xi'an）。
    pub fn add_user_word(&self, pinyin: &str, word: &str, freq: f64) -> Result<()> {
        self.lexicon.add(pinyin, word, freq)?;
        self.learning_dirty
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    /// 删除用户词，返回是否删掉了。
    pub fn remove_user_word(&self, word: &str) -> bool {
        let removed = self.lexicon.remove(word);
        if removed {
            self.learning_dirty
                .store(true, std::sync::atomic::Ordering::Release);
        }
        removed
    }

    /// 忘掉学过的一个词（候选框里 Ctrl+Delete）：用户词库里的这个词、它的选词热度、
    /// 和它有关的搭配都去掉。词库里本来就有的词删不掉，去掉学到的加分后回到原来的位置。
    /// 设置里加的自定义词不动。返回是否真的忘掉了什么。
    pub fn forget_word(&self, word: &str) -> bool {
        let word = self.lexicon_form(word);
        let word = word.as_str();
        if word.is_empty() || self.lexicon.is_custom(word) {
            return false;
        }
        let mut forgot = self.lexicon.remove(word);
        if let Ok(mut history) = self.history.write() {
            forgot |= history.remove(word).is_some();
        }
        if let Ok(mut new_words) = self.new_words.write() {
            forgot |= new_words.remove(word).is_some();
        }
        if let Ok(mut pairs) = self.pairs.write() {
            forgot |= pairs.remove_word(word) > 0;
        }
        // 下一次上屏别再拿刚忘掉的词接搭配
        if let Ok(mut last) = self.last_word.write() {
            if *last == word {
                last.clear();
            }
        }
        if forgot {
            self.learning_dirty
                .store(true, std::sync::atomic::Ordering::Release);
        }
        forgot
    }

    pub fn user_words(&self) -> Vec<(String, String, f64)> {
        self.lexicon.words()
    }

    /// 存用户词库（在调用的线程上写完才返回）；按键的线程上用 [`Engine::save_user_dict_async`]。
    pub fn save_user_dict<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        self.saver.flush();
        self.lexicon.save_tsv(path)
    }

    pub fn load_user_dict<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        self.lexicon.load_tsv(path)
    }

    /// 读自定义词文件（custom.tsv），整体替换上一次读到的；文件不存在就清空。
    pub fn load_custom_words<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        self.lexicon.load_custom(path)
    }

    pub fn lm(&self) -> &Arc<dyn LanguageModel> {
        &self.lm
    }

    pub fn config(&self) -> EngineConfig {
        self.config.read().map(|c| c.clone()).unwrap_or_default()
    }

    /// 基于上一词的候选预测（「预测词库」）：先是用户学到的搭配（prev 后面选过的，热的在前，
    /// 热度不到 [`learn::MIN_PICK_HEAT`] 的不算），再是词级语言模型里常跟在 prev 后面的词。
    ///
    /// 返回 (词, 分数)，按分数降序：模型的是对数概率（不大于 0），学到的搭配是 ln(1+热度)（大于 0，排在前面）。
    /// 都是词库里的写法。语言模型没接入预测能力、也没学过时返回空。
    pub fn predict_next(&self, prev: &str, limit: usize) -> Vec<(String, f64)> {
        let mut out: Vec<(String, f64)> = self
            .pairs
            .read()
            .map(|pairs| pairs.next_words(prev, now_ms()))
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, heat)| *heat >= learn::MIN_PICK_HEAT)
            .map(|(word, heat)| (word, heat.ln_1p()))
            .take(limit)
            .collect();
        for (word, score) in self.lm.top_next(prev, limit) {
            if out.len() >= limit {
                break;
            }
            if !out.iter().any(|(w, _)| *w == word) {
                out.push((word, score));
            }
        }
        out
    }

    /// 上屏以后的联想（会话用）：before 是光标前已上屏的字（末尾是刚上屏的 just），返回最多 limit 个
    /// 常跟在后面的词（词库里的写法）。
    ///
    /// 上下文按强弱分三级：最近一次选的词（主）、再上一个词（弱，多词上下文）、
    /// 末尾 4、3、2、1 个字（只在前面都查不到时兜底，短的字查出来的多半接不上）。
    /// 去掉标点、符号、单个字母，和刚上屏的一样的。
    pub fn associate(&self, before: &str, just: &str, limit: usize) -> Vec<String> {
        let mut keys: Vec<(String, f64)> = Vec::new();
        let mut primary: Option<String> = None;
        if let Ok(last) = self.last_word.read() {
            if !last.is_empty() && before.ends_with(&self.shown_text(&last)) {
                primary = Some(last.to_string());
            }
        }
        if let Ok(prev) = self.prev_word.read() {
            if !prev.is_empty()
                && primary.as_deref() != Some(prev.as_str())
                && before.ends_with(&self.shown_text(&prev))
            {
                // 弱上下文：分数统一压低一档，主上下文查到的词仍然在前
                keys.push((prev.clone(), -1.0));
            }
        }
        if let Some(primary) = &primary {
            keys.insert(0, (primary.clone(), 0.0));
        }
        let just_plain = self.lexicon_form(just);
        let nnlm = self.nnlm.read().ok().and_then(|m| m.clone());
        let pool = if nnlm.is_some() {
            ASSOCIATE_POOL.max(limit)
        } else {
            limit.saturating_mul(2)
        };
        let mut out: Vec<(String, f64)> = Vec::new();
        let mut learned: Vec<String> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (key, penalty) in &keys {
            learned.extend(
                self.pairs
                    .read()
                    .map(|p| p.next_words(key, now_ms()))
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|(_, heat)| *heat >= learn::MIN_PICK_HEAT)
                    .map(|(w, _)| w),
            );
            for (word, score) in self.predict_next(key, pool) {
                if !associable(&word) || word == *key || word == just || word == just_plain {
                    continue;
                }
                if !seen.insert(word.clone()) {
                    continue;
                }
                out.push((word, score + penalty));
            }
        }
        // 主、弱上下文都查不到：退回末尾 1..4 个字（原来的行为）
        if out.is_empty() {
            let chars: Vec<char> = before.chars().collect();
            for n in (1..=chars.len().min(4)).rev() {
                let tail: String = chars[chars.len() - n..].iter().collect();
                if primary.as_deref() == Some(tail.as_str())
                    || keys.iter().any(|(key, _)| *key == tail)
                {
                    continue;
                }
                learned.extend(
                    self.pairs
                        .read()
                        .map(|p| p.next_words(&tail, now_ms()))
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|(_, heat)| *heat >= learn::MIN_PICK_HEAT)
                        .map(|(w, _)| w),
                );
                for (word, score) in self.predict_next(&tail, pool) {
                    if !associable(&word) || word == tail || word == just || word == just_plain {
                        continue;
                    }
                    if !seen.insert(word.clone()) {
                        continue;
                    }
                    out.push((word, score));
                }
                if !out.is_empty() {
                    break;
                }
            }
        }
        if out.is_empty() {
            return Vec::new();
        }
        if let Some(model) = &nnlm {
            // 词级模型给的是 ln(P(词|前词) / P(词))，按它排偏向罕见的固定搭配（你好 -> 久放、谢谢 -> 抬爱）；
            // 字级模型给的是真正的条件概率：按「光标前的字接这个词的第一个字」重排，学到的搭配照旧在前
            // 先按第一个字的概率粗筛（一次前向，之后每个词只是一次点积），再给留下的算整词的概率
            let context = model.context_tokens(before);
            let mut scored: Vec<(String, f64, bool)> = out
                .into_iter()
                .map(|(w, _)| {
                    let first = w.chars().next().unwrap_or(' ');
                    let r = f64::from(model.next_char_logprob(&context, first));
                    let mine = learned.contains(&w);
                    (w, r, mine)
                })
                .filter(|(_, r, mine)| *mine || *r >= ASSOCIATE_MIN_LOGPROB)
                .collect();
            scored.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.total_cmp(&a.1)));
            scored.truncate(ASSOCIATE_RESCORE);
            // 整词的 log 概率按字数的平方根折算：不全按总和（总偏向单字）也不全按平均（总偏向长词）
            let texts: Vec<&str> = scored.iter().map(|(w, _, _)| w.as_str()).collect();
            let whole = model.score_many(&context, &texts);
            for ((w, r, _), s) in scored.iter_mut().zip(whole) {
                let n = w.chars().count().max(1) as f64;
                *r = s / n.sqrt();
            }
            scored.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.total_cmp(&a.1)));
            out = scored.into_iter().map(|(w, r, _)| (w, r)).collect();
        }
        out.truncate(limit);
        out.into_iter().map(|(w, _)| w).collect()
    }

    pub fn input(&self, raw: &str) -> Vec<Candidate> {
        self.input_at(raw, now_ms())
    }

    /// 带时间戳的输入：历史特征的时间衰减按 at_ms 计算，便于测试与回放。
    pub fn input_at(&self, raw: &str, at_ms: u64) -> Vec<Candidate> {
        self.try_input_at(raw, at_ms).unwrap_or_default()
    }

    /// 可返回错误的版本，供 CLI/FFI 使用。
    pub fn try_input(&self, raw: &str) -> Result<Vec<Candidate>> {
        self.try_input_at(raw, now_ms())
    }

    pub fn try_input_at(&self, raw: &str, at_ms: u64) -> Result<Vec<Candidate>> {
        let cfg = self.config();
        let mut result = if cfg.shuangpin {
            self.shuangpin_candidates(raw, at_ms)?
        } else {
            self.pinyin_candidates(raw, None, true, None, at_ms)?
        };
        self.prepend_custom_codes(raw, &mut result);
        if let Ok(mut last) = self.last_words.write() {
            last.clear();
            for c in &result {
                if !is_raw_candidate(c) {
                    let words: Vec<String> = c.words.iter().map(|w| w.text.clone()).collect();
                    if cfg.traditional {
                        last.insert(words.concat(), words.clone());
                    }
                    last.insert(c.text.clone(), words);
                }
            }
        }
        // 自定义词里的 \n、\t 到这里才换成真的换行、制表符（词库是一行一条的 TSV）
        for c in &mut result {
            if c.text.contains('\\') {
                c.text = unescape_custom(&c.text);
            }
        }
        Ok(result)
    }
}

/// 词频低于这个数的词不受「精确优先」保护（rime-ice 里约排在 20 万名以后，多是生僻或凑出来的条目）。
pub(crate) const EXACT_PROTECT_MIN_FREQ: f64 = 1000.0;
/// 整个输入是一个词、音节数到这个数时，「精确优先」不看词频，几个词拼出来的候选也排它后面。
pub(crate) const EXACT_LONG_SYLLABLES: usize = 3;
/// 上面这条规则要的最低词频：只有个位数词频的条目（赤锦腕 1、大李窑 3）多是人名地名，
/// 撞上常用词拼出来的整句（吃 | 今晚、搭理 | 要）时不该抢第一；它们照样在第一页的同音词里。
/// 占位词频是 100，手工补的冷门词（发一版 65）也在这条线以上。
pub(crate) const EXACT_LONG_MIN_FREQ: f64 = 10.0;

/// 自定义词的转义：`\n` 换行、`\t` 制表符、`\\` 反斜杠，其余原样。
pub fn unescape_custom(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests;
