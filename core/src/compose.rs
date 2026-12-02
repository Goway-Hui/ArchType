//! 候选组合、音节边界筛选、句首截取与长尾分层。
//!
//! 这里的函数都是纯数据变换（不依赖引擎锁或 I/O），从 `lib.rs` 拆出便于独立阅读与单测。

use std::collections::hash_map::Entry;
use std::collections::HashMap;

use crate::graph::SyllableGraph;
use crate::postprocess::CandidateTier;
use crate::rank::Feature;
use crate::syllable::is_valid;
use crate::Candidate;

/// 句首词只在多音节输入里有意义，而且只能在音节边界上切。
///
/// 单音节的 `dan` 不该出「大」（da + 剩个 n），`xian` 不该出「下」：
/// 那是把一个打完的音节拆开了，只会把第一页塞满没用的字。
/// 第一个整句候选是精确全拼时，句首词必须正好用完它的前几个音节；
/// 是简拼或纠错结果时没法对齐字母，只要求它至少两个音节。
///
/// 返回被筛掉、但换一种切法也说得通的词：词本身是完整全拼，剩下的字母也能整个切成
/// 音节（houxuanci 里的「后续」= hou xu | an ci）。它们不该挤进前几页，长尾里补上
/// （位置见 [`crate::Engine::append_more_candidates`]）。
pub(crate) fn prefix_on_syllable_boundaries(
    result: &[Candidate],
    normalized: &str,
    prefix: &mut Vec<Candidate>,
) -> Vec<Candidate> {
    let Some(top) = result.iter().find(|c| !is_raw_candidate(c)) else {
        prefix.clear();
        return Vec::new();
    };
    // 儿化的音节（wanr）按「音节 + r」两段算：第一名是「玩儿」时，wan 的单字（玩、万）照样是句首词
    let syllables_of = |c: &Candidate| -> Vec<String> {
        c.pinyin
            .split_whitespace()
            .flat_map(|s| match s.strip_suffix('r') {
                Some(base) if !base.is_empty() && s != "er" => {
                    vec![base.to_string(), "r".to_string()]
                }
                _ => vec![s.to_string()],
            })
            .collect()
    };
    let letters: String = normalized
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();
    let syllables = syllables_of(top);
    if syllables.len() >= 2
        && (top.features.full_jianpin > 0.0 || syllables.concat().len() > letters.len() + 2)
    {
        // 简拼（zgrm）字母和音节对不上，不按边界筛
        return Vec::new();
    }
    // 第一名是纠错出来的（yusezhi 的「越职」yue zhi、gaj 的「感」gan）时，用户照着打的读法
    // （雨色质 yu se zhi、噶举 ga j…）的音节边界也算：纠错的音节对不上字母，只按它对齐的话
    // 句首词和第一个音节的单字全被筛掉，候选只剩几个纠错出来的整词
    // 第一名是模糊音兜底的词（kaoyang 的「考研」按 kao yang 显示，实际是 kao yan）时也一样：
    // 按它对齐会把照着打的「烤烟…」（kao yan | g）筛掉
    let corrected_top = top.tier().is_relaxed();
    let typed = corrected_top
        .then(|| result.iter().find(|c| c.tier().is_typed()))
        .flatten()
        .map(syllables_of)
        // 最后一个音节可以是补全出来的（saj 的「撒娇」sa jiao），比字母长；对齐只看它前面的音节
        .filter(|s| s.len() >= 2);
    if syllables.len() < 2 && typed.is_none() && !corrected_top {
        prefix.clear();
        return Vec::new();
    }
    // 从头对齐：补全和纠错只改动对不上的那一段，前面对得上的音节边界照样可信
    let mut boundaries = Vec::new();
    for syllables in std::iter::once(&syllables).chain(typed.as_ref()) {
        let mut at = 0;
        for syllable in syllables.iter().take(syllables.len().saturating_sub(1)) {
            if !letters[at..].starts_with(syllable.as_str()) {
                break;
            }
            at += syllable.len();
            if !boundaries.contains(&at) {
                boundaries.push(at);
            }
        }
    }
    let exact = top.features.typo_count == 0.0;
    let mut other_splits = Vec::new();
    // consumed 此时是字母数（音节图里的位置，不含隔音符）
    prefix.retain(|p| {
        let used = p.consumed;
        if exact && p.features.typo_count > 0.0 {
            return false;
        }
        if boundaries.contains(&used) {
            return true;
        }
        let typed_letters = p.pinyin.split_whitespace().collect::<String>() == letters[..used];
        // 第一名是纠错出来的：照着打的字母读出来的句首词一个都不筛（纠错只能「加」候选）。
        // jitnian 的第一名「今天」（jin tian）和字母一个边界都对不上，没有这条时整个候选框只剩「今天」「金田」，
        // ji 的单字全没了；gajg 的「尬」「嘎」、om 的「哦」也是
        if !exact && p.features.typo_count == 0.0 && typed_letters {
            return true;
        }
        if exact && used < letters.len() && typed_letters && splits_into_syllables(&letters[used..])
        {
            other_splits.push(p.clone());
        }
        false
    });
    // 整句候选本身的开头（你好中国 -> 你好）最可能是对的，越长越省事，排最前
    let head = |p: &Candidate| top.text.starts_with(&p.text);
    prefix.sort_by_key(|p| std::cmp::Reverse(if head(p) { p.text.chars().count() } else { 0 }));
    // 长的在前（同样长的保持束搜索给的顺序）
    other_splits.sort_by_key(|p| std::cmp::Reverse(p.text.chars().count()));
    other_splits
}

/// 这串字母能不能整个切成合法的全拼音节（an ci、ci）。
///
/// 没有元音的音节（ng、hm、hng，「嗯」「噷」「哼」）不算：linglianjie 切成 li | ng lian jie
/// 没人会这么打，算进去的话 li 的几百个单字都成了「换一种切法」的候选。
pub(crate) fn splits_into_syllables(letters: &str) -> bool {
    let voiced = |s: &str| s.bytes().any(|b| b"aeiouv".contains(&b));
    let mut ok = vec![false; letters.len() + 1];
    ok[0] = true;
    for end in 1..=letters.len() {
        for len in 1..=6.min(end) {
            let syllable = &letters[end - len..end];
            if ok[end - len] && voiced(syllable) && is_valid(syllable) {
                ok[end] = true;
                break;
            }
        }
    }
    ok[letters.len()]
}

/// 翻页长尾（[`crate::Engine::append_more_candidates`] 补在前几页后面的）分几层，按这里的先后排。
///
/// 整套候选的层次（从前往后）：束搜索的整句 / 整词（[`crate::postprocess::protect_exact_input`]、[`compose_candidates`] 定先后，
/// 用户选过的提前），整个输入对得上的词库同音词（插在束搜索的整词后面），句首候选，然后是这里的长尾。
/// 输入框里显示的切法是用户看着打的那一种：整句不对时接下来多半是按它一个字一个字选，所以它的常用字排在
/// 换一种切法才对得上的词（ling li | an jie 的「凌厉」）前面。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TailTier {
    /// 用完整个输入、束搜索没留下的（纠错、补全出来的整词等）
    Whole,
    /// 按显示的切法、从开头起的多字词
    HeadWord,
    /// 按显示的切法、第一个音节的常用字
    HeadChar,
    /// 换一种切法才对得上的多字词（houxuanci 的「后续」= hou xu | an ci）
    OtherSplitWord,
    /// 第一个音节的生僻字（频次小于 1，见 [`crate::lexicon::LexEntry::is_rare`]）
    RareChar,
    /// 换一种切法才对得上的单字
    OtherSplitChar,
}

/// 长尾里的生僻字（[`crate::lexicon::LexEntry::is_rare`]：频次不到 1 的单字）。
pub(crate) fn is_rare_char(c: &Candidate) -> bool {
    c.words.len() == 1 && crate::lexicon::is_rare_char(&c.words[0].text, c.words[0].freq)
}

/// 全拼和只打声母的音节混着的候选（k yi -> 可以，yong z wen -> 用中文）。
pub(crate) fn is_mixed_jianpin(c: &Candidate) -> bool {
    c.features.full_jianpin > 0.0
        && c.pinyin
            .split_whitespace()
            .any(|s| !crate::syllable::is_abbrev_syllable(s))
}

/// 最后一个音节之前就有只打了声母的音节。
pub(crate) fn abbrev_before_last(c: &Candidate) -> bool {
    let syllables: Vec<&str> = c.pinyin.split_whitespace().collect();
    syllables.len() >= 2
        && syllables[..syllables.len() - 1]
            .iter()
            .any(|s| crate::syllable::is_abbrev_syllable(s))
}

/// 原始串 / 英文候选（append_raw_candidate 插进来的）。
pub(crate) fn is_raw_candidate(c: &Candidate) -> bool {
    c.words.len() == 1 && c.words[0].pinyin.is_empty() && c.features.coverage_score == 0.0
}

/// 整个输入是不是只有一个音节、两个音节……（按第一个非原始串候选的拼音数）。
pub(crate) fn syllable_count(result: &[Candidate]) -> usize {
    result
        .iter()
        .find(|c| !is_raw_candidate(c))
        .map(|c| c.pinyin.split_whitespace().count())
        .unwrap_or(0)
}

/// 整句候选：几个词拼起来的、用完整个输入的候选。
pub(crate) fn is_sentence(c: &Candidate) -> bool {
    c.words.len() >= 2 && !is_raw_candidate(c)
}

/// 两个候选只差最后一个字（横向候选词 / 横向候选此）。
///
/// 这种候选没必要单独占位置：用户选整句的开头（横向候选），再选最后一个字就行。
pub(crate) fn differs_only_at_tail(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    a.len() == b.len() && a.len() >= 2 && a[..a.len() - 1] == b[..b.len() - 1]
}

/// 整句候选最多留几个：越长的输入越可能要换个整句，短输入的「整句」多半是两个单字的拼凑。
pub(crate) fn sentence_cap(syllables: usize) -> usize {
    match syllables {
        0..=2 => 1,
        3 => 2,
        _ => 3,
    }
}

/// 第一个整句候选去掉最后一个词（横向候选词 -> 横向候选），作为句首候选。
///
/// 整句只是最后一个词错了时，选它再选最后一个词，比翻页找整句快。
/// 只给精确全拼的整句，开头至少两个音节（一个音节的开头本来就在句首词里）。
/// consumed 先存「用掉的字母数」（不含隔音符），由调用方换算成字节。
pub(crate) fn sentence_head(result: &[Candidate], normalized: &str) -> Option<Candidate> {
    let top = result.iter().find(|c| !is_raw_candidate(c))?;
    if !is_sentence(top)
        || !matches!(
            top.tier(),
            CandidateTier::Exact | CandidateTier::FuzzyFallback
        )
        || top.features.prefix_completion > 0.0
    {
        return None;
    }
    let head_words = &top.words[..top.words.len() - 1];
    let syllables: Vec<&str> = head_words
        .iter()
        .flat_map(|w| w.pinyin.split_whitespace())
        .collect();
    if syllables.len() < 2 || head_words.iter().any(|w| !w.known) {
        return None;
    }
    // 拼音要和输入从头对得上，才能知道切在第几个字母
    let letters: String = normalized
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();
    let joined = syllables.concat();
    if !letters.starts_with(&joined) {
        return None;
    }
    // 用分词（词库里的写法）拼出前半截，不按字数切整句：繁体词组转换可能改变字数
    // （计算机 -> 電腦）。开着繁体时由调用方再转一次
    Some(Candidate {
        text: head_words.iter().map(|w| w.text.as_str()).collect(),
        pinyin: syllables.join(" "),
        score: top.score,
        features: Feature::default(),
        words: head_words.to_vec(),
        // 字母数，不含隔音符：调用方用 letters_to_bytes 换算，那边只数字母。
        // 以前这里存的是带隔音符的字符数，换算时每个隔音符多吃掉后面一个字母
        // （xi'an'shi'ji'chang 选「西安市」后只剩 chang；双拼解码后音节间都有隔音符，长句都会中）
        consumed: joined.len(),
    })
}

/// 把整句候选和句首候选排成最终列表，总数不超过 max（原始串/英文候选不会被截掉，位置不变）。
///
/// 照着微信输入法的做法：整句只留几个，而且只差最后一个字的整句不留；
/// 然后是整个输入正好是一个词的候选（同音词），再是句首候选——长的在前、单字在后。
/// 长输入（4 个音节以上）的第一个整句常常不全对，最好的句首候选放第二位。
pub(crate) fn compose_candidates(result: &mut Vec<Candidate>, prefix: Vec<Candidate>, max: usize) {
    let syllables = syllable_count(result);
    let cap = sentence_cap(syllables);
    // 原始串记下原来的位置，排完再插回去
    let raw: Vec<(usize, Candidate)> = result
        .iter()
        .enumerate()
        .filter(|(_, c)| is_raw_candidate(c))
        .map(|(i, c)| (i, c.clone()))
        .collect();
    let whole: Vec<Candidate> = std::mem::take(result)
        .into_iter()
        .filter(|c| !is_raw_candidate(c))
        .collect();

    let mut kept: Vec<Candidate> = Vec::new();
    let mut sentences = 0usize;
    // 第一名是打全了的、词库里的整词（你好；纠错出来的也算：zhognguo -> 中国）时，比它差
    // JUNK_SENTENCE_MARGIN 以上的整句（泥 | 好、点 | 脑、钟 | 国）是硬凑的，不占位置；用户选过的照留。
    // 模糊音兜底加进来的词（模糊音关着时，ninke 接着上文出「宁可」）不算：照着打的读音（您 | 可）
    // 只能排在它后面，不能被它当成硬凑的整个筛掉
    // 纠错出来的词只在没有照着打的读法时才当基准（zhognguo 本来就读不通）：meiyuo 的「没有」（yuo 当成 you）
    // 当基准的话，照着打的「没雨哦」这些整句全被当成硬凑的去掉，纠错就成了「替换」
    // 照着打的候选（不纠错、不是模糊音兜底的）
    let typed = |c: &Candidate| !c.tier().is_relaxed();
    let typed_exists = whole.iter().any(typed);
    let top_word = whole
        .first()
        .filter(|c| {
            c.words.len() == 1
                && c.words[0].known
                && c.features.prefix_completion == 0.0
                && c.tier() != CandidateTier::FuzzyFallback
                && (c.tier() != CandidateTier::Typo || !typed_exists)
        })
        .map(|c| c.score);
    for c in whole {
        if is_sentence(&c) {
            let junk = top_word.is_some_and(|top| top - c.score > JUNK_SENTENCE_MARGIN);
            if junk && c.features.history_use_count == 0.0 {
                continue;
            }
            let first = kept.is_empty();
            // 整句的名额被纠错出来的整句占满、前面一个照着打的都没有时，照着打的这一句照样留：接着上文打 weihuj，
            // 前面全是「委会」「维护」这些纠错的，照着打的「委户籍」「维护及」以前一个都不剩（纠错只能「加」候选）
            let over_cap = sentences >= cap && !(typed(&c) && !kept.iter().any(typed));
            if !first && (over_cap || kept.iter().any(|k| differs_only_at_tail(&k.text, &c.text))) {
                continue;
            }
            sentences += 1;
        }
        kept.push(c);
    }

    let mut seen: HashMap<String, ()> = HashMap::new();
    let prefix: Vec<Candidate> = prefix
        .into_iter()
        .filter(|p| !kept.iter().any(|r| r.text == p.text))
        .filter(|p| seen.insert(p.text.clone(), ()).is_none())
        .collect();

    // 排第一的没纠错时，纠错出来的整句/整词放到句首词后面：`bujianyi` 打的就是
    // 不建议，「古剑一」（b 当 g）不该排在「不见」前面
    let exact_first = kept.first().is_some_and(|c| c.features.typo <= 0.0);
    let (mut kept, mut corrected): (Vec<Candidate>, Vec<Candidate>) = if exact_first {
        kept.into_iter().partition(|c| c.features.typo <= 0.0)
    } else {
        (kept, Vec::new())
    };
    // 但第一名只是几个单字硬凑的整句（tianqu -> 天 | 去），而纠一处错就是个词（天气）时，
    // 这个词放第二位：打的多半是这个词，只是按错了一个键
    let weak_top = kept.first().is_some_and(|c| {
        is_sentence(c)
            && c.features.history_use_count == 0.0
            && c.words
                .iter()
                .all(|w| w.pinyin.split_whitespace().count() == 1)
    });
    if weak_top {
        let top = kept[0].score;
        let found = corrected.iter().position(|c| {
            c.words.len() == 1 && c.features.typo_count == 1.0 && top - c.score <= TYPO_WORD_GAP
        });
        if let Some(i) = found {
            let word = corrected.remove(i);
            kept.insert(1, word);
        }
    }
    // 第一名是纠错出来的整句时（接着上文打 jidegeimamadadianhu，第一个是「借给妈妈打电话」），它的开头「借给」也是纠错的，
    // 不放到第二位去压照着打的「记得给妈妈打电话」
    let head_corrected = prefix.first().is_some_and(|p| p.features.typo_count > 0.0);
    let long_sentence =
        syllables >= 4 && !head_corrected && kept.first().map(is_sentence).unwrap_or(false);
    let mut merged: Vec<Candidate> =
        Vec::with_capacity(kept.len() + prefix.len() + corrected.len());
    let mut prefix = prefix.into_iter();
    let mut kept = kept.into_iter();
    if long_sentence {
        merged.extend(kept.by_ref().take(1));
        merged.extend(prefix.by_ref().take(1));
    }
    merged.extend(kept);
    merged.extend(prefix);
    merged.extend(corrected);
    merged.truncate(max.saturating_sub(raw.len()).max(1));
    for (at, c) in raw {
        let at = at.min(merged.len());
        merged.insert(at, c);
    }
    // 分数改成单调递减，后面再按分数重排（繁体转换）顺序也不变
    for i in 1..merged.len() {
        if merged[i].score >= merged[i - 1].score {
            merged[i].score = merged[i - 1].score - 1e-3;
        }
    }
    *result = merged;
}

/// [`compose_candidates`]：整句比排第一的整词差多少（自然对数）就算硬凑的。
/// 实测 你好 −6.6 vs 泥 | 好 −15.5，电脑 −7.6 vs 点 | 脑 −14.8；整句评测不受影响。
const JUNK_SENTENCE_MARGIN: f64 = 3.0;

/// [`compose_candidates`]：纠一处错得到的词最多比单字硬凑的第一名差多少，还能排第二。
/// 实测 tianqu：天 | 去 −11.1，天气（纠一处）−15.9，差 4.8。
const TYPO_WORD_GAP: f64 = 6.5;

/// 第一个候选是英文词表里的词（iPhone、hello）时，去掉硬解出来的中文：两处纠错的（屁 | 好呢）、
/// 中间夹着只打了声母的音节的（合理[he l] | 了哦）。返回是不是只剩英文了。
pub(crate) fn drop_forced_chinese(result: &mut Vec<Candidate>) -> bool {
    let english_first = result.len() > 1
        && result
            .first()
            .is_some_and(|c| is_raw_candidate(c) && c.words[0].known);
    if !english_first {
        return false;
    }
    result.retain(|c| {
        is_raw_candidate(c)
            || !(c.features.typo_count >= 2.0 || (is_mixed_jianpin(c) && abbrev_before_last(c)))
    });
    result.len() == 1
}

/// 只走精确全拼边（不纠错、不补全、不带儿化）、最多 depth 个音节的切法，最多 8 种。
pub(crate) fn exact_segmentations(
    graph: &SyllableGraph,
    pos: usize,
    depth: usize,
    path: &mut Vec<crate::graph::Edge>,
    out: &mut Vec<Vec<crate::graph::Edge>>,
) {
    if pos == graph.len() {
        out.push(path.clone());
        return;
    }
    if depth == 0 || out.len() >= 8 {
        return;
    }
    for edge in graph.edges_from(pos) {
        let plain = matches!(edge.kind, crate::graph::EdgeKind::Full { erhua: false, .. });
        if edge.typo || edge.completion > 0 || !plain {
            continue;
        }
        path.push(*edge);
        exact_segmentations(graph, edge.end, depth - 1, path, out);
        path.pop();
    }
}

pub(crate) fn dedupe_by_text(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut best: HashMap<String, Candidate> = HashMap::new();
    for candidate in candidates {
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
    best.into_values().collect()
}
