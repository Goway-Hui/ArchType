//! 拼音与双拼查询流水线：音节图构建、束搜索、打分特征提取、模糊音兜底、句首与长尾补充。

use std::collections::HashMap;

use anyhow::Result;

use crate::beam::{beam_search, BeamPath, BeamWord};
use crate::compose::{
    abbrev_before_last, compose_candidates, dedupe_by_text, drop_forced_chinese,
    exact_segmentations, is_mixed_jianpin, is_rare_char, is_raw_candidate, is_sentence,
    prefix_on_syllable_boundaries, sentence_head, TailTier,
};
use crate::graph::{EdgeKind, GraphMode, GraphOptions, SyllableGraph};
use crate::learn::LearnedLm;
use crate::lexicon::{FuzzyLexicon, Lexicon};
use crate::postprocess;
use crate::rank::Feature;
use crate::syllable::{parse, SyllableQuery};
use crate::{
    Candidate, CandidateWord, Engine, HistoryEntry, EXACT_LONG_MIN_FREQ, EXACT_LONG_SYLLABLES,
    EXACT_PROTECT_MIN_FREQ, MERGED_PAIR_SCORE,
};

impl Engine {
    /// 输入正好是某个自定义编码（mail、wdyx）时，把对应的词放在最前面。
    pub(crate) fn prepend_custom_codes(&self, raw: &str, result: &mut Vec<Candidate>) {
        let words = self.lexicon.custom_code_words(raw.trim());
        if words.is_empty() {
            return;
        }
        result.retain(|c| !words.contains(&c.text));
        // 自定义编码可能对应很多词（custom.tsv 里同一个编码写了十几条），按候选上限截断
        let max = self.config.max_candidates.max(1);
        let front: Vec<Candidate> = words
            .into_iter()
            .take(max)
            .map(|text| Candidate {
                pinyin: String::new(),
                score: 0.0,
                features: Feature::default(),
                words: vec![CandidateWord {
                    text: text.clone(),
                    pinyin: String::new(),
                    freq: crate::lexicon::CUSTOM_WORD_FREQ,
                    known: true,
                }],
                consumed: raw.len(),
                text,
            })
            .collect();
        result.splice(0..0, front);
        result.truncate(max);
    }

    /// 双拼：先把键翻成全拼（`vsgo` -> `zhong'guo`），再走全拼那一套，
    /// 最后把候选用掉的全拼字节数换回双拼键的字节数。
    pub(crate) fn shuangpin_candidates(&self, raw: &str, at_ms: u64) -> Result<Vec<Candidate>> {
        let display = raw.trim();
        let leading = raw.len() - raw.trim_start().len();
        let scheme = self.config.shuangpin_scheme;
        let variants = crate::shuangpin::decode(scheme, display);
        let abbrev = self.shuangpin_abbrev_reading(display);
        let Some(first) = variants.first() else {
            if let Some(abbrev) = &abbrev {
                // 按双拼读不通、每个键都是声母（sm）：当全拼的简拼 s'm 打，和全拼打 sm 一样
                let mut result =
                    self.pinyin_candidates(&abbrev.pinyin, Some(display), false, None, at_ms)?;
                map_shuangpin_consumed(&mut result, abbrev, raw, display.len(), leading);
                return Ok(result);
            }
            // 翻不了（不是双拼）：只给原始串
            let mut result = Vec::new();
            self.append_raw_candidate(display, None, &mut result);
            for c in &mut result {
                c.consumed = raw.len();
            }
            return Ok(result);
        };
        // 双拼里每个音节固定两键：配成对的音节已经打全，不能再当前缀补成别的音节
        // （lo'ji 的 ji 不是 jiu 的前缀）；只有奇数键末尾悬空的声母才需要补全（vsg -> zhong'g）。
        let completion = display
            .bytes()
            .filter(|&b| scheme.is_key(b.to_ascii_lowercase()))
            .count()
            % 2
            == 1;
        // 有重码（lo / luo）时，各读法的束搜索结果在这里按分数合并，再一起走全拼后面那套按位置排的
        // 步骤（选过的提前、原始串和英文的位置、整句和句首词的穿插、翻页长尾）。不能等排完再按分数
        // 重排或尾追加：重排会把这些位置全打乱，尾追加会让前一组的长尾把候选数填满（#226：loji 里
        // lo 读法硬凑的「咯 | 就」排在 luo 读法打全的「逻辑」前面）。
        let (primary, found) = if variants.len() == 1 {
            (first, None)
        } else {
            let max = self.config.max_candidates.max(1);
            let mut best: Option<(usize, f64)> = None;
            let mut merged = Vec::new();
            for (i, v) in variants.iter().enumerate() {
                let found = self.query_plain(&v.pinyin.to_ascii_lowercase(), completion, at_ms)?;
                let top = found.first().map_or(f64::NEG_INFINITY, |c| c.score);
                if best.is_none_or(|(_, s)| top > s) {
                    best = Some((i, top));
                }
                merged.extend(found);
            }
            let mut merged = dedupe_by_text(merged);
            merged.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.text.cmp(&b.text))
            });
            merged.truncate(max);
            // 第一名所在的读法当主读法：句首词、翻页长尾和用掉的键数都按它算
            (&variants[best.map_or(0, |b| b.0)], Some(merged))
        };
        let mut result =
            self.pinyin_candidates(&primary.pinyin, Some(display), completion, found, at_ms)?;
        map_shuangpin_consumed(&mut result, primary, raw, display.len(), leading);
        if let Some(abbrev) = abbrev.filter(|a| a.ends.len() <= SHUANGPIN_ABBREV_MAX_KEYS) {
            self.add_shuangpin_abbrev_words(&abbrev, raw, display, leading, &mut result, at_ms)?;
        }
        Ok(result)
    }

    /// 双拼读得通、同样的键也能当简拼时（小鹤的 `zg`：zeng 和 z'g），把简拼对得上的词加进双拼的候选。
    ///
    /// 「只能加」（docs/ENGINE-INVARIANTS.md）：双拼读出来的有词时，它的候选一个不少、先后不变，
    /// 简拼的词（只要词库里够常用的整词，不要几个字硬凑的，最多 [`SHUANGPIN_ABBREV_WORDS`] 个）
    /// 插在它的前 [`SHUANGPIN_ABBREV_AFTER`] 个后面；双拼读出来的一个认识的词都没有时，
    /// 简拼的候选整个排在前面，和读不通时一样。
    fn add_shuangpin_abbrev_words(
        &self,
        abbrev: &crate::shuangpin::Decoded,
        raw: &str,
        display: &str,
        leading: usize,
        result: &mut Vec<Candidate>,
        at_ms: u64,
    ) -> Result<()> {
        let known = |c: &Candidate| {
            !is_raw_candidate(c) && !c.words.is_empty() && c.words.iter().all(|w| w.known)
        };
        if !result.iter().any(known) {
            let mut front =
                self.pinyin_candidates(&abbrev.pinyin, Some(display), false, None, at_ms)?;
            map_shuangpin_consumed(&mut front, abbrev, raw, display.len(), leading);
            front.retain(|c| !result.iter().any(|r| r.text == c.text));
            result.splice(0..0, front);
            result.truncate(self.config.max_candidates.max(1));
            return Ok(());
        }
        let keys = abbrev.ends.len();
        let mut words: Vec<Candidate> = self
            .query_plain(&abbrev.pinyin, false, at_ms)?
            .into_iter()
            .filter(|c| {
                c.words.len() == 1
                    && c.words[0].known
                    && c.features.typo_count == 0.0
                    && c.pinyin.split_whitespace().count() == keys
            })
            .collect();
        if self.config.traditional {
            self.apply_traditional(&mut words);
        }
        words.retain(|c| !result.iter().any(|r| r.text == c.text));
        words.retain(|c| c.words[0].freq >= EXACT_PROTECT_MIN_FREQ);
        // 候选满了也不挤掉双拼读出来的（翻页长尾最后的生僻字）
        let room = self
            .config
            .max_candidates
            .max(1)
            .saturating_sub(result.len());
        words.truncate(SHUANGPIN_ABBREV_WORDS.min(room));
        if words.is_empty() {
            return Ok(());
        }
        for c in &mut words {
            c.consumed = raw.len();
        }
        let at = SHUANGPIN_ABBREV_AFTER.min(result.len());
        result.splice(at..at, words);
        Ok(())
    }

    /// 全拼的完整流程。`raw_display` 给了的话（双拼），原始串候选用它而不是 raw。
    /// `completion` 控制末音节前缀补全：双拼配成对的音节已打全，只有悬空声母才开。
    /// `found` 给了的话（双拼几种读法合并好的束搜索结果）不再查一遍，直接接着排。
    pub(crate) fn pinyin_candidates(
        &self,
        raw: &str,
        raw_display: Option<&str>,
        completion: bool,
        found: Option<Vec<Candidate>>,
        at_ms: u64,
    ) -> Result<Vec<Candidate>> {
        let display = raw.trim();
        let normalized = display.to_ascii_lowercase();
        let (mut result, mut graphs) = match found {
            Some(found) => (found, None),
            None => {
                self.run_query_with_graphs(&normalized, at_ms, self.config.fuzzy, completion)?
            }
        };

        postprocess::stabilize_input(&mut result, &normalized);
        self.promote_custom(&mut result);
        // 普通全拼（未传 raw_display）可直接复用已建好的全拼图判断精确可读性，省一次建图
        let known_plain = if raw_display.is_none() && !self.config.shuangpin {
            graphs.as_ref().map(|g| g.full.has_exact_path())
        } else {
            None
        };
        self.append_raw_candidate(raw_display.unwrap_or(display), known_plain, &mut result);
        let english_only = drop_forced_chinese(&mut result);
        if self.config.traditional {
            self.apply_traditional(&mut result);
        }
        for candidate in &mut result {
            candidate.consumed = raw.len();
        }
        if english_only {
            // 打的是英文词（iphone、hello）：硬解出来的中文都去掉了，也不补句首词
            return Ok(result);
        }
        if (self.config.prefix_candidates > 0 || self.config.more_candidates) && graphs.is_none() {
            graphs = self.build_query_graphs(&normalized, completion);
        }
        if self.config.prefix_candidates > 0 {
            let leading = raw.len() - raw.trim_start().len();
            let mut prefix = match graphs.as_mut() {
                Some(g) => self.prefix_candidates_with_graphs(g, completion)?,
                None => Vec::new(),
            };
            let _ = prefix_on_syllable_boundaries(&result, &normalized, &mut prefix);
            for candidate in &mut prefix {
                candidate.consumed = leading + letters_to_bytes(display, candidate.consumed);
                if self.config.traditional {
                    if let Ok(conv) = self.converter.read() {
                        if !conv.is_empty() {
                            candidate.text = conv.convert(&candidate.text);
                        }
                    }
                }
            }
            if let Some(head) = sentence_head(&result, &normalized) {
                let mut head = head;
                head.text = self.shown_text(&head.text);
                head.consumed = leading + letters_to_bytes(display, head.consumed);
                prefix.insert(0, head);
            }
            compose_candidates(&mut result, prefix, self.config.max_candidates.max(1));
        }
        if self.config.more_candidates {
            if let Some(g) = graphs.as_mut() {
                self.append_more_candidates(raw, display, &normalized, g, &mut result)?;
            }
        }
        Ok(result)
    }

    fn build_query_graphs(&self, normalized: &str, completion: bool) -> Option<QueryGraphs> {
        let parsed = parse(normalized).ok()?;
        if parsed.is_empty() {
            return None;
        }
        let typo = self.config.typo_correction && !self.config.shuangpin;
        let full = SyllableGraph::build(
            &parsed,
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: true,
                typo,
                completion,
            },
        );
        Some(QueryGraphs {
            parsed,
            full,
            abbrev: None,
            abbrev_computed: false,
        })
    }

    /// 句首词候选：从输入开头起、但没有用完整个输入的词。
    ///
    /// candidate.consumed 先存「用掉的字母数」，由调用方换算成字节。
    fn prefix_candidates_with_graphs(
        &self,
        graphs: &mut QueryGraphs,
        completion: bool,
    ) -> Result<Vec<Candidate>> {
        if graphs.parsed.len() < 2 {
            return Ok(Vec::new());
        }
        let alt_abbrev;
        let graph: &SyllableGraph = if graphs.full.has_exact_path() || !self.config.jianpin_fallback
        {
            &graphs.full
        } else if completion {
            graphs.abbrev_or_full()
        } else {
            let completion_explains = SyllableGraph::build(
                &graphs.parsed,
                GraphOptions {
                    mode: GraphMode::Full,
                    allow_erhua: true,
                    typo: false,
                    completion: true,
                },
            )
            .has_path_without_typo();
            alt_abbrev = abbrev_graph(&graphs.parsed, completion_explains);
            alt_abbrev.as_ref().unwrap_or(&graphs.full)
        };
        let fuzzy_view;
        let lexicon: &dyn Lexicon = if self.config.fuzzy {
            fuzzy_view = FuzzyLexicon::new(
                self.lexicon.as_ref(),
                self.config.fuzzy_groups,
                self.config.fuzzy_penalty,
            );
            &fuzzy_view
        } else {
            self.lexicon.as_ref()
        };
        let words = crate::beam::first_words(
            graph,
            lexicon,
            &self.config.beam,
            self.config.prefix_candidates,
        );
        Ok(words
            .into_iter()
            .map(|(word, cost)| Candidate {
                text: word.text.clone(),
                pinyin: word.pinyin.clone(),
                score: -cost,
                features: Feature {
                    typo_count: word.typos as f32,
                    typo: if word.typos > 0 { 1.0 } else { 0.0 },
                    ..Feature::default()
                },
                consumed: word.end,
                words: vec![CandidateWord {
                    text: word.text,
                    pinyin: word.pinyin,
                    freq: word.freq,
                    known: true,
                }],
            })
            .collect())
    }

    /// 翻页用的长尾：前面几页之后，把输入能对上的词全补上，直到 `max_candidates`。
    ///
    /// 顺序：整个输入的同音词（按词频）→ 句首词（长的在前）→ 第一个音节的常用单字 →
    /// 换一种切法才对得上的词（houxuanci 的「后续」）→ 第一个音节的生僻字 →
    /// 换一种切法才对得上的单字。前面已经有的不重复；排第一的结果没纠错时不补纠错出来的词。
    ///
    /// 输入框里显示的切法（ling'lian'jie）是用户看着打的那一种：整句不对时接下来多半是
    /// 按这个切法一个字一个字选，所以它的常用字排在换切法的词（ling li | an jie 的「凌厉」）
    /// 前面，换切法的单字放到最后。
    fn append_more_candidates(
        &self,
        raw: &str,
        display: &str,
        normalized: &str,
        graphs: &mut QueryGraphs,
        result: &mut Vec<Candidate>,
    ) -> Result<()> {
        let max = self.config.max_candidates.max(1);
        if graphs.parsed.is_empty() {
            return Ok(());
        }
        let graph: &SyllableGraph = if graphs.full.has_exact_path() || !self.config.jianpin_fallback
        {
            &graphs.full
        } else {
            graphs.abbrev_or_full()
        };
        let fuzzy_view;
        let lexicon: &dyn Lexicon = if self.config.fuzzy {
            fuzzy_view = FuzzyLexicon::new(
                self.lexicon.as_ref(),
                self.config.fuzzy_groups,
                self.config.fuzzy_penalty,
            );
            &fuzzy_view
        } else {
            self.lexicon.as_ref()
        };
        let words = crate::beam::all_first_words(graph, lexicon, &self.config.beam, max);
        if words.is_empty() {
            return Ok(());
        }
        let total = graph.len();
        let exact_top = result
            .iter()
            .find(|c| !is_raw_candidate(c))
            .map(|c| c.features.typo_count == 0.0)
            .unwrap_or(false);
        let to_candidate = |word: BeamWord, cost: f64| Candidate {
            text: word.text.clone(),
            pinyin: word.pinyin.clone(),
            score: -cost,
            features: Feature {
                typo_count: word.typos as f32,
                typo: if word.typos > 0 { 1.0 } else { 0.0 },
                ..Feature::default()
            },
            consumed: word.end,
            words: vec![CandidateWord {
                text: word.text,
                pinyin: word.pinyin,
                freq: word.freq,
                known: true,
            }],
        };
        let mut whole = Vec::new();
        let mut homophones = Vec::new();
        let mut heads = Vec::new();
        for (word, cost) in words {
            if exact_top && word.typos > 0 {
                continue;
            }
            if word.end >= total {
                // 打全了、整个输入正好是词库里的一个词（两个音节以上）：同音词
                let exact = word.typos == 0
                    && word.completion == 0
                    && word.abbrev == 0
                    && !word.jianpin
                    && word.syllable_count >= 2;
                if exact && exact_top {
                    homophones.push(to_candidate(word, cost));
                } else {
                    whole.push(to_candidate(word, cost));
                }
            } else if word.completion == 0 {
                heads.push(to_candidate(word, cost));
            }
        }
        // 句首词只留在音节边界上的（不把一个音节拆开）
        let mut other_splits = prefix_on_syllable_boundaries(result, normalized, &mut heads);
        if self.config.shuangpin {
            // 双拼的音节边界由键对定死（ie | il 就是 che | chuang），不能换一种切法：
            // 换切法的「撤出」[che chu] 只用掉 ie 两个键，选了它会多上屏一个字
            other_splits.clear();
        }
        let leading = raw.len() - raw.trim_start().len();
        let mut seen: HashMap<String, ()> = result.iter().map(|c| (c.text.clone(), ())).collect();
        let converter = if self.config.traditional {
            self.converter.read().ok()
        } else {
            None
        };
        // 同音词全部排在句首词和单字前面，接在束搜索给出的整词后面。束搜索只留分数最高的
        // 十来条，名额常被纠错、补全出来的高频词占掉（tongde 的「用的、听得、功德」），
        // 词库里打全了就对得上的词（通的、大创、超梦）反而掉到单字后面，只能一个字一个字选。
        // 两个音节的同音词最多三十来个（按使用频率算 90% 的输入不超过 8 个），不会把单字挤得太远。
        // 原始串/英文候选先拿出来，插完再放回原来的位置（英文词排第 6 的还排第 6）
        let mut raws: Vec<(usize, Candidate)> = Vec::new();
        let mut i = 0;
        while i < result.len() {
            if is_raw_candidate(&result[i]) {
                raws.push((i + raws.len(), result.remove(i)));
            } else {
                i += 1;
            }
        }
        let mut at = result
            .iter()
            .rposition(|c| c.consumed >= raw.len() && c.features.typo_count == 0.0)
            .map_or(0, |i| i + 1);
        // 三个音节以上的同音词还要排在读音一样、几个词拼出来的整句前面（qidongqi：启动器 在 启动 | 其
        // 前面），和 protect_exact_input 对束搜索结果做的一样；用户选过的整句不动。
        // 有音节更少、够常用的整词时（jieran 的「截然」），换切法才对得上的长词（己二胺）不往前提
        let fewest = postprocess::fewest_exact_syllables(result)
            .into_iter()
            .chain(
                homophones
                    .iter()
                    .filter(|c| c.words[0].freq >= EXACT_PROTECT_MIN_FREQ)
                    .map(|c| c.pinyin.split_whitespace().count()),
            )
            .min();
        for mut candidate in homophones {
            let syllables = candidate.pinyin.split_whitespace().count();
            let long = syllables >= EXACT_LONG_SYLLABLES
                && candidate.words[0].freq >= EXACT_LONG_MIN_FREQ
                && fewest.is_none_or(|n| syllables <= n);
            if let Some(conv) = converter.as_ref().filter(|c| !c.is_empty()) {
                candidate.text = conv.convert(&candidate.text);
            }
            if seen.insert(candidate.text.clone(), ()).is_some() {
                continue;
            }
            candidate.consumed = raw.len();
            let stitched = result[..at].iter().position(|c| {
                long && c.consumed >= raw.len()
                    && c.words.len() >= 2
                    && c.features.history_use_count == 0.0
                    && postprocess::same_syllables(c, &candidate)
            });
            // 打全了、够常用的整词不排在补全出来的候选后面（和 protect_exact_input 对束搜索结果做的一样）：
            // 束搜索的名额被补全的词占满时（qingkuan：情况、请况、轻狂……），「请款」只能从这里补进来，
            // 以前插在全部补全候选后面
            let before_completion = (candidate.words[0].freq >= EXACT_PROTECT_MIN_FREQ)
                .then(|| {
                    result[..at].iter().position(|c| {
                        c.consumed >= raw.len()
                            && c.features.prefix_completion > 0.0
                            && c.features.history_use_count == 0.0
                    })
                })
                .flatten();
            let place = match (stitched, before_completion) {
                (Some(a), Some(b)) => a.min(b),
                (a, b) => a.or(b).unwrap_or(at),
            };
            result.insert(place, candidate);
            at += 1;
        }
        for (i, c) in raws {
            let i = i.min(result.len());
            result.insert(i, c);
        }
        // 超出上限时从后面去掉（原始串/英文候选不动）
        while result.len() > max {
            match result.iter().rposition(|c| !is_raw_candidate(c)) {
                Some(i) if result.len() > 1 => {
                    result.remove(i);
                }
                _ => break,
            }
        }
        // 长尾按 TailTier 分层排：层与层之间按层，同一层里保持束搜索给的顺序
        let single = |c: &Candidate| c.text.chars().count() == 1;
        let mut tail: Vec<(TailTier, Candidate)> =
            whole.into_iter().map(|c| (TailTier::Whole, c)).collect();
        for c in heads {
            let tier = match (single(&c), is_rare_char(&c)) {
                (false, _) => TailTier::HeadWord,
                (true, false) => TailTier::HeadChar,
                (true, true) => TailTier::RareChar,
            };
            tail.push((tier, c));
        }
        for c in other_splits {
            let tier = if single(&c) {
                TailTier::OtherSplitChar
            } else {
                TailTier::OtherSplitWord
            };
            tail.push((tier, c));
        }
        tail.sort_by_key(|(tier, _)| *tier); // 稳定排序：同一层里的先后不变
        for (_, mut candidate) in tail {
            if result.len() >= max {
                break;
            }
            if let Some(conv) = converter.as_ref().filter(|c| !c.is_empty()) {
                candidate.text = conv.convert(&candidate.text);
            }
            if seen.insert(candidate.text.clone(), ()).is_some() {
                continue;
            }
            candidate.consumed = if candidate.consumed >= total {
                raw.len()
            } else {
                leading + letters_to_bytes(display, candidate.consumed)
            };
            result.push(candidate);
        }
        for i in 1..result.len() {
            if result[i].score >= result[i - 1].score {
                result[i].score = result[i - 1].score - 1e-3;
            }
        }
        Ok(())
    }

    /// 全拼下输入能否不靠纠错、补全切成完整音节。
    fn is_plain_pinyin(&self, display: &str) -> bool {
        if self.config.shuangpin {
            return false;
        }
        let Ok(parsed) = parse(&display.to_ascii_lowercase()) else {
            return false;
        };
        SyllableGraph::build(
            &parsed,
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: true,
                typo: false,
                completion: false,
            },
        )
        .has_complete_path()
    }

    /// 英文/未登录输入：保证原始输入本身可以作为候选上屏。
    ///
    /// 放在第几位：
    /// - 拼音完整、没纠错的中文排前面，原始串垫底（she -> 社 设 ……）；
    /// - 输入是已知英文词，而中文要靠纠错才凑得出来：英文排第一
    ///   （hello、github、python 不该被改成乱码中文）；中文只差最后一个音节没打完
    ///   （bug、diy）时排第二；拼音本身就完整（she、long）时排第六；
    /// - 不认识的串：中文全是未登录兜底时排第一，中文纠了 2 处以上排第二，其余垫底。
    ///
    /// 原始串一定留在列表里，不会被截断挤掉。
    fn append_raw_candidate(
        &self,
        display: &str,
        known_plain_pinyin: Option<bool>,
        candidates: &mut Vec<Candidate>,
    ) {
        if !self.config.english_candidate || display.is_empty() || display.len() > 32 {
            return;
        }
        if !display.bytes().any(|b| b.is_ascii_alphabetic()) {
            return;
        }
        // 全小写输入且词表里有标准写法时用标准写法（github -> GitHub）
        let english = self
            .english
            .read()
            .ok()
            .and_then(|m| m.get(&display.to_ascii_lowercase()).cloned());
        let text = match &english {
            Some(word) if display.bytes().all(|b| !b.is_ascii_uppercase()) => word.clone(),
            _ => display.to_string(),
        };
        if candidates
            .iter()
            .any(|c| c.text.eq_ignore_ascii_case(&text))
        {
            return;
        }
        // 输入本身是不是一串完整的拼音（she、me、long），或者已经有不靠纠错和
        // 补全的完整中文候选（双拼下只能看后者）
        // 全拼混简拼（he l l o -> 合理了哦）是硬凑出来的，不算
        let exact = known_plain_pinyin.unwrap_or_else(|| self.is_plain_pinyin(display))
            || candidates.iter().any(|c| {
                c.features.coverage_score >= 1.0
                    && c.features.typo_count == 0.0
                    && c.features.prefix_completion == 0.0
                    && !c.words.iter().any(|w| !w.known)
                    && !is_mixed_jianpin(c)
            });
        // 第一个中文候选在中间就有只打了声母的音节（hello -> he l l o）：
        // 不像是还在打拼音，英文排第一
        let inner_abbrev = candidates
            .first()
            .is_some_and(|c| is_mixed_jianpin(c) && abbrev_before_last(c));
        // 打了大写（Hello）却只能凑成混简拼（he l l o -> 合理了哦）：要的是原样上屏
        let literal = display.bytes().any(|b| b.is_ascii_uppercase())
            && candidates.first().is_some_and(is_mixed_jianpin);
        let top_typos = candidates
            .first()
            .map(|c| c.features.typo_count)
            .unwrap_or(0.0);
        let has_known_word = candidates
            .first()
            .map(|c| c.words.iter().any(|w| w.known))
            .unwrap_or(false);
        // 第一名是几个词凑的整句（ok -> 哦 | 可）：不是「一个词还没打完」
        let top_sentence = candidates.first().is_some_and(is_sentence);
        let position = if english.is_some() {
            if exact {
                // 本身就是拼音的英文词（fan、long、she）：前 5 个留给中文
                Some(5)
            } else if top_typos == 0.0 && has_known_word && !inner_abbrev && !top_sentence {
                // 中文只是最后一个音节没打完（bug -> 不过、diy -> 第一），
                // 用户多半还在打拼音，英文排第二
                Some(1)
            } else {
                Some(0)
            }
        } else if exact {
            // 拼音完整的中文，原始拼音串没必要出现
            return;
        } else if !has_known_word || literal {
            Some(0)
        } else if top_typos >= 2.0 {
            Some(1)
        } else {
            None
        };
        let max = self.config.max_candidates.max(1);
        let at = position.unwrap_or(candidates.len()).min(candidates.len());
        // 分数夹在前后两个候选之间，后面无论怎么重新排序（繁体转换会重排）位置都不变
        let score = match (
            at.checked_sub(1).and_then(|i| candidates.get(i)),
            candidates.get(at),
        ) {
            (None, None) => -1.0,
            (None, Some(next)) => next.score + 1.0,
            (Some(prev), None) => prev.score - 1.0,
            (Some(prev), Some(next)) => (prev.score + next.score) / 2.0,
        };
        let raw = Candidate {
            text,
            pinyin: display.to_ascii_lowercase(),
            score,
            features: Feature::default(),
            words: vec![CandidateWord {
                text: display.to_string(),
                pinyin: String::new(),
                freq: 0.0,
                known: english.is_some(),
            }],
            consumed: display.len(),
        };
        candidates.insert(at, raw);
        if candidates.len() > max {
            // 截掉的是原始串以外的最后一个
            let drop = if at == candidates.len() - 1 {
                candidates.len() - 2
            } else {
                candidates.len() - 1
            };
            candidates.remove(drop);
        }
    }

    /// 单条全拼输入的完整查询（精确 + 可选模糊音）。
    ///
    /// 模糊音视图里精确读音和模糊读音都有（模糊词扣 `fuzzy_penalty`），一次搜索就够了，
    /// 两种读音的词按各自的分数排在一起。
    fn query_plain(
        &self,
        normalized: &str,
        completion: bool,
        at_ms: u64,
    ) -> Result<Vec<Candidate>> {
        self.run_query_with_graphs(normalized, at_ms, self.config.fuzzy, completion)
            .map(|(found, _)| found)
    }

    /// 跑一次查询并返回本次已构建的音节图供句首词、长尾复用；fuzzy=true 时精确与模糊音一起搜。
    ///
    /// 末音节补全（zhongg -> 中国、zhonggu -> 中国）和纠错都做成了音节图里的边，
    /// 一次搜索就能同时给出精确、补全、纠错三类候选。
    fn run_query_with_graphs(
        &self,
        normalized: &str,
        at_ms: u64,
        fuzzy: bool,
        completion: bool,
    ) -> Result<(Vec<Candidate>, Option<QueryGraphs>)> {
        let parsed = parse(normalized)?;
        if parsed.is_empty() {
            return Ok((Vec::new(), None));
        }
        let typo = self.config.typo_correction && !self.config.shuangpin;
        let full = SyllableGraph::build(
            &parsed,
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: true,
                typo,
                completion,
            },
        );
        let mut graphs = QueryGraphs {
            parsed,
            full,
            abbrev: None,
            abbrev_computed: false,
        };
        // 不靠补全、纠错就能完整解析：直接用全拼。
        // 但能切成音节不等于词库里有词：hm、hng 这类叹词音节词库不收，以前只给出原样的 hm，
        // 打 hm（后面、好吗）一个中文候选都没有。一个认识的词都凑不出来就接着试简拼。
        if graphs.full.has_exact_path() {
            let mut found = self.query_once(&graphs.full, at_ms, fuzzy)?;
            self.keep_exact_syllable(&graphs.full, &mut found, at_ms, fuzzy)?;
            if !fuzzy && self.config.fuzzy_fallback && !self.config.shuangpin {
                self.fuzzy_fallback(&graphs.full, &mut found);
            }
            let any_known = found
                .iter()
                .any(|c| !c.words.is_empty() && c.words.iter().all(|w| w.known));
            if !self.config.jianpin_fallback || any_known {
                return Ok((found, Some(graphs)));
            }
        }
        // 否则简拼（zg、jzm）、全拼混简拼（kyi、yongzwen）与全拼补全/纠错都试，按分数合并
        let mut merged: Vec<Candidate> = Vec::new();
        if self.config.jianpin_fallback {
            if let Some(jianpin) = graphs.ensure_abbrev() {
                let mut found = self.query_once(jianpin, at_ms, fuzzy)?;
                if jianpin.mode() == GraphMode::Mixed {
                    // 混简拼里拿声母、单个字母兜底凑出来的（h e l l o -> "hello"）没有意义
                    found.retain(|c| c.words.iter().all(|w| w.known));
                }
                merged.extend(found);
            }
        }
        if graphs.full.has_complete_path() {
            merged.extend(self.query_once(&graphs.full, at_ms, fuzzy)?);
        }
        let mut result = dedupe_by_text(merged);
        result.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });
        result.truncate(self.config.max_candidates.max(1));
        Ok((result, Some(graphs)))
    }

    /// 输入正好是一个完整音节，但束搜索的名额全被补全出来的字占了、本音节的字一个也没留下时
    /// （lia：lian、liang、liao 的字几百个，「俩」只有词频 99，以前排第 60 个；dia 的「嗲」也是），
    /// 只按这个音节（不补全、不纠错）再搜一遍，把本音节不是生僻字的字补进来，
    /// 再照 [`exact_syllable_first`] 排在补全出来的字前面（和 den 的「扽」、nou 的「耨」一样）。
    ///
    /// 束搜索里已经有本音节的字时什么都不做，多花的只是很少见的这一种输入上的一次单音节搜索。
    fn keep_exact_syllable(
        &self,
        graph: &SyllableGraph,
        found: &mut Vec<Candidate>,
        at_ms: u64,
        fuzzy: bool,
    ) -> Result<()> {
        let n = graph.len();
        let one_syllable = graph.edges_from(0).iter().any(|e| {
            e.end == n
                && !e.typo
                && e.completion == 0
                && matches!(e.kind, EdgeKind::Full { erhua: false, .. })
        });
        let exact_char = |c: &Candidate| {
            c.features.typo_count == 0.0
                && c.features.prefix_completion == 0.0
                && c.words.len() == 1
                && c.words[0].known
                && !c.pinyin.contains(' ')
        };
        if !one_syllable || found.iter().any(exact_char) {
            return Ok(());
        }
        let exact = SyllableGraph::build(
            graph.input(),
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: false,
                typo: false,
                completion: false,
            },
        );
        let mut extra: Vec<Candidate> = self
            .query_once(&exact, at_ms, fuzzy)?
            .into_iter()
            .filter(|c| exact_char(c) && !is_rare_char(c))
            .filter(|c| !found.iter().any(|f| f.text == c.text))
            .collect();
        if extra.is_empty() {
            return Ok(());
        }
        // 放在最前面，分数抬到刚好高过原来的第一名：原来那些候选之间的分差不动
        // （compose_candidates 按分差判断硬凑的整句）；不再整体走 exact_syllable_first，
        // 它会把换切法凑出来的整句（li | a 的「理啊」）也当成本音节的提到前面
        if let Some(top) = found.first().map(|c| c.score) {
            let k = extra.len();
            for (i, c) in extra.iter_mut().enumerate() {
                c.score = top + 1e-3 * (k - i) as f64;
            }
        }
        found.splice(0..0, extra);
        found.truncate(self.config.max_candidates.max(1));
        Ok(())
    }

    /// 模糊音关着时的兜底：精确读音的第一名偏弱（几个词硬凑的、纠错或补全出来的），
    /// 而输入按模糊音读是个常用词（yingai -> 应该、shengme -> 什么、zidao -> 知道、
    /// penyou -> 朋友）时，把这个词（最多两个）加进候选，比第一名高出
    /// [`FUZZY_FALLBACK_LEAD`] 才加。
    ///
    /// 只查 2–4 个音节的精确切分，每种切分一次模糊查表，不再跑一遍束搜索。
    fn fuzzy_fallback(&self, graph: &SyllableGraph, found: &mut Vec<Candidate>) {
        let weak = found.first().is_none_or(|c| {
            c.words.len() >= 2
                || c.features.typo_count > 0.0
                || c.features.prefix_completion > 0.0
                || c.words.iter().any(|w| !w.known)
        });
        let syllables = found
            .first()
            .map_or(0, |c| c.pinyin.split_whitespace().count());
        if !weak || !(2..=4).contains(&syllables) {
            return;
        }
        let top = found.first().map_or(f64::NEG_INFINITY, |c| c.score);
        let view = FuzzyLexicon::new(
            self.lexicon.as_ref(),
            self.config.fuzzy_groups,
            self.config.fuzzy_penalty,
        );
        // 接着前文打时第一个词不在句首，和精确候选一样不加句首分
        let mid_sentence = !self.context().trim().is_empty();
        let mut segmentations = Vec::new();
        exact_segmentations(graph, 0, 4, &mut Vec::new(), &mut segmentations);
        let mut extra: Vec<Candidate> = Vec::new();
        for segmentation in segmentations.iter().filter(|s| (2..=4).contains(&s.len())) {
            let query: Vec<SyllableQuery> = segmentation.iter().map(|e| e.query()).collect();
            let exact = self.lexicon.lookup_common(&query);
            let pinyin = query
                .iter()
                .map(|q| q.display())
                .collect::<Vec<_>>()
                .join(" ");
            for entry in view.lookup_common(&query) {
                // 精确读音也有这个词、而且更常用：不是靠模糊音才有的
                if exact
                    .iter()
                    .any(|e| e.word == entry.word && e.freq >= entry.freq)
                {
                    continue;
                }
                if found.iter().chain(&extra).any(|c| c.text == entry.word) {
                    continue;
                }
                let lm = if mid_sentence {
                    0.0
                } else {
                    self.lm.score(None, &entry.word)
                };
                let feature = Feature {
                    coverage_score: 1.0,
                    lm_score_with_previous_txt: lm as f32,
                    fuzzy: true,
                    ..Feature::default()
                };
                let score = -view.cost(&entry)
                    + self.config.beam.lm_weight * lm
                    + self.ranker.score(&feature) as f64;
                if score < top + FUZZY_FALLBACK_LEAD {
                    continue;
                }
                extra.push(Candidate {
                    text: entry.word.clone(),
                    pinyin: pinyin.clone(),
                    score,
                    features: feature,
                    words: vec![CandidateWord {
                        text: entry.word.clone(),
                        pinyin: pinyin.clone(),
                        freq: entry.freq,
                        known: true,
                    }],
                    consumed: 0,
                });
            }
        }
        if extra.is_empty() {
            return;
        }
        extra.sort_by(|a, b| b.score.total_cmp(&a.score));
        extra.truncate(2);
        found.extend(extra);
        found.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });
        found.truncate(self.config.max_candidates.max(1));
    }

    fn query_once(&self, graph: &SyllableGraph, at_ms: u64, fuzzy: bool) -> Result<Vec<Candidate>> {
        // fuzzy 时用包装视图：精确读音之外再加上模糊音读音的词。
        let fuzzy_view;
        let lexicon: &dyn Lexicon = if fuzzy {
            fuzzy_view = FuzzyLexicon::new(
                self.lexicon.as_ref(),
                self.config.fuzzy_groups,
                self.config.fuzzy_penalty,
            );
            &fuzzy_view
        } else {
            self.lexicon.as_ref()
        };
        let start = self.start_word();
        let pairs = self
            .pairs
            .read()
            .map_err(|_| anyhow::anyhow!("pairs lock poisoned"))?;
        // 接着前文打：第一个词不在句首，不加句首分（上文搭配由排序特征 context_bigram_score 管）
        let mid_sentence = !self.context().trim().is_empty();
        let lm = LearnedLm {
            base: self.lm.as_ref(),
            pairs: &pairs,
            start: start.as_deref(),
            at_ms,
            mid_sentence,
        };
        let mut paths = beam_search(graph, lexicon, &lm, &self.config.beam);
        drop(pairs);
        if paths.is_empty() {
            return Ok(Vec::new());
        }

        // 有完整覆盖路径时只保留完整覆盖，避免 西an / xi安 这类半拼音候选。
        // 否则退而求其次，保留有部分词典命中的路径；全未登录时保留兜底路径。
        if paths.iter().any(|p| p.coverage >= 1.0) {
            paths.retain(|p| p.coverage >= 1.0);
        } else if paths.iter().any(|p| p.coverage > 0.0) {
            paths.retain(|p| p.coverage > 0.0);
        }

        let best_score = paths
            .iter()
            .map(|p| p.score)
            .fold(f64::NEG_INFINITY, f64::max);

        let as_typed: Vec<Option<usize>> = paths.iter().map(typed_reading_typos).collect();
        let nnlm = self.nnlm_scores(&paths, &as_typed);
        let mut candidates: Vec<Candidate> = paths
            .into_iter()
            .zip(nnlm)
            .map(|(path, nnlm)| self.make_candidate(path, best_score, at_ms, nnlm))
            .collect();
        typed_reading_first(&mut candidates, &as_typed);

        let mut deduped = dedupe_by_text(candidates);
        deduped.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });
        let mut deduped = postprocess::exact_syllable_first(deduped);
        deduped.truncate(self.config.max_candidates.max(1));
        Ok(deduped)
    }

    /// 每条路径的神经语言模型特征：log P(整句 | 光标前的文本) 减去这批里最好的那条，≤ 0。
    ///
    /// 只算束搜索分数最高的 `nnlm_rerank` 条（模型一步约 1 ms，同一前缀会缓存）；
    /// 其余的给比算过的最差那条还低一点的值。没有模型时全是 0。
    ///
    /// 「最好的那条」只在纠错最少的「照着打的字母读」的路径里挑（`typed`，见 [`typed_reading_typos`]）：
    /// 接着「我本地」打 `cehao`，模型觉得「的好」比「测好」顺得多，拿「的好」当基准的话，
    /// 「测好」这些没纠错的整句全被扣掉十几分，反倒输给没让模型打分的生僻词。
    /// 比基准还顺的纠错路径记 0，不加分。
    fn nnlm_scores(&self, paths: &[BeamPath], typed: &[Option<usize>]) -> Vec<f32> {
        let mut out = vec![0.0f32; paths.len()];
        let limit = self.config.nnlm_rerank;
        if limit == 0 || paths.len() < 2 {
            return out;
        }
        let Some(model) = self.nnlm.read().ok().and_then(|m| m.clone()) else {
            return out;
        };
        let mut order: Vec<usize> = (0..paths.len()).collect();
        order.sort_by(|&a, &b| paths[b].score.total_cmp(&paths[a].score));
        // 没有上文时只给长输入重排：单独一个词（kexue、jieran）时字级模型只会比较「哪串字常见」，
        // 盖过词库对整词的判断；几个词连起来顺不顺才是它擅长的。见 NNLM_MIN_SYLLABLES
        let syllables: usize = paths[order[0]]
            .words
            .iter()
            .map(|w| w.pinyin.split_whitespace().count())
            .sum();
        if syllables < NNLM_MIN_SYLLABLES && self.context().trim().is_empty() {
            return out;
        }
        // 长输入里一半以上的音节是只打了声母、纠错出来或词库不认识的（sdsjdsdsd、asdfghjkl 这类乱按）：
        // 束搜索的整句是硬凑的，字级模型挑哪串更顺也没有意义，每键却要多算几十个字（#227）。
        // 短输入（带上文时也会重排）照算，代价小
        if syllables >= NNLM_MIN_SYLLABLES && weak_syllables(&paths[order[0]]) * 2 > syllables {
            return out;
        }
        let picked = nnlm_picks(paths, &order, limit);
        let context = model.context_tokens(&self.context());
        let texts: Vec<&str> = picked.iter().map(|&i| paths[i].text.as_str()).collect();
        let scored: Vec<(usize, f64)> = picked
            .iter()
            .copied()
            .zip(model.score_many(&context, &texts))
            .collect();
        let max_of = |it: &mut dyn Iterator<Item = f64>| it.fold(f64::NEG_INFINITY, f64::max);
        let fewest = typed.iter().flatten().copied().min();
        let typed_best = max_of(
            &mut scored
                .iter()
                .filter(|s| fewest.is_some() && typed.get(s.0).copied().flatten() == fewest)
                .map(|s| s.1),
        );
        let best = if typed_best.is_finite() {
            typed_best
        } else {
            max_of(&mut scored.iter().map(|s| s.1))
        };
        let worst = scored.iter().map(|s| s.1).fold(f64::INFINITY, f64::min);
        for &(i, s) in &scored {
            out[i] = (s - best).clamp(-NNLM_FLOOR, 0.0) as f32;
        }
        let rest = ((worst - best) - 2.0).max(-NNLM_FLOOR) as f32;
        for &i in order.iter().skip(picked.len()) {
            out[i] = rest;
        }
        out
    }

    /// 词级语言模型下，光标前的文字接这个词的分数（上文排序特征）。
    ///
    /// 上文末尾 1–4 个字里，模型认识的每个后缀都当一次前一个词，取最高分。以前只试「整段上文」
    /// 和「最后一个字」：整段上文模型不认识时得 0，反倒把负分抹平了（「今天我」碰巧正常、「我」不正常）。
    ///
    /// 「后缀 + 这个词」本身是模型里的一个词时（我 + 要 = 我要、不 + 知道 = 不知道），
    /// 语料分词时它们被并成了一个词，这个搭配从没被计过数，模型给的是「没见过」的负分，
    /// 还不如偶然见过几次的「我腰」「我悔」。这时按见过的常用搭配算，至少给 [`MERGED_PAIR_SCORE`]。
    fn word_lm_context_score(&self, context: &str, word: &str) -> f32 {
        let chars: Vec<char> = context.chars().collect();
        let merged_floor = MERGED_PAIR_SCORE;
        let mut best: Option<f64> = None;
        for n in 1..=chars.len().min(4) {
            let prev: String = chars[chars.len() - n..].iter().collect();
            if self.lm.knows_word(&prev) == Some(true) {
                let s = self.lm.score(Some(&prev), word);
                best = Some(best.map_or(s, |b| b.max(s)));
            }
            if self.lm.knows_word(&format!("{prev}{word}")) == Some(true) {
                best = Some(best.map_or(merged_floor, |b| b.max(merged_floor)));
            }
        }
        best.unwrap_or(0.0) as f32
    }

    fn make_candidate(&self, path: BeamPath, best_score: f64, at_ms: u64, nnlm: f32) -> Candidate {
        let mut feature = self.make_feature(&path, best_score, at_ms);
        feature.head_word_nnlm = nnlm;
        let rank_score = self.ranker.score(&feature) as f64;
        // 单个音节打全时只有一个字：句首 LM 分反映的是语料里谁常出现在句首，
        // 没有上下文时不该压过字频（否则 he 会先出「何」）。
        // 只减基础模型的句首分：path.lm_score 里还有用户学过的搭配加成，学过的字要照样靠前。
        let single_word = path.words.len() == 1 && path.words[0].syllable_count == 1;
        // 接着前文打时句首分本来就没加（见 run_query 的 mid_sentence），不用再减
        let mid_sentence = !self.context().trim().is_empty();
        let score = if single_word && !mid_sentence {
            let start = self.lm.score(None, &path.words[0].text);
            path.score - self.config.beam.lm_weight * start + rank_score
        } else {
            path.score + rank_score
        };
        Candidate {
            text: path.text,
            pinyin: path.pinyin,
            score,
            features: feature,
            words: path
                .words
                .into_iter()
                .map(|w| CandidateWord {
                    text: w.text,
                    pinyin: w.pinyin,
                    freq: w.freq,
                    known: w.known,
                })
                .collect(),
            consumed: 0,
        }
    }

    fn make_feature(&self, path: &BeamPath, best_score: f64, at_ms: u64) -> Feature {
        // 历史：整句命中与末词命中都算。
        //
        // 排序用热度（30 天半衰期衰减后的次数，取 ln(1+热度)），见 [`learn`]。
        // 末词只算多字词，而且算一半：选过「种地」，「我想种地」也该靠前；
        // 选过「你」不能把所有以「你」结尾的整句都抬上来。
        let (history_hot_val, picked, history_count, history_time_diff) = self
            .history
            .read()
            .ok()
            .map(|history| {
                let exact_entry = history.get(&path.text).copied();
                let tail_word = path.words.last();
                let tail_entry = tail_word.and_then(|w| history.get(&w.text)).copied();

                let exact_heat = exact_entry
                    .map(|e| crate::learn::decayed(e, at_ms))
                    .unwrap_or(0.0);
                let tail_heat = tail_entry
                    .filter(|_| {
                        path.words.len() >= 2
                            && tail_word.is_some_and(|w| w.text.chars().count() >= 2)
                    })
                    .map(|e| crate::learn::decayed(e, at_ms))
                    .unwrap_or(0.0);
                let hot_val = (1.0 + exact_heat + 0.5 * tail_heat).ln() as f32;

                let merged = match (exact_entry, tail_entry) {
                    (Some(a), Some(b)) if b.count > a.count => b,
                    (Some(a), _) => a,
                    (None, Some(b)) => b,
                    (None, None) => HistoryEntry {
                        count: 0.0,
                        last_used_ms: at_ms,
                    },
                };
                let seconds = at_ms.saturating_sub(merged.last_used_ms) as f64 / 1000.0;
                (
                    hot_val,
                    exact_heat as f32,
                    merged.count as f32,
                    (1.0 + seconds).ln() as f32,
                )
            })
            .unwrap_or((0.0, 0.0, 0.0, 0.0));

        // 上下文：用候选首词去查二元分。
        //
        // 取键要同时试「上一个词」和「上一个字」：词级 LM 用前者，
        // 字级 LM（例如从语料统计的字二元）用后者。中文上下文通常没有空格，
        // 只取 split_whitespace().last() 会把整段文本当成一个词，查不到任何 bigram。
        let (with_context, context_bigram_score) = self
            .context
            .read()
            .map(|context| {
                let context = context.trim();
                let Some(candidate) = path.words.first() else {
                    return (0.0, 0.0);
                };
                if context.is_empty() {
                    return (0.0, 0.0);
                }
                if self.lm.knows_word(&candidate.text).is_some() {
                    return (1.0, self.word_lm_context_score(context, &candidate.text));
                }
                let mut best: Option<f32> = None;
                let mut consider = |prev: &str| {
                    if prev.is_empty() {
                        return;
                    }
                    let score = self.lm.score(Some(prev), &candidate.text) as f32;
                    best = Some(best.map_or(score, |b: f32| b.max(score)));
                };
                if let Some(word) = context.split_whitespace().last() {
                    consider(word);
                }
                let mut buf = [0u8; 4];
                if let Some(ch) = context.chars().last() {
                    consider(ch.encode_utf8(&mut buf));
                }
                (1.0, best.unwrap_or(0.0))
            })
            .unwrap_or((0.0, 0.0));

        Feature {
            kind: if path.words.len() <= 1 { 0.0 } else { 1.0 },
            prob: (path.score - best_score).exp().clamp(0.0, 1.0) as f32,
            coverage_score: path.coverage,
            lm_score_with_previous_txt: path.lm_score as f32,
            full_jianpin: if path.jianpin { 1.0 } else { 0.0 },
            ltr_valid: if self.ranker.has_ltr() { 1.0 } else { 0.0 },
            history_count,
            // 这个候选本身（整个文本）被选过的热度，不含末词命中
            history_use_count: picked,
            history_time_diff,
            history_hot_val,
            with_context,
            context_bigram_score,
            typo_count: path.typos as f32,
            prefix_completion: (path.completion as f32).min(3.0),
            typo: if path.typos > 0 { 1.0 } else { 0.0 },
            // 用户词等特征还没有数据源，保持 0；NNLM 在 make_candidate 里填。
            ..Feature::default()
        }
    }
}

/// 第 k 个字母之后在原始串里的字节位置（跳过紧随其后的隔音符）。
pub(crate) fn letters_to_bytes(raw: &str, letters: usize) -> usize {
    let bytes = raw.as_bytes();
    let mut seen = 0usize;
    let mut idx = 0usize;
    while idx < bytes.len() && seen < letters {
        if bytes[idx].is_ascii_alphabetic() {
            seen += 1;
        }
        idx += 1;
    }
    while idx < bytes.len() && bytes[idx] == b'\'' {
        idx += 1;
    }
    idx
}

/// 没有上文时，输入至少这么多个音节才用字级神经语言模型重排（有上文时都用）。
/// scripts/eval.sh 实测（ArchType 自己的 nnlm.bin，权重 0.5）：门槛 0 时日常整句 +2.2、上文 +4.9，
/// 但常用词 -3.5、简拼 -6.7、截断 -8.7；门槛 4 时冷门词还掉 1.6；门槛 5 时单独打词的各组和不带模型时一样，
/// 日常整句 90.6% -> 94.2%、上文 89.1% -> 94.0%。
const NNLM_MIN_SYLLABLES: usize = 5;
/// 神经语言模型特征最低到多少（自然对数），免得一条特别离谱的把分数拉得太开。
const NNLM_FLOOR: f64 = 20.0;
/// 一次重排最多让神经语言模型算多少个字（几条路径按公共前缀合并后数），给每键的开销定个上限（约 0.1 ms 一个字）。
/// 实测日常整句逐键打（tools/eval/daily.tsv 的 138 句、3114 键）一次最多 59 个字、平均 20 个，
/// 上限 24 时排序评测也一样；只有特别长、几条路径又各说各的输入会被截。
pub(crate) const NNLM_MAX_CHARS: usize = 64;

/// [`Engine::nnlm_scores`] 要让模型打分的路径：按束搜索分数从高到低最多 `limit` 条，
/// 要算的字数（几条路径按公共前缀合并后数，同一前缀模型只算一次）到 [`NNLM_MAX_CHARS`] 为止，
/// 至少两条才有得比。返回的是 `order` 的前几个。
pub(crate) fn nnlm_picks(paths: &[BeamPath], order: &[usize], limit: usize) -> Vec<usize> {
    let mut picked: Vec<usize> = Vec::with_capacity(limit);
    let mut texts: Vec<Vec<char>> = Vec::with_capacity(limit);
    let mut chars = 0usize;
    for &i in order.iter().take(limit) {
        let text: Vec<char> = paths[i].text.chars().collect();
        let shared = texts
            .iter()
            .map(|t| t.iter().zip(&text).take_while(|(a, b)| a == b).count())
            .max()
            .unwrap_or(0);
        let cost = text.len() - shared;
        if picked.len() >= 2 && chars + cost > NNLM_MAX_CHARS {
            break;
        }
        chars += cost;
        picked.push(i);
        texts.push(text);
    }
    picked
}

/// 这条路径是不是「照着打的字母读」：每个词词库里都有，只打了声母、补全出来的音节只在最后一个词里
/// （还没打完的那个音节）。是的话返回它纠了几处错，不是返回 None。
///
/// 中间夹着只打了声母的音节的（zh r ge、shen m r）不算：那多半是按错键以后硬解出来的。
pub(crate) fn typed_reading_typos(path: &BeamPath) -> Option<usize> {
    let (last, head) = path.words.split_last()?;
    let solid = |w: &BeamWord| w.known && !w.text.is_empty();
    if !head
        .iter()
        .all(|w| solid(w) && w.abbrev == 0 && w.completion == 0 && !w.jianpin)
    {
        return None;
    }
    if !solid(last) || last.abbrev > 1 || (last.abbrev == 1 && !last.ends_abbrev) {
        return None;
    }
    Some(path.typos)
}

/// 纠错多的候选不能排到纠错少的「照着打的字母读」的候选前面。
///
/// 最常见的是一处都不用纠：`cehaohou` 每个音节都打对了，就该出「测好后」；把 c 当成按错的 d
/// 得到的「的好后」「得好后」只能排在后面。纠错的罚分是固定的，「的」「得」这种字的词频、
/// 神经语言模型给的分却可以高出很多，光靠分数拦不住（接着「我本地」打 `cehao` 第一个是「的好」，
/// 「测好」和 `ce` 的单字整个不见了）。所以这里不比分数，直接按纠错处数压。
///
/// 同理，只需要纠一处就读得通时（`cehaohoi`），纠两处的不能排到它前面。
///
/// 只和音节数不比它多的读法比：`jintiam` 照字母读是 jin | ti | a | m 四个音节，纠一处的
/// 「今天」两个音节就读完了，纠错把输入解释得更省，不压。
/// `typed[i]` 是 [`typed_reading_typos`] 对第 i 条路径的结果。
pub(crate) fn typed_reading_first(candidates: &mut [Candidate], typed: &[Option<usize>]) {
    let syllables = |c: &Candidate| c.pinyin.split_whitespace().count();
    // (纠错处数, 音节数) -> 这样的「照着读」的候选里最高的分数；种类很少
    let mut readings: Vec<(usize, usize, f64)> = Vec::new();
    for (c, t) in candidates.iter().zip(typed) {
        let Some(typos) = *t else { continue };
        let n = syllables(c);
        match readings.iter_mut().find(|r| r.0 == typos && r.1 == n) {
            Some(r) => r.2 = r.2.max(c.score),
            None => readings.push((typos, n, c.score)),
        }
    }
    if readings.is_empty() {
        return;
    }
    for c in candidates.iter_mut() {
        let typos = c.features.typo_count as usize;
        if typos == 0 {
            continue;
        }
        let n = syllables(c);
        let best = readings
            .iter()
            .filter(|r| r.0 < typos && r.1 <= n)
            .map(|r| r.2)
            .fold(f64::NEG_INFINITY, f64::max);
        if best.is_finite() && c.score >= best {
            c.score = best - 1e-3;
        }
    }
}

/// 一条路径里「不实在」的音节数：只打了声母的音节，加上纠错出来的、词库不认识的词的全部音节。
/// [`Engine::nnlm_scores`] 用它跳过乱按出来的长输入。
pub(crate) fn weak_syllables(path: &BeamPath) -> usize {
    path.words
        .iter()
        .map(|w| {
            if w.typos > 0 || !w.known {
                w.pinyin.split_whitespace().count().max(1)
            } else {
                w.abbrev
            }
        })
        .sum()
}

/// 用户在设置里加的自定义词排最前（语言模型不认识它们，光靠词频排不上来）。
impl Engine {
    fn promote_custom(&self, candidates: &mut [Candidate]) {
        let custom = |c: &Candidate| c.words.len() == 1 && self.lexicon.is_custom(&c.text);
        if candidates.iter().any(custom) {
            // 稳定排序：自定义词之间、其余候选之间都保持原来的顺序
            candidates.sort_by_key(|c| !custom(c));
        }
    }
}

/// 双拼读得通时，简拼的词插在双拼候选的第几个后面（见 [`Engine::add_shuangpin_abbrev_words`]）。
///
/// 和下面两个数一起按评测定的（全拼的评测集翻成小鹤、自然码的双拼键，8342 条；jianpin.tsv 翻成双拼简拼）：
/// 插在第 5 个后面、最多 6 个、词频 1000 以上时，双拼打全了的 top1 / top3 / top9 和关掉时一条不差，
/// 简拼的 top9 从 0 到 88%；插在第 1 个后面 top3 少 136 条，插在第 3 个后面、不限个数 top9 少 10 条。
const SHUANGPIN_ABBREV_AFTER: usize = 5;

/// 双拼读得通时最多加几个简拼的词。
const SHUANGPIN_ABBREV_WORDS: usize = 6;

/// 双拼读得通时，最多几个键还试简拼：再长就是打全了的两个音节以上（nihk），简拼的词只是添乱，还要多搜一遍。
/// 读不通时（sm、wmdj）不限。
const SHUANGPIN_ABBREV_MAX_KEYS: usize = 4;

/// 双拼候选用掉的全拼字节数换回双拼键的字节数（一个音节都不到的去掉）。
fn map_shuangpin_consumed(
    result: &mut Vec<Candidate>,
    decoded: &crate::shuangpin::Decoded,
    raw: &str,
    display_len: usize,
    leading: usize,
) {
    result.retain_mut(|c| {
        let used = if is_raw_candidate(c) {
            display_len
        } else {
            decoded.raw_bytes(c.consumed, display_len)
        };
        c.consumed = if used >= display_len {
            raw.len()
        } else {
            leading + used
        };
        used > 0
    });
}

/// 单次按键查询内复用的已解析输入与音节图，避免主查询、英文检查、句首词和长尾重复建图。
struct QueryGraphs {
    parsed: crate::syllable::ParsedInput,
    full: SyllableGraph,
    abbrev: Option<SyllableGraph>,
    abbrev_computed: bool,
}

impl QueryGraphs {
    fn ensure_abbrev(&mut self) -> Option<&SyllableGraph> {
        if !self.abbrev_computed {
            self.abbrev = abbrev_graph(&self.parsed, self.full.has_path_without_typo());
            self.abbrev_computed = true;
        }
        self.abbrev.as_ref()
    }

    fn abbrev_or_full(&mut self) -> &SyllableGraph {
        if !self.abbrev_computed {
            self.abbrev = abbrev_graph(&self.parsed, self.full.has_path_without_typo());
            self.abbrev_computed = true;
        }
        self.abbrev.as_ref().unwrap_or(&self.full)
    }
}

/// 全拼对不上时用的简拼图；走不通时返回 None。
///
/// - 全是声母（zg、jzm）：纯简拼，和以前一样；
/// - 有韵母（kyi、yongzwen）：全拼混简拼，每个音节可以打全也可以只打声母。
///   全拼加补全已经能解释时（打到一半的 yanzhon）不用：结果一样，混简拼的路径却多得多，
///   长句逐键会从几毫秒涨到几十毫秒。`completion_explains` 是「全拼加补全、不靠纠错能走完」。
pub(crate) fn abbrev_graph(
    parsed: &crate::syllable::ParsedInput,
    completion_explains: bool,
) -> Option<SyllableGraph> {
    let all_initials = parsed
        .letters
        .iter()
        .all(|&b| crate::syllable::is_jianpin_letter(b));
    if !all_initials && completion_explains {
        return None;
    }
    let graph = SyllableGraph::build(
        parsed,
        GraphOptions {
            mode: if all_initials {
                GraphMode::Jianpin
            } else {
                GraphMode::Mixed
            },
            allow_erhua: false,
            typo: false,
            completion: false,
        },
    );
    graph.has_complete_path().then_some(graph)
}

/// [`Engine::fuzzy_fallback`]：模糊音读出的词要比精确读音的第一名高出多少（自然对数）才给出来。
const FUZZY_FALLBACK_LEAD: f64 = 2.0;
