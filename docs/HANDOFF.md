# 接手须知

给「接下来要在 Linux 上继续」的人（包括未来的我）。一页读完，知道从哪开始、哪里可能炸。

## 一分钟了解

这是一个从零重写的拼音输入法引擎，跑在 fcitx5 上。**没有复用微信输入法的任何二进制**——
官方实现只用来做行为对照（见 `docs/DATA.md`）。

- 引擎：Rust，`core/`，提供 C ABI
- 插件：C++，`fcitx5-addon/`，调 C ABI
- 语音：Rust，`voice/` + `voice-daemon/`（X11 热键 + 麦克风 + 识别器）；内置微信离线识别（`voice/src/wtlocal/`），约 100MB 的模型由用户在设置的「语音」页下载（插件不自己下载）
- 外壳共用逻辑：Rust，`shell/`（按键、设置、引擎装载、会话驱动、统计、翻译、更新、语音），macOS 与 Windows 共用
- macOS：Rust 外壳 `macos-rs/`（InputMethodKit 控制器、候选框、语音浮条、TIS 登记、更新、词库包命令），
  只装包这一层在 `macos/`（Info.plist、pkg、build.sh）
- Windows：Rust TSF 外壳 `win-rs/`（COM 进程内 DLL + 自绘候选窗 + `archtype.exe`），MSI 打包在 `windows/`
- 设置界面：跨平台 NSH app，Rust，`settings-nsh/`（Linux、macOS 与 Windows 共用一份，按平台读写各自的配置路径）
- 数据：开源词库（rime-ice / 可选万象）、自训词级模型 `words.lm`、自训整句增强模型 `nnlm.bin` 与 OpenCC 简繁表

## 最短上手（5 条）

```bash
cargo test --workspace     # 610 项，应当全绿（外壳共用逻辑在 archtype-shell）
./scripts/abi-smoke.sh     # C ABI 契约
# 词库（唯一需要自己准备的数据）
git clone --depth 1 https://github.com/iDvel/rime-ice /tmp/rime-ice
python3 tools/rime2tsv.py /tmp/rime-ice/rime_ice.dict.yaml > /tmp/lexicon.tsv
# 试打
cargo run --release -p archtype-core --bin archtype-demo -- --lexicon /tmp/lexicon.tsv nihao
```

`nihao` 出「你好」就说明引擎链路正常。装插件见 `docs/INSTALL.md`。

## 四个未验证项

按「最可能出问题」排序。每项都给了怎么验、炸了看什么。

### 1. fcitx5 插件：编过了，还没日常用过

已在 Ubuntu 26.04 + fcitx5 5.1.19 上编译（需要 `libfcitx5core-dev libfcitx5config-dev libfcitx5utils-dev extra-cmake-modules`）：

```bash
scripts/build-linux.sh --addon          # 编 Rust 核心 + 插件，并跑按键测试
scripts/addon-test.sh /tmp/lexicon.tsv  # 单独跑按键测试（私有 fcitx5 实例，不碰正在用的）
```

还没做的是装进正在用的 fcitx5、在真实应用里打字（候选窗位置、和各家前端的配合）。

### 2. 语音的 X11 热键与采集

`voice-daemon/src/linux.rs` 是 `cfg(target_os = "linux")`，我这边（macOS）根本不编译它。

```bash
cargo build -p archtype-voiced        # 先看能不能编过
./target/debug/archtype-voiced --asr-cmd 'echo test'   # 再试运行
```

上屏默认走剪贴板（`ydotool type` 发不出汉字），需要 `xclip`+`xdotool`（X11）或 `wl-clipboard`（Wayland）。

### 3. macOS 输入法的真实交互

外壳是 Rust（`macos-rs/`），CI 编译、打包 `.app`/`.pkg`、`--selftest`、真装一遍 pkg 都过了；
但没有交互式 CI，键盘、候选框、语音浮条在真实应用里的表现要手动验证：
多试几个应用（原生 AppKit、VS Code/Chrome 这类 Electron/Chromium、Word 这类老 Win 式的文本控件）、
高 DPI、多屏、管理员窗口。

### 4. 排序手感

我只验证了「频率忠实度」和「候选召回」，**没验证人到底想选哪个词**。
真实手感要在你打字几百个字之后才知道。攒一批用例后用 `archtype-eval` 量化：

```bash
# cases.tsv: 输入<TAB>你实际想要的词
cargo run --release -p archtype-core --bin archtype-eval -- --lexicon /tmp/lexicon.tsv --eval cases.tsv
```

## 我踩过的坑（按踩到的顺序）

| 坑 | 结论 | 详情 |
|---|---|---|
| 词库连写不是合法拼音 | `nihao` 不能入库，要写 `ni hao`；非法行**静默跳过**，只记 `skipped()` | `core/src/lexicon.rs` |
| 宽容解析害了补全 | `parse()` 对未知音节宽容，导致补全把 `shesh` 当合法前缀 | `fully_splittable()` |
| 排序重复计权 | `prob`/`lm` 已在 `path.score` 里，再乘权重会压死上下文 | `docs/STATUS.md` |
| 上下文中没有空格 | 只取「最后一个词」会拿整段文本去查 bigram，永远查不到 | 同时试最后一个字 |
| 字级 LM 惩罚长词 | 词表外按近零概率处理，把正确长词压下去 | 改为「无信息」 |
| 补全路径慢 | 32 次完整束搜索 = 17ms | 补全用 beam=6 |
| 模糊音拖慢加载 | 索引建了但默认不用 | 改惰性构建，1.28s -> 更快 |
| `ydotool type` 打不出汉字 | 它靠键码，没有 CJK keysym | 改剪贴板 + Ctrl+V |

## 代码地图

| 文件 | 管什么 |
|---|---|
| `core/src/graph.rs` | 音节图：全拼/简拼/隔音符/儿化 |
| `core/src/beam.rs` | 束搜索与路径打分（词频 + LM + 覆盖率） |
| `core/src/lexicon.rs` | 词库、索引、二进制快照 |
| `core/src/lm.rs` | bigram TSV / ARPA |
| `core/src/rank.rs` | 23 维特征与线性重排（可训练） |
| `core/src/lib.rs` | `Engine`：输入→候选、上下文、用户词、自动学习 |
| `core/src/ffi.rs` | C ABI（插件只用这一层） |
| `fcitx5-addon/src/archtype_engine.cpp` | fcitx5 集成：按键、候选、提交 |
| `voice/src/asr.rs` | 外部识别器调用（`{wav}` 占位符） |
| `voice/src/sink.rs` | 上屏后端（剪贴板/wtype/ydotool） |

## 数据从哪来

| 数据 | 来源 | 说明 |
|---|---|---|
| 词库 | rime-ice | `tools/rime2tsv.py` 会顺着 `import_tables` 合并 |
| 简繁表 | OpenCC（仓库自带生成物） | `tools/opencc2tsv.py` 可重新生成 |
| 语言模型 | `words.lm` + `nnlm.bin` | LCCC + 中文维基自训（CC BY-SA 4.0，随安装包分发，详见 `docs/DATA.md` §3.2 / §3.5）；`tools/make_bigram.py` 仍仅作实验，别当默认 |
| 用户词库 | 运行时产生 | `~/.local/share/archtype/user.tsv` |
| 词库快照 | 自动生成 | `lexicon.tsv.wcache`，删了会重建 |

## 继续开发的优先级

1. **多平台实机交互验收**：覆盖 Linux（fcitx5 日常应用 + X11/麦克风语音）、macOS 与 Windows（TSF）真实应用打字
2. **排序分层与 MixRank**：将后处理位置规则收拢为显式候选层级，清理零权重死特征
3. **跨端设置去重**：让 `settings-nsh` 复用根 workspace 的 `archtype-net` / `archtype-lexicon` / `archtype-shell`
4. **纯开源默认离线 ASR**：评估接入 `sherpa-onnx` 等开源模型，解除对第三方闭源语音包的单点依赖

## 别做的事

- 别再把「遍历 trie 导词库」当可行路线——已经证明走不通（`docs/DATA.md` §14.4）
- 别用 `tools/make_bigram.py` 的产物当默认 LM——实测掉点
- 别给补全加回大束宽——质量没提升，延迟翻三倍