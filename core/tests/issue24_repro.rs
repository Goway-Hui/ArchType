//! issue #24 自动化复现测试：ArchType Windows 键盘行为在 core（会话）层的确定性断言。
//!
//! 背景：用户在微信里遇到两个问题——中文模式数字打不出、上屏后回车要按两次。
//! 这两个行为在 core 层是【设计行为】（session_keys.rs 里已有既有用例断言），
//! 本文件按 issue 场景重排同样的断言，证明 bug 不在 core，而在 Windows 外壳层
//! （win-rs 的 TSF 按键处理 / 候选窗 / edit session）。
//!
//! 运行：仓库根目录 `cargo test -p archtype-core --test issue24_repro`

use std::sync::Arc;

use archtype_core::lm::BigramLm;
use archtype_core::session::{keysym, Config, Frame, Key, Session};
use archtype_core::{Engine, Lexicon, MemoryLexicon};

/// 和 session_keys.rs 一致的词库（shi 一堆候选 + nihao）。
const LEXICON: &str = "\
shi\t是\t9000
shi\t市\t8500
shi\t石\t8000
ni hao\t你好\t9000
ni\t你\t8000
hao\t好\t8000
";

fn engine() -> &'static Engine {
    let lexicon: Arc<dyn Lexicon> = Arc::new(MemoryLexicon::from_tsv_str(LEXICON).unwrap());
    let mut engine = Engine::new(lexicon, Arc::new(BigramLm::default()));
    engine.set_max_candidates(300);
    Box::leak(Box::new(engine))
}

/// 按一串键（和 session_keys.rs 的 type_keys 同构：特殊键 <sp>/<cr> 等，其余按字符）。
fn type_keys(session: &mut Session, keys: &str) -> Frame {
    let mut frame = session.frame(false);
    let mut rest = keys;
    while let Some(c) = rest.chars().next() {
        let key = if c == '<' {
            let end = rest.find('>').expect("特殊键没有 >");
            let name = &rest[1..end];
            rest = &rest[end + 1..];
            Key::press(match name {
                "sp" => keysym::SPACE,
                "cr" => keysym::RETURN,
                "esc" => keysym::ESCAPE,
                other => panic!("不认识的特殊键 <{other}>"),
            })
        } else {
            rest = &rest[c.len_utf8()..];
            Key::char(c)
        };
        frame = session.key(&key);
        let release = Key {
            release: true,
            ..key
        };
        let after = session.key(&release);
        assert!(!after.handled, "松开不该被会话处理");
        assert_eq!(after.preedit, frame.preedit, "松开改了编辑区");
    }
    frame
}

fn with_engine(engine: &'static Engine) -> Session<'static> {
    Session::with_engine(engine)
}

fn fresh() -> Session<'static> {
    let mut session = Session::new();
    type_keys(&mut session, "<esc>");
    session
}

/// 场景 A：中文模式、编辑区有拼音时按数字 —— 数字被当选词键吃掉，不上屏数字本身。
#[test]
fn digit_is_swallowed_as_select_key_when_composing() {
    let mut session = with_engine(engine());
    session.configure(Config {
        page_size: 5,
        emoji_suggest: false,
        ..Config::default()
    });
    type_keys(&mut session, "shi");
    let all: Vec<String> = session
        .candidates()
        .iter()
        .map(|c| c.text.clone())
        .collect();
    // 按 "1"：选中第 1 个候选（"是"），数字 "1" 本身不上屏
    let frame = type_keys(&mut session, "1");
    assert!(frame.handled, "数字键被会话吃掉（handled=true）");
    assert_eq!(
        frame.commit.as_deref(),
        Some(all[0].as_str()),
        "数字 1 选中第 1 个候选，数字本身不上屏"
    );

    // 超出当前页的数字（"6"，一页只有 5 个）：吃掉且什么都不上屏
    let mut session2 = with_engine(engine());
    session2.configure(Config {
        page_size: 5,
        emoji_suggest: false,
        ..Config::default()
    });
    type_keys(&mut session2, "shi");
    let frame6 = type_keys(&mut session2, "6");
    assert!(frame6.handled, "超出页的数字也吃掉");
    assert_eq!(frame6.commit, None, "超出页的数字不上屏任何东西");
    assert!(session2.composing(), "超出页的数字后仍在组词");
}

/// 场景 A'：编辑区为空时按数字 —— 交给应用（正常上屏数字）。
#[test]
fn digit_passes_through_when_idle() {
    let mut session = fresh();
    let frame = type_keys(&mut session, "1");
    assert!(!frame.handled, "编辑区空时数字交给应用（handled=false）");
    assert_eq!(frame.commit, None, "编辑区空时数字不产生上屏");
}

/// 场景 B：打拼音 + 空格上屏「你好」后，编辑区已空 —— 回车交给应用（放行）。
/// 这证明 core 层在「上屏完成」后回车是放行的；微信里要按两次回车是外壳层吞了第一下。
#[test]
fn enter_passes_through_after_commit() {
    let mut session = with_engine(engine());
    session.configure(Config {
        page_size: 5,
        emoji_suggest: false,
        ..Config::default()
    });
    type_keys(&mut session, "nihao");
    let sp = type_keys(&mut session, "<sp>");
    assert_eq!(sp.commit.as_deref(), Some("你好"), "空格上屏「你好」");
    assert!(!session.composing(), "上屏后编辑区已空");
    // 编辑区空：回车交给应用
    let cr = type_keys(&mut session, "<cr>");
    assert!(!cr.handled, "上屏后回车交给应用（handled=false）");
    assert_eq!(cr.commit, None, "上屏后回车不产生上屏");
}

/// 场景 B'：编辑区有未上屏字母时按回车 —— 上屏原始字母（设计行为）。
#[test]
fn enter_commits_raw_letters_when_composing() {
    let mut session = with_engine(engine());
    session.configure(Config {
        page_size: 5,
        emoji_suggest: false,
        ..Config::default()
    });
    type_keys(&mut session, "nihao");
    let cr = type_keys(&mut session, "<cr>");
    assert_eq!(cr.commit.as_deref(), Some("nihao"), "回车上屏原始字母");
    assert!(cr.handled, "组词中回车被会话吃掉");
}

/// 场景 C（对照）：问号在编辑区空时上屏为全角「？」—— 一次回车即可发送的路径。
#[test]
fn question_mark_becomes_fullwidth_when_idle() {
    let mut session = with_engine(engine());
    session.configure(Config {
        page_size: 5,
        emoji_suggest: false,
        ..Config::default()
    });
    type_keys(&mut session, "nihao");
    type_keys(&mut session, "<sp>"); // 上屏「你好」
    let q = type_keys(&mut session, "?");
    // 编辑区空 + 问号：会话把它当标点，上屏全角「？」
    assert_eq!(q.commit.as_deref(), Some("？"), "问号上屏为全角「？」");
}
