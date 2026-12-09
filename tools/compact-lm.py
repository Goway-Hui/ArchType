#!/usr/bin/env python3
"""将 WTLM v1/v2 词级语言模型重新打包为紧凑的 WTLM v2 格式。

    python3 tools/compact-lm.py <输入 words.lm> <输出 words.lm> [--mode i8|i16]

格式说明见 core/src/wordlm.rs：
- 保留 WTLM 文件头与词表结构（包括 1 号词的版本标记，若有）；
- backoff 量化为 i16（×256，步长 0.0039）；
- starts 改存每行长度 uleb128，curs 改存行内差分 uleb128；
- scores 按 --mode 量化为 i8（×16，步长 0.0625）或 i16（×256，步长 0.0039）。
"""

import argparse
import array
import math
import os
import struct
import sys

MAGIC = b"WTLM"
BACKOFF_SCALE = 256.0
MODES = {
    "i8": (1, 16.0, -128, 127, "b"),
    "i16": (2, 256.0, -32768, 32767, "h"),
}


def _read_uleb128(data, at):
    val = 0
    shift = 0
    while True:
        b = data[at]
        at += 1
        val |= (b & 0x7F) << shift
        if not (b & 0x80):
            return val, at
        shift += 7
        if shift >= 35:
            raise ValueError("uleb128 溢出")


def _encode_uleb128_list(vals):
    out = bytearray()
    append = out.append
    for v in vals:
        while v >= 0x80:
            append((v & 0x7F) | 0x80)
            v >>= 7
        append(v)
    return out


def _quantize(vals, scale, lo, hi, typecode):
    # 与 Rust f32::round() 一致：半数远离零取整
    floor = math.floor
    out = array.array(typecode)
    out.fromlist([
        lo if q < lo else (hi if q > hi else q)
        for q in (
            (floor(x * scale + 0.5) if x >= 0.0 else -floor(-x * scale + 0.5))
            for x in vals
        )
    ])
    if sys.byteorder != "little" and out.itemsize > 1:
        out.byteswap()
    return out.tobytes()


def compact(data, mode_name="i8"):
    if mode_name not in MODES:
        raise ValueError(f"未知的量化模式: {mode_name}")
    mode_id, score_scale, s_lo, s_hi, s_code = MODES[mode_name]
    if len(data) < 16 or data[:4] != MAGIC:
        raise ValueError("不是 ArchType 词级语言模型 (WTLM)")
    version, n, m = struct.unpack_from("<III", data, 4)
    if version not in (1, 2):
        raise ValueError(f"不支持的 WTLM 版本: {version}")

    at = 16
    for _ in range(n):
        if at >= len(data):
            raise ValueError("WTLM 词表截断")
        wlen = data[at]
        if at + 1 + wlen > len(data):
            raise ValueError("WTLM 词表词长越界")
        at += 1 + wlen
    word_table = data[16:at]

    if version == 1:
        backoff = array.array("f")
        backoff.frombytes(data[at:at + 4 * n])
        at += 4 * n
        starts = array.array("I")
        starts.frombytes(data[at:at + 4 * (n + 1)])
        at += 4 * (n + 1)
        curs = array.array("I")
        curs.frombytes(data[at:at + 4 * m])
        at += 4 * m
        scores = array.array("f")
        scores.frombytes(data[at:at + 4 * m])
        at += 4 * m
        if at != len(data):
            raise ValueError(f"WTLM v1 长度不匹配: 剩余 {len(data) - at} 字节")
        if sys.byteorder != "little":
            backoff.byteswap()
            starts.byteswap()
            curs.byteswap()
            scores.byteswap()
    else:
        in_mode = data[at]
        at += 1
        if in_mode not in (1, 2):
            raise ValueError(f"未知的 WTLM v2 分数模式: {in_mode}")
        bo_q = array.array("h")
        bo_q.frombytes(data[at:at + 2 * n])
        at += 2 * n
        if sys.byteorder != "little":
            bo_q.byteswap()
        backoff = [v / BACKOFF_SCALE for v in bo_q]
        starts = [0]
        total = 0
        for _ in range(n):
            rl, at = _read_uleb128(data, at)
            total += rl
            starts.append(total)
        if total != m:
            raise ValueError("WTLM v2 二元组索引坏了")
        curs = array.array("I")
        for i in range(n):
            rl = starts[i + 1] - starts[i]
            prev = 0
            for j in range(rl):
                d, at = _read_uleb128(data, at)
                c = d if j == 0 else prev + 1 + d
                curs.append(c)
                prev = c
        if in_mode == 1:
            sc_q = array.array("b")
            sc_q.frombytes(data[at:at + m])
            at += m
            scores = [v / 16.0 for v in sc_q]
        else:
            sc_q = array.array("h")
            sc_q.frombytes(data[at:at + 2 * m])
            at += 2 * m
            if sys.byteorder != "little":
                sc_q.byteswap()
            scores = [v / 256.0 for v in sc_q]
        if at != len(data):
            raise ValueError(f"WTLM v2 长度不匹配: 剩余 {len(data) - at} 字节")

    row_lens = [starts[i + 1] - starts[i] for i in range(n)]
    row_lens_bytes = _encode_uleb128_list(row_lens)

    deltas = bytearray()
    append = deltas.append
    for i in range(n):
        a = starts[i]
        b = starts[i + 1]
        if a == b:
            continue
        c = curs[a]
        prev = c
        v = c
        while v >= 0x80:
            append((v & 0x7F) | 0x80)
            v >>= 7
        append(v)
        for k in range(a + 1, b):
            c = curs[k]
            v = c - prev - 1
            if v < 0:
                raise ValueError("二元组目标词未严格升序")
            prev = c
            while v >= 0x80:
                append((v & 0x7F) | 0x80)
                v >>= 7
            append(v)

    backoff_bytes = _quantize(backoff, BACKOFF_SCALE, -32768, 32767, "h")
    score_bytes = _quantize(scores, score_scale, s_lo, s_hi, s_code)

    return b"".join([
        MAGIC,
        struct.pack("<III", 2, n, m),
        word_table,
        bytes([mode_id]),
        backoff_bytes,
        bytes(row_lens_bytes),
        bytes(deltas),
        score_bytes,
    ])


def main():
    ap = argparse.ArgumentParser(description="将 WTLM 语言模型压缩打包为 WTLM v2")
    ap.add_argument("input", help="输入 words.lm（WTLM v1 或 v2）")
    ap.add_argument("output", help="输出 words.lm（可与输入相同，原子替换）")
    ap.add_argument("--mode", choices=("i8", "i16"), default="i8",
                    help="bigram 分数量化精度：i8（步长 0.0625，默认）或 i16（步长 0.0039）")
    args = ap.parse_args()

    with open(args.input, "rb") as f:
        src = f.read()
    dst = compact(src, args.mode)
    tmp = args.output + ".compact-tmp"
    with open(tmp, "wb") as f:
        f.write(dst)
    os.replace(tmp, args.output)
    print(
        f"WTLM v2 ({args.mode}): {len(src) / 1048576:.2f} MB -> {len(dst) / 1048576:.2f} MB",
        file=sys.stderr,
    )


if __name__ == "__main__":
    main()
