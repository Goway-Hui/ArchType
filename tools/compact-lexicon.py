#!/usr/bin/env python3
"""将标准 3 列 lexicon.tsv 转为紧凑文本格式（compact-v1），或无损还原。

    python3 tools/compact-lexicon.py <输入 lexicon.tsv> <输出 lexicon.tsv>
    python3 tools/compact-lexicon.py --expand <输入 compact lexicon.tsv> <输出 full lexicon.tsv>
    python3 tools/compact-lexicon.py --self-test

compact-v1 规则（对应 core/src/lexicon.rs）：
- 头部带注释 `# archtype-lexicon: compact-v1[ default-freq=<F>]`；
- 单字词条排在最前，按 (词, -词频, 拼音) 排序；每个单字首次出现的单音节读音即其默认拼音；
- 多字词条排在后面，按 (词, -词频, 拼音) 排序（相同前缀汉字相邻，利于 zstd/xz 压缩）：
  - 全部字的拼音都等于默认拼音时，第 1 列留空（`\t词[\t频次]`）；
  - 部分字的拼音等于默认拼音且音节数等于字数时，匹配的音节写成 `.`（如 `. hang\t银行\t...`）；
  - 其余情况保留完整拼音；
- 声明了 `default-freq=<F>` 时，频次等于 `<F>` 的行省略第 3 列。

100% 无损、纯 UTF-8 文本、每行第 2 列仍是词本身、总词条行数不变。
"""

import argparse
from collections import Counter
import os
import sys

HEADER_PREFIX = "# archtype-lexicon:"


def parse_header(line):
    """解析 `# archtype-lexicon: compact-v1 [default-freq=100]` -> (is_compact, default_freq_str)."""
    if not line.startswith(HEADER_PREFIX):
        return None
    parts = line[len(HEADER_PREFIX):].strip().split()
    if not parts or parts[0] != "compact-v1":
        raise ValueError(f"不支持的词库格式声明: {line.strip()}")
    default_freq = None
    for tok in parts[1:]:
        if tok.startswith("default-freq="):
            default_freq = tok.split("=", 1)[1]
    return (True, default_freq)


def read_entries(lines):
    """读取普通 3 列或 compact-v1 词库，返回 (头部注释行列表, [(pinyin, word, freq_str), ...])。"""
    headers = []
    rows = []
    compact = False
    default_freq = None
    default_py = {}
    in_body = False

    for lineno, raw in enumerate(lines, 1):
        line = raw.rstrip("\r\n")
        if not line:
            continue
        if line.startswith("#"):
            if not in_body:
                parsed = parse_header(line)
                if parsed is not None:
                    compact, default_freq = parsed
                else:
                    headers.append(line + "\n")
            elif line.startswith(HEADER_PREFIX):
                raise ValueError(f"第 {lineno} 行不能在正文中间声明 {HEADER_PREFIX}")
            continue
        in_body = True
        cols = line.split("\t")
        if compact:
            if len(cols) == 2 and default_freq is not None:
                py, word, fr = cols[0], cols[1], default_freq
            elif len(cols) == 3:
                py, word, fr = cols
            else:
                raise ValueError(f"第 {lineno} 行列数不对: {line!r}")
            if not word or not fr:
                raise ValueError(f"第 {lineno} 行缺少词或频次: {line!r}")
            if len(word) == 1:
                if not py:
                    raise ValueError(f"第 {lineno} 行单字词条缺少拼音: {line!r}")
                if " " not in py and "'" not in py and word not in default_py:
                    default_py[word] = py
            else:
                if py == "":
                    try:
                        py = " ".join(default_py[ch] for ch in word)
                    except KeyError as e:
                        raise ValueError(f"第 {lineno} 行字符 {e.args[0]!r} 没有默认拼音") from None
                elif "." in py.split(" "):
                    syls = py.split(" ")
                    if len(syls) != len(word):
                        raise ValueError(f"第 {lineno} 行拼音段数与字数不一致: {line!r}")
                    expanded = []
                    for ch, s in zip(word, syls):
                        if s == ".":
                            if ch not in default_py:
                                raise ValueError(f"第 {lineno} 行字符 {ch!r} 没有默认拼音")
                            expanded.append(default_py[ch])
                        else:
                            expanded.append(s)
                    py = " ".join(expanded)
            rows.append((py, word, fr))
        else:
            if len(cols) != 3 or not cols[0] or not cols[1] or not cols[2]:
                raise ValueError(f"第 {lineno} 行应为 3 列: {line!r}")
            rows.append((cols[0], cols[1], cols[2]))
    return headers, rows


def compact_rows(headers, rows):
    """将完整词条列表编码为 compact-v1 文本行列表。"""
    singles = []
    multis = []
    for r in rows:
        if len(r[1]) == 1:
            singles.append(r)
        else:
            multis.append(r)

    # 单字按 (字, -频次, 拼音) 排序；每个单字首次出现的单音节读音即默认拼音
    singles.sort(key=lambda r: (r[1], -float(r[2]), r[0]))
    default_py = {}
    for py, w, _ in singles:
        if " " not in py and "'" not in py and w not in default_py:
            default_py[w] = py

    multis.sort(key=lambda r: (r[1], -float(r[2]), r[0]))

    # 自动挑选最常见频次作为 default-freq（至少占总条数 10% 且 > 0 才启用）
    default_freq = None
    if rows:
        top_fr, top_cnt = Counter(r[2] for r in rows).most_common(1)[0]
        if top_cnt * 10 >= len(rows) and float(top_fr) > 0.0:
            default_freq = top_fr

    out = list(headers)
    if default_freq is not None:
        out.append(f"{HEADER_PREFIX} compact-v1 default-freq={default_freq}\n")
    else:
        out.append(f"{HEADER_PREFIX} compact-v1\n")

    append = out.append
    for py, w, fr in singles:
        if fr == default_freq:
            append(f"{py}\t{w}\n")
        else:
            append(f"{py}\t{w}\t{fr}\n")

    for py, w, fr in multis:
        if "'" not in py and "." not in py:
            syls = py.split(" ")
            if len(syls) == len(w):
                matched = 0
                for ch, s in zip(w, syls):
                    if default_py.get(ch) == s:
                        matched += 1
                if matched == len(w):
                    col1 = ""
                elif matched > 0:
                    col1 = " ".join("." if default_py.get(ch) == s else s for ch, s in zip(w, syls))
                else:
                    col1 = py
            else:
                col1 = py
        else:
            col1 = py
        if fr == default_freq:
            append(f"{col1}\t{w}\n")
        else:
            append(f"{col1}\t{w}\t{fr}\n")

    return out


def expand_rows(headers, rows):
    out = list(headers)
    out.extend(f"{py}\t{w}\t{fr}\n" for py, w, fr in rows)
    return out


def self_test():
    sample = [
        "# 由 tools/rime2tsv.py 生成\n",
        "# archtype-data: lexicon.tsv 2026.11.14.9 rime-ice\n",
        "yin\t银\t5000\n",
        "xing\t行\t9000\n",
        "hang\t行\t3000\n",
        "zhong\t中\t8000\n",
        "guo\t国\t7000\n",
        "zhong guo\t中国\t100\n",
        "yin hang\t银行\t100\n",
        "yin xing\t银行\t200\n",
        "wan r\t玩儿\t100\n",
    ]
    headers, rows = read_entries(sample)
    comp = compact_rows(headers, rows)
    text = "".join(comp)
    assert "# archtype-lexicon: compact-v1 default-freq=100\n" in comp
    assert "\t中国\n" in comp, text
    assert ". hang\t银行\n" in comp, text
    assert "\t银行\t200\n" in comp, text
    assert "wan r\t玩儿\n" in comp, text

    # 无损还原
    headers2, rows2 = read_entries(comp)
    assert headers2 == headers
    assert sorted(rows2) == sorted(rows)

    # 幂等：对 compact-v1 再压一次结果完全相同
    comp2 = compact_rows(headers2, rows2)
    assert comp2 == comp
    print("compact-lexicon self-test ok")


def main():
    ap = argparse.ArgumentParser(description="将 lexicon.tsv 压缩为 compact-v1 或无损还原")
    ap.add_argument("input", nargs="?", help="输入 lexicon.tsv")
    ap.add_argument("output", nargs="?", help="输出 lexicon.tsv（可与输入相同，原子替换）")
    ap.add_argument("--expand", action="store_true", help="将 compact-v1 还原为标准 3 列 TSV")
    ap.add_argument("--self-test", action="store_true", help="运行自测")
    args = ap.parse_args()

    if args.self_test:
        self_test()
        return
    if not args.input or not args.output:
        ap.error("请提供输入和输出文件路径，或使用 --self-test")

    with open(args.input, encoding="utf-8") as f:
        in_lines = f.readlines()
    in_size = os.path.getsize(args.input)
    headers, rows = read_entries(in_lines)
    out_lines = expand_rows(headers, rows) if args.expand else compact_rows(headers, rows)
    out_bytes = "".join(out_lines).encode("utf-8")

    tmp = args.output + ".compact-tmp"
    with open(tmp, "wb") as f:
        f.write(out_bytes)
    os.replace(tmp, args.output)
    action = "展开" if args.expand else "compact-v1"
    print(
        f"lexicon.tsv ({action}, {len(rows)} 条): {in_size / 1048576:.2f} MB -> {len(out_bytes) / 1048576:.2f} MB",
        file=sys.stderr,
    )


if __name__ == "__main__":
    main()
