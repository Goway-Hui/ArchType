# 项目状态对照

这份文档把最初目标逐条对照代码，标明**哪些真做了、哪些是占位、哪些没做成**。
写它的目的不是美化进度，而是让你清楚现在拿到的是什么。

一句话：文字输入的引擎是完整的、在真实词库上验证过，并自带开源语料训练的词级模型 `words.lm` 与字级神经语言模型 `nnlm.bin`；
**WeType 二进制词库/语言模型格式解析没有做成**，排序仍为线性重排 + NNLM 重排（尚未落地独立的非线性 MixRank 融合）。

## 目标逐条对照

| 目标 | 状态 | 证据 / 差距 |
|---|---|---|
| 解析 `bwcnmacv8` 词库格式并导出数据 | ❌ **未完成** | 能加载官方 dylib、能遍历 V3 trie，但叶子只给「音节序列 + 频次」，词条在值区的 Huffman 编码里。已确认「遍历 trie 导出词库」这条路走不通，见 `docs/DATA.md` §13 |
| 解析 `lmcnmac` 语言模型并导出 | ❌ **未完成** | LM 的 key 是「上下文 + 候选词拼接后反转」再哈希，无法枚举；就算能读也不能导出成可用的 n-gram |
| 音节图 | ✅ 完成 | `core/src/graph.rs`，支持全拼、简拼、隔音符、儿化 |
| 束搜索 | ✅ 完成 | `core/src/beam.rs`，可配置束宽/扩展数/未登录惩罚 |
| 频次 + LM + 覆盖率打分 | ✅ 完成 | `core/src/beam.rs` 的路径打分 + `core/src/lm.rs` / `core/src/wordlm.rs`（自带 LCCC + 中文维基 400 万搭配 `words.lm`，另支持 bigram TSV / ARPA） |
| 神经网络整句重排（NNLM） | ✅ 完成 | `core/src/nnlm.rs`：纯 Rust 3 层 GPT-2 推理（支持自训 `WTNN` 与本机导入微信 `nlrgpt2_nnlm.bin`），填充 `head_word_nnlm`（日常整句 top1 90.6% → 94.2%） |
| LTR 重排 | 🟡 **线性版** | `core/src/rank.rs`：23 维特征 + 可训练线性权重 + `LtrModel` 接口；尚未引入树模型等非线性重排 |
| MixRank 融合 | ❌ **未实现** | WeType 的 MixRank 是 NNLM + LM + LR 三路融合；我们只有 `path.score + rank_score` 的线性加权，没有独立实现 |
| 蒸馏对齐排序 | ❌ **未做** | 训练器 `archtype-train` 能从标注数据拟合权重，但没有教师模型的输出可供蒸馏 |
| Windows 输入法（TSF） | 🟡 **功能齐、待真机** | `win-rs/`：COM DLL + 注册表 + 激活 + 标准 TSF 键事件 + composition（编辑区 + 下划线属性）+ Direct2D/DirectWrite 候选窗口（Win11 圆角阴影、深浅主题、彩色 Emoji、模式浮条）+ 任务栏语言栏图标 + 语音 + 统计 + 配置/词库热重载 + `--mode` + 词库包；MSI（x64 + x86 DLL、设置界面、COM/CTF 双视图、开源许可证）。CI：编译、自检、注册/卸载、MSI 安装/卸载。密码框判定（`GUID_PROP_INPUTSCOPE`/`IS_PASSWORD`）、UAC 更新安装也已接。没做：真机交互验收 |
| 产出可在 Ubuntu 日常使用的输入法 | 🟡 **待实机** | 引擎与插件代码完整，插件 API 已逐项核对；**离线语音引擎已用真实语音验证通过**（TTS 5/5 正确），插件已在 Ubuntu 26.04 + fcitx5 5.1.19 上编译并通过按键测试；Linux 的 X11 热键、麦克风采集、日常实际打字仍未验证 |

## 文字输入：实测能力

词库用 rime-ice 全量（552,087 条）。

| 能力 | 状态 | 说明 |
|---|---|---|
| 全拼 / 简拼 / 混输 | ✅ | 简拼 top1 95.3%（300 例） |
| 打全了的词排第一 | ✅ | 中低频词完整输入 top1 99.0%（改前 95.5%）：不再被高频补全、单字拼凑抢走（zhongdi → 种地） |
| 半成品补全 | ✅ | 截断后不是词的 top1 99.5%；截断后正好是另一个词时精确词排第一、补全排第二 |
| 按错相邻键 / 两键按反 / 多按一键 | ✅ 可开关 | top1 85.7% / 93.0% / 95.9% |
| 漏按一键 | 🟡 | top1 35.9%：少一个字母常常正好是另一个合法拼音 |
| 长句 | ✅ | 整句 top1 72%（改前 16%）；带一处按反 60% |
| 长句分段选词 | ✅ | 先选句首词、剩下的继续打，退格先撤销选词；整句没中时 19 例里 14 例前 4 个候选有对的开头 |
| 模糊音 | ✅ 分组开关 | zh/z、ch/c、sh/s、n/l、f/h、r/l、ang/an、eng/en、ing/in，各组单独开关 |
| 日期时间 | ✅ | riqi / rq / shijian / sj / xingqi / date / time，首选后面给出当前日期时间的几种写法 |
| 计算器 | ✅ 全拼 | v 开头打算式（v1+2*3 → 7）；只打一个数出大写金额（v100 → 壹佰元整） |
| 双拼（7 种方案） | ✅ 可选方案 | 每种方案全音节往返一致、和 rime 方案文件对照 |
| 英文 / 未登录串 | ✅ | 保留原始大小写；加载英文词表后按词表写法（github → GitHub）；本身是拼音的（fan）排第 6 |
| 简繁转换 | ✅ 词组级 | `core/src/convert.rs`：基于 OpenCC 字符表与 STPhrases 词组表最长匹配优先，可区分「头发/頭髮」「皇后/皇后」等词组歧义 |
| 标点 / 符号 | ✅ | 57 个符号，在表情面板里按拼音或中文名检索 |
| Emoji | ✅ | 打字时推荐（第三个候选）、Super+. 表情面板（拼音/英文搜索，最近用过的排前）；1870 个，数据来自 Unicode CLDR |
| 用户词库 / 自动学习 | ✅ | 选够 3 次自动入库 |
| 上下文消歧 | ✅ | 需要真实 LM 才有意义 |
| 完整输入排序 | ✅ | 常用词 top1 100%（400 例）；中低频词 99.0% |
| 互译 | ✅ 需联网 | Shift 切到「译」，打中文出外文（13 种语言），调用户自己填的 OpenAI 格式服务，译文边出边写进输入框（交互照微信输入法）；按键测试用本机假服务验证。本地翻译模型（不联网）已做：`core::llama` 起 llama-server，设置界面下载 HY-MT 模型 |

## 排序特征的真实填充情况

23 个特征里已有 **15 个有数据来源**（较早期新增了 `head_word_nnlm`、`history_hot_val`、`typo`）：

| 有值 | 来源 |
|---|---|
| `kind` | 分词数量 |
| `prob` | 路径分数归一 |
| `coverage_score` | 音节图覆盖 |
| `lm_score_with_previous_txt` | 二元 LM（`words.lm` / 用户搭配） |
| `full_jianpin` / `ltr_valid` | 路径/排序器状态 |
| `history_count` / `history_use_count` / `history_time_diff` / `history_hot_val` | 选词历史与 30 天半衰期热度 |
| `with_context` / `context_bigram_score` | 光标前文本 |
| `typo` / `typo_count` | 路径上的纠错标志与次数 |
| `prefix_completion` | 补全的字母数（最多 3） |
| `head_word_nnlm` | 3 层字级 GPT-2 整句重排（`nnlm.bin`） |

仍恒为 0 的特征：`complete_count`、`user_word_rollback_score`、`hot_val_conf`、`user_tail_conf`、`context_flag`、`other_completion`、`force_emit`（主要对应官方热度数据等尚无公开数据源的维度）。

## 已验证 / 未验证

**在两端的 CI 上验证过**：

- 610 项 Rust 测试（`cargo test --workspace`，0.9.2 时；分布见 `cargo test` 输出）
- C ABI 契约测试（`./scripts/abi-smoke.sh`，含纠错、句首词、候选拼音）
- macOS：外壳（`macos-rs`）编译、`archtype-shell` 的 55 项测试、打包 `.app`/`.pkg`、`--selftest`、真装一遍 pkg

**在 Ubuntu 26.04 上验证过**：

- fcitx5 插件编译（fcitx5 5.1.19，C++20，Rust 核心静态链接）
- 插件按键测试 21 项（`scripts/addon-test.sh`，私有无界面 fcitx5 实例）：上屏、标点、纠错、英文词、分段选词、退格撤销、翻页选词、切换输入法时上屏
- 真实词库 55 万条的排序质量、延迟、加载时间
- M1 上跑的官方 WeType 引擎作为对照（行为对照阶段）

**没验证过**：

- Linux：插件没装进日常使用的 fcitx5 里实际打字；X11 全局热键、cpal 采集、剪贴板上屏
- macOS：没有交互式 CI，输入法在真实应用里的打字（键盘/候选框/语音浮条）靠手动验证
- 语音端到端（录音 → 识别 → 上屏）

## 如果要对齐 WeType 还差什么

按投入产出排序：

1. **排序结构化与 MixRank 融合**。把散落的候选位置补丁收拢为显式分层，并在现有 `words.lm` + `nnlm.bin` 基础上引入非线性重排/融合
2. **多平台实机验收与一致性收敛**。补齐 Linux / macOS / Windows（TSF）真实应用交互验证，降低跨端重复维护成本
3. **离线语音纯开源替代**。当前默认下载腾讯 CDN 的闭源 `wtlocal` 模型，长期需提供纯开源可分发的默认离线 ASR 后端
4. **词库数据持续演进**。WeType 原库无法直接导出，继续通过开源词库（rime-ice / 万象）与语料词频迭代