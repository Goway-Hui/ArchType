#!/usr/bin/env python3
"""设置契约：拿 spec/config.json、spec/lexicon-pack.json 对照 Linux 的设置界面和 fcitx5 插件。

  python3 scripts/test-config-contract.py                                   # 规格自检 + 设置界面
  python3 scripts/test-config-contract.py --fcitx5 <archtype-config-dump>    # 再对照 fcitx5 插件

archtype-config-dump 是 scripts/addon-test.sh 编出来的（fcitx5-addon/test/config_dump.cpp），导出插件里
ArchtypeConfig 的键、类型、默认值、范围、可选值。

旧的 Python 设置界面（settings/archtype-config）已经删除；文件还在时仍按原来的方式导入对照。
它在模块顶层只用到 gi.require_version、几个当基类的控件和 GObject.Property。XDG 目录都指到临时目录，不碰自己的配置。
"""

import hashlib
import importlib.machinery
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import types

ROOT = Path(__file__).resolve().parents[1]
SPEC_DIR = ROOT / "spec"
# 旧的 Python 设置界面已经删除（命令行在 cli/，图形界面在 settings-nsh）；
# 路径保留只是为了在还留着它的旧 checkout / 分支上仍能对照
SETTINGS = ROOT / "settings" / "archtype-config"
SETTINGS_NSH = ROOT / "settings-nsh"
SHELL_CONFIG = ROOT / "shell" / "src" / "config.rs"
WIN_RS = ROOT / "win-rs"
LEXICON_RS = ROOT / "lexicon" / "src" / "lib.rs"
ENDS = ("fcitx5", "settings", "macos", "windows")
TYPES = ("bool", "int", "enum", "string", "key")
# fcitx5 配置说明里的类型名
FCITX_TYPES = {"Boolean": "bool", "Integer": "int", "Enum": "enum", "String": "string", "Key": "key"}

failures = []
checked = 0


def check(ok, what, detail=""):
    global checked
    checked += 1
    if ok:
        return True
    failures.append(f"{what}" + (f"\n    {detail}" if detail else ""))
    return False


def same(actual, expected, what):
    return check(actual == expected, what, f"规格：{expected!r}\n    实际：{actual!r}")


def same_set(actual, expected, what):
    actual, expected = set(actual), set(expected)
    return check(actual == expected, what,
                 f"规格里有、这边没有：{sorted(expected - actual)}\n    这边有、规格里没有：{sorted(actual - expected)}")


# ---------------------------------------------------------------- 规格


def load_spec(name):
    with open(SPEC_DIR / name, encoding="utf-8") as f:
        return json.load(f)


def file_text(value):
    """规格里的值写进 archtype.conf 的样子。"""
    if isinstance(value, bool):
        return "True" if value else "False"
    return str(value)


def default_for(setting, end):
    return file_text(setting.get("platformDefault", {}).get(end, setting["default"]))


def enum_values(setting):
    return [v if isinstance(v, str) else v["value"] for v in setting["values"]]


def settings_for(spec, end):
    return [s for s in spec["settings"] if end in s["platforms"]]


def out_of_range_cases(setting, policy, end):
    """数字项：(写进文件的值, 读出来应该是什么)。"""
    low, high = setting["min"], setting["max"]
    default = default_for(setting, end)
    cases = [(str(low), str(low)), (str(high), str(high))]
    for raw, edge in ((low - 1, low), (high + 1, high)):
        expect = {"default": default, "keep": str(raw), "clamp": str(edge)}[policy]
        cases.append((str(raw), expect))
    return cases


def index_prompt(prompt, source, target_name, formal):
    """按规格拼 Index-Translate 的提示词；target_name 是 None 时原文是外文（译成中文）。"""
    head = prompt["headChinese"].replace("{target}", target_name) if target_name else prompt["headOther"]
    tone = prompt["toneFormal" if formal else "toneCasual"]
    return prompt["template"].replace("{head}", head).replace("{tone}", tone).replace("{text}", source.strip())


def check_spec(spec, pack):
    """规格本身说得通：键不重复、默认值合类型、在范围和可选值里，例子用到的键都有。"""
    keys = [s["key"] for s in spec["settings"]]
    check(len(keys) == len(set(keys)), "规格：键重复", sorted(k for k in keys if keys.count(k) > 1))
    by_key = {s["key"]: s for s in spec["settings"]}
    for s in spec["settings"]:
        key, kind, default = s["key"], s["type"], s["default"]
        if not check(kind in TYPES, f"规格：{key} 的类型 {kind!r} 不认识"):
            continue
        check(s["platforms"] and set(s["platforms"]) <= set(ENDS), f"规格：{key} 的 platforms 不对", s["platforms"])
        for end, value in s.get("platformDefault", {}).items():
            check(end in s["platforms"], f"规格：{key} 的 platformDefault 写了没有这一项的 {end}")
            check(type(value) is type(default), f"规格：{key} 在 {end} 的默认值类型不对", value)
            check(bool(s.get("why")), f"规格：{key} 两端默认值不一样，要写 why")
        expected_type = {"bool": bool, "int": int, "enum": str, "string": str, "key": str}[kind]
        check(type(default) is expected_type, f"规格：{key} 的默认值不是 {kind}", default)
        if kind == "int":
            check(s["min"] <= default <= s["max"], f"规格：{key} 的默认值不在 {s['min']}–{s['max']} 里", default)
        if kind == "enum":
            values = enum_values(s)
            check(len(values) == len(set(values)), f"规格：{key} 的可选值重复", values)
            check(default in values, f"规格：{key} 的默认值不在可选值里", default)
        for end, presets in s.get("presets", {}).items():
            check(end in s["platforms"], f"规格：{key} 的 presets 写了没有这一项的 {end}")
            check(default_for(s, end) in presets, f"规格：{key} 在 {end} 的默认值不在 presets 里", presets)
        missing = s.get("whenMissing")
        if missing:
            # ifTrue 可以是已经不是设置项的旧键（只读不写，见 legacy_key）
            other = missing.get("ifNonEmpty") or missing.get("ifTrue")
            check(other in by_key or other == legacy_key(s, by_key), f"规格：{key} 的 whenMissing 用了没有的键 {other}")
            for case in missing["cases"]:
                check(set(case["file"]) <= set(by_key) | {legacy_key(s, by_key)}, f"规格：{key} 的例子用了没有的键",
                      case["file"])
    for case in spec["readRules"]["cases"]["items"]:
        for key in case["expect"]:
            check(key in by_key and set(by_key[key]["platforms"]) == set(ENDS),
                  f"规格：readRules.cases 用的 {key} 不是三端都有的键")
    policy = spec["readRules"]["outOfRange"]
    for end in ENDS:
        check(policy.get(end) in ("default", "keep", "clamp"), f"规格：readRules.outOfRange 没写 {end} 或写错了",
              policy.get(end))

    bili = spec["translateBilibili"]
    ids = [m["id"] for m in bili["models"]]
    check(ids and ids[0] == bili["default"], "规格：translateBilibili.default 要是 models 的第一个", ids)
    check(len(ids) == len(set(ids)), "规格：translateBilibili.models 重复", ids)
    check(all(i.lower().startswith(bili["modelPrefix"].lower()) for i in ids),
          "规格：translateBilibili 的模型名都要以 modelPrefix 开头", ids)
    same(re.sub(r"^https?://", "", bili["url"]).split("/")[0], bili["host"], "规格：translateBilibili.host 是 url 的主机")
    check(all(bili["url"] != p["url"] for p in spec["translateProviders"]["items"]),
          "规格：哔哩哔哩不在 translateProviders 里（它是单独的引擎）")
    same([e["id"] for e in spec["translateEngines"]["items"]], ["local", "bilibili", "custom"],
         "规格：translateEngines 的顺序")

    pattern = re.compile(re.escape(pack["assetPrefix"]) + "(" + pack["versionPattern"] + ")"
                         + re.escape(pack["assetSuffix"]))
    for case in pack["cases"]["assetVersion"]:
        match = pattern.fullmatch(case["name"])
        same(match.group(1) if match else None, case["version"], f"规格：词库包文件名的例子 {case['name']}")
    check(len(pack["files"]) == len(set(pack["files"])), "规格：词库包的 files 重复")


# ---------------------------------------------------------------- 设置界面（Python）


def fake_gi():
    """够设置界面在顶层用的假 gi：require_version 什么都不做，gi.repository 里随便取的名字都是空类，
    调用它（比如类体里的 GObject.Property(...)）也只得到一个空类。"""

    class Stub(type):
        def __getattr__(cls, name):
            return Stub(name, (), {})

        def __call__(cls, *_args, **_kwargs):
            return Stub(cls.__name__, (), {})

    gi = types.ModuleType("gi")
    gi.require_version = lambda *_args: None
    repository = types.ModuleType("gi.repository")
    repository.__getattr__ = lambda name: Stub(name, (), {})
    gi.repository = repository
    return {"gi": gi, "gi.repository": repository}


def import_settings(home):
    for name in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"):
        os.environ[name] = os.path.join(home, name.lower())
    for name in ("ARCHTYPE_CUSTOM", "ARCHTYPE_LOG", "ARCHTYPE_TRANSLATE_KEY_FILE", "ARCHTYPE_VOICE_MODEL_DIR"):
        os.environ.pop(name, None)
    saved = {name: sys.modules.get(name) for name in ("gi", "gi.repository")}
    sys.modules.update(fake_gi())
    try:
        loader = importlib.machinery.SourceFileLoader("archtype_config", str(SETTINGS))
        module = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
        loader.exec_module(module)
    finally:
        for name, value in saved.items():
            if value is None:
                sys.modules.pop(name, None)
            else:
                sys.modules[name] = value
    return module


def read_settings_config(wc, home, entries):
    """把 entries 写成 archtype.conf，用设置界面的 read_config 读回来。"""
    path = os.path.join(home, "archtype.conf")
    with open(path, "w", encoding="utf-8") as f:
        f.write("".join(f"{key}={value}\n" for key, value in entries.items()))
    saved, wc.CONFIG_FILE = wc.CONFIG_FILE, path
    try:
        return wc.read_config()[0]
    finally:
        wc.CONFIG_FILE = saved


def read_settings_text(wc, home, text):
    """把 text 原样写成 archtype.conf，用设置界面的 read_config 读回来。"""
    path = os.path.join(home, "archtype.conf")
    with open(path, "w", encoding="utf-8") as f:
        f.write(text + "\n")
    saved, wc.CONFIG_FILE = wc.CONFIG_FILE, path
    try:
        return wc.read_config()[0]
    finally:
        wc.CONFIG_FILE = saved


def legacy_key(setting, by_key):
    """whenMissing 的 ifTrue 指着的、已经不是设置项的旧键（InputScheme 的 Shuangpin）：只在读文件时看，
    存盘时不写，文件里有的那行下次存盘就没了。没有是 None。"""
    other = (setting.get("whenMissing") or {}).get("ifTrue")
    return other if other and other not in by_key else None


def check_settings(spec, wc, home):
    mine = settings_for(spec, "settings")
    same_set(wc.DEFAULTS, [s["key"] for s in mine], "设置界面：DEFAULTS 的键")
    for s in mine:
        if s["key"] in wc.DEFAULTS:
            same(wc.DEFAULTS[s["key"]], default_for(s, "settings"), f"设置界面：{s['key']} 的默认值")
    by_key = {s["key"]: s for s in spec["settings"]}

    same(wc.RANGES, {s["key"]: (s["min"], s["max"]) for s in mine if s["type"] == "int"}, "设置界面：RANGES")
    same({k: list(v) for k, v in wc.ENUMS.items()},
         {s["key"]: enum_values(s) for s in mine if s["type"] == "enum"}, "设置界面：ENUMS（读文件时认的枚举值）")

    # 选项列表：(界面上的名字, 存盘名)
    lists = {"InputScheme": wc.INPUT_SCHEMES, "ShuangpinScheme": wc.SHUANGPIN_SCHEMES,
             "ShiftToggle": wc.SHIFT_TOGGLES,
             "InitialMode": wc.INITIAL_MODES, "ArrowKeys": wc.ARROW_KEYS,
             "SelectKeys": wc.SELECT_KEYS, "PunctuationStyle": wc.PUNCT_STYLES}
    for key, items in lists.items():
        same([value for _label, value in items], enum_values(by_key[key]), f"设置界面：{key} 的选项")
    same([(label, value) for label, value in wc.SHUANGPIN_SCHEMES],
         [(v["name"], v["value"]) for v in by_key["ShuangpinScheme"]["values"]], "设置界面：双拼方案的名字")
    same([(label, value) for label, value in wc.INPUT_SCHEMES],
         [(v["name"], v["value"]) for v in by_key["InputScheme"]["values"]], "设置界面：输入方案的名字")
    same([tuple(item) for item in wc.TRANSLATE_LANGUAGES],
         [(v["name"], v["value"], v["english"]) for v in by_key["TranslateTarget"]["values"]],
         "设置界面：TRANSLATE_LANGUAGES")
    same([tuple(item) for item in wc.TRANSLATE_PROVIDERS],
         [(p["name"], p["url"], p["model"]) for p in spec["translateProviders"]["items"]],
         "设置界面：TRANSLATE_PROVIDERS")
    same([tuple(item) for item in wc.TRANSLATE_ENGINES],
         [(e["name"], e["note"]) for e in spec["translateEngines"]["items"]], "设置界面：TRANSLATE_ENGINES")
    bili = spec["translateBilibili"]
    same((wc.BILIBILI_URL, wc.BILIBILI_HOST, wc.BILIBILI_MODEL_PREFIX, wc.BILIBILI_DEFAULT_MODEL, wc.BILIBILI_PRIVACY),
         (bili["url"], bili["host"], bili["modelPrefix"], bili["default"], bili["privacy"]),
         "设置界面：哔哩哔哩的地址、主机、模型前缀、默认模型、隐私说明")
    same([tuple(m) for m in wc.BILIBILI_MODELS], [(m["id"], m["name"]) for m in bili["models"]],
         "设置界面：BILIBILI_MODELS")
    same(wc.INDEX_TRANSLATE_PROMPT, {k: v for k, v in bili["prompt"].items() if not k.startswith("$")},
         "设置界面：INDEX_TRANSLATE_PROMPT")
    for item in by_key["TranslateTarget"]["values"]:
        for formal in (False, True):
            for source, chinese in ((" 明天见\n", True), ("See you", False)):
                same(wc.index_translate_prompt(source, item["value"], formal),
                     index_prompt(bili["prompt"], source, item["name"] if chinese else None, formal),
                     f"设置界面：Index-Translate 提示词（{item['value']}，{'正式' if formal else '聊天'}，{source.strip()}）")
    engine = {"local": 0, "bilibili": 1, "custom": 2}
    for values, want in (({"TranslateLocal": "True", "TranslateBaseUrl": bili["url"]}, "local"),
                         ({"TranslateLocal": "False", "TranslateBaseUrl": bili["url"]}, "bilibili"),
                         ({"TranslateLocal": "False", "TranslateBaseUrl": bili["url"] + "/chat/completions"}, "bilibili"),
                         ({"TranslateLocal": "False", "TranslateBaseUrl": "https://api.deepseek.com/v1"}, "custom"),
                         ({"TranslateLocal": "False", "TranslateBaseUrl": ""}, "custom")):
        same(wc.translate_engine(values), engine[want], f"设置界面：{values} 是「{want}」")
    same([value for _label, value in wc.EMOJI_KEYS], by_key["EmojiKey"]["presets"]["settings"],
         "设置界面：EMOJI_KEYS")
    same([value for _label, value in wc.VOICE_KEYS], by_key["VoiceKey"]["presets"]["settings"],
         "设置界面：VOICE_KEYS")
    same([value for _label, value in wc.TOGGLE_KEYS], by_key["ToggleKey"]["presets"]["settings"],
         "设置界面：TOGGLE_KEYS")
    same([value for _label, value in wc.TRANSLATE_MODE_KEYS], by_key["TranslateModeKey"]["presets"]["settings"],
         "设置界面：TRANSLATE_MODE_KEYS")
    same_set([key for key, _label in wc.FUZZY_GROUPS], [s["key"] for s in mine if s.get("group") == "fuzzy"],
             "设置界面：FUZZY_GROUPS 的键")

    # 读文件的规矩
    for s in mine:
        missing = s.get("whenMissing")
        for case in missing["cases"] if missing else ():
            same(read_settings_config(wc, home, case["file"])[s["key"]], file_text(case["expect"]),
                 f"设置界面：文件是 {case['file']} 时 {s['key']}")
    # 旧键：从只有旧键的文件读进来，改成每一个可选值（包括默认值）存盘，读回来是改的值，文件里没有旧键了
    for s in mine:
        old = legacy_key(s, by_key)
        if not old:
            continue
        for value in enum_values(s):
            path = os.path.join(home, "archtype.conf")
            with open(path, "w", encoding="utf-8") as f:
                f.write(f"{old}=True\n")
            saved, wc.CONFIG_FILE = wc.CONFIG_FILE, path
            try:
                values, extra = wc.read_config()
                wc.write_config({**values, s["key"]: value}, extra)
                again = wc.read_config()[0]
            finally:
                wc.CONFIG_FILE = saved
            with open(path, encoding="utf-8") as f:
                text = f.read()
            same(again[s["key"]], value, f"设置界面：{old}=True 的文件改成 {s['key']}={value} 存盘再读")
            check(f"\n{old}=" not in "\n" + text, f"设置界面：存盘以后文件里还有旧键 {old}", text)
    policy = spec["readRules"]["outOfRange"]["settings"]
    for s in mine:
        if s["type"] == "int":
            for raw, expect in out_of_range_cases(s, policy, "settings"):
                same(read_settings_config(wc, home, {s["key"]: raw})[s["key"]], expect,
                     f"设置界面：{s['key']}={raw} 读出来")
    for case in spec["readRules"]["cases"]["items"]:
        values = read_settings_text(wc, home, case["file"])
        for key, expect in case["expect"].items():
            same(values[key], expect, f"设置界面：文件是 {case['file']!r} 时 {key}")


def make_tar(path, members):
    """members：[(名字, 内容)]，内容是 None 的是目录。"""
    with tarfile.open(path, "w:gz") as tar:
        for name, text in members:
            info = tarfile.TarInfo(name)
            if text is None:
                info.type = tarfile.DIRTYPE
                tar.addfile(info)
            else:
                data = text.encode("utf-8")
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))


def try_install(wc, tmp, members, minimum):
    """装一个词库包，装上了返回 True，被拒（ValueError）返回 False。"""
    pack = os.path.join(tmp, "pack.tar.gz")
    folder = os.path.join(tmp, "dicts", "wanxiang")
    make_tar(pack, members)
    saved, wc.LEXICON_PACK_MIN = wc.LEXICON_PACK_MIN, minimum
    try:
        wc.install_lexicon_pack(pack, folder)
        return True
    except ValueError:
        return False
    finally:
        wc.LEXICON_PACK_MIN = saved
        wc.remove_lexicon_pack(folder)


class FakeResponse(io.BytesIO):
    def __init__(self, data):
        super().__init__(data)
        self.headers = {"Content-Length": str(len(data))}


def check_settings_lexicon(pack, wc, home):
    same(sorted(wc.LEXICON_PACK_FILES), sorted(pack["files"]), "设置界面：LEXICON_PACK_FILES")
    same(wc.LEXICON_PACK_MIN, pack["minEntries"], "设置界面：LEXICON_PACK_MIN")
    same(os.path.relpath(wc.WANXIANG_DIR, wc.DATA_DIR), pack["folder"], "设置界面：WANXIANG_DIR（在数据目录下）")
    same(os.path.relpath(wc.WANXIANG_LEXICON, wc.WANXIANG_DIR), "lexicon.tsv", "设置界面：WANXIANG_LEXICON")
    cases = pack["cases"]
    for case in cases["assetVersion"]:
        match = wc.WANXIANG_ASSET.fullmatch(case["name"])
        same(match.group(1) if match else None, case["version"], f"设置界面：词库包文件名 {case['name']}")
    for case in cases["pickAsset"]:
        found = wc.find_lexicon_asset({"assets": {name: f"u{i}" for i, name in enumerate(case["names"])}})
        same(found[0] if found else None, case["pick"], f"设置界面：从 {case['names']} 里挑词库包")

    # SHA256SUMS：download_updates 从假的发布页下（要的文件内容是空的）
    wanted = cases["checksums"]["wanted"]
    served = {}

    def fake_open(url, timeout=30):
        return FakeResponse(served[url])
    saved = wc.http_open, wc.UPDATE_DIR
    wc.http_open, wc.UPDATE_DIR = fake_open, os.path.join(home, "updates")
    try:
        for case in cases["checksums"]["cases"]:
            served.clear()
            served.update({"sums": case["text"].encode("utf-8"), "pack": b""})
            release = {"tag": "v9.9.9", "assets": {pack["checksumFile"]: "sums", wanted: "pack"}}
            try:
                wc.download_updates(release, [(wanted, "pack")], lambda *_a: None)
                ok = True
            except RuntimeError:
                ok = False
            same(ok, case["digest"] is not None, f"设置界面：{pack['checksumFile']} 是 {case['text']!r} 时装不装")
        # 能装的例子取到的校验值都得是空文件的（下载下来的内容是空的）
        for case in cases["checksums"]["cases"]:
            check(case["digest"] in (None, hashlib.sha256(b"").hexdigest()),
                  "规格：checksums 能装的例子的 digest 要是空文件的 SHA256", case["digest"])
    finally:
        wc.http_open, wc.UPDATE_DIR = saved

    with tempfile.TemporaryDirectory(dir=home) as tmp:
        lexicon = "ni\t你\n"
        for case in cases["entryName"]:
            raw, name = case["raw"], case["name"]
            members = [] if name == "lexicon.tsv" else [("lexicon.tsv", lexicon)]
            members.append((raw, None if name == "" else lexicon))
            same(try_install(wc, tmp, members, 1), name is not None, f"设置界面：包里有 {raw!r} 时装不装")
        for case in cases["lexicon"]["cases"]:
            members = [("lexicon.tsv", case["text"]), ("VERSION", "1\n")]
            count = case["count"]
            if count is None:
                same(try_install(wc, tmp, members, 0), False, f"设置界面：lexicon.tsv 是 {case['text']!r} 时不装")
            else:
                same(try_install(wc, tmp, members, count), True,
                     f"设置界面：lexicon.tsv 是 {case['text']!r} 时有 {count} 条（最少 {count} 条能装）")
                same(try_install(wc, tmp, members, count + 1), False,
                     f"设置界面：lexicon.tsv 是 {case['text']!r} 时有 {count} 条（最少 {count + 1} 条不装）")
        for i, case in enumerate(cases["installedVersion"]):
            folder = os.path.join(tmp, f"installed{i}")
            os.makedirs(folder)
            for name, text in case["files"].items():
                with open(os.path.join(folder, name), "w", encoding="utf-8") as f:
                    f.write(text)
            same(wc.lexicon_pack_version(folder), case["version"], f"设置界面：装好的词库包 {case['files']} 的版本")


# ---------------------------------------------------------------- 设置界面（settings-nsh）


def _ts_items(source, var_name):
    match = re.search(rf"export const {var_name}\b[^=]*=\s*\[(.*?)\];", source, re.S)
    if not match:
        return None
    return re.findall(r'value:\s*"([^"]*)"\s*,\s*title:\s*"([^"]*)"', match.group(1))


def check_settings_nsh(spec, pack):
    """对照跨平台 NSH 设置界面（settings-nsh/options.ts、App.tsx、src/lib.rs）。"""
    opts_path = SETTINGS_NSH / "options.ts"
    app_path = SETTINGS_NSH / "App.tsx"
    rust_path = SETTINGS_NSH / "src" / "lib.rs"
    opts = opts_path.read_text(encoding="utf-8")
    app = app_path.read_text(encoding="utf-8")
    rust = rust_path.read_text(encoding="utf-8")

    mine = settings_for(spec, "settings")
    mine_by_key = {s["key"]: s for s in mine}
    by_key = {s["key"]: s for s in spec["settings"]}

    # 1. 键集合覆盖：UI 中用到的 Config.get/set 和 fuzzyGroups 键必须都在规格里，且规格里每个 settings 键都有覆盖
    used_get = set(re.findall(r'Config\.get\("([A-Za-z0-9_]+)"\)', app))
    used_set = set(re.findall(r'Config\.set\("([A-Za-z0-9_]+)"', app))
    fuzzy_entries = re.findall(
        r'key:\s*"(Fuzzy[A-Za-z0-9_]+)"\s*,\s*label:\s*"[^"]+"\s*,\s*default:\s*(true|false)',
        opts,
    )
    fuzzy_keys = {k for k, _ in fuzzy_entries}
    ui_keys = used_get | used_set | fuzzy_keys
    rust_literals = set(re.findall(r'"([A-Z][A-Za-z0-9_]+)"', rust))
    covered_keys = ui_keys | (rust_literals & set(mine_by_key))
    same_set(covered_keys, mine_by_key.keys(), "settings-nsh：覆盖的设置项键集合")
    unknown_ui = sorted(ui_keys - set(mine_by_key))
    check(not unknown_ui, "settings-nsh：App.tsx/options.ts 引用了规格外或非 settings 平台的键", unknown_ui)

    # 2. 默认值对照（string / enum / int / bool / fuzzy）
    for match in re.finditer(r'Config\.get\("([A-Za-z0-9_]+)"\)\s*\|\|\s*"([^"]*)"', app):
        key, actual = match.group(1), match.group(2)
        if key in mine_by_key:
            same(actual, default_for(mine_by_key[key], "settings"), f"settings-nsh：{key} 的默认值")
    for match in re.finditer(r'boolOf\(Config\.get\("([A-Za-z0-9_]+)"\),\s*(true|false)\)', app):
        key, actual = match.group(1), "True" if match.group(2) == "true" else "False"
        if key in mine_by_key:
            same(actual, default_for(mine_by_key[key], "settings"), f"settings-nsh：{key} 的布尔默认值")
    for key, raw in fuzzy_entries:
        actual = "True" if raw == "true" else "False"
        if key in mine_by_key:
            same(actual, default_for(mine_by_key[key], "settings"), f"settings-nsh：模糊音 {key} 的默认值")

    # 3. 模糊音分组键集
    same_set(fuzzy_keys, [s["key"] for s in mine if s.get("group") == "fuzzy"], "settings-nsh：fuzzyGroups 的键")

    # 4. 枚举选项与快捷键预设（含顺序及中文名）
    enum_tables = {
        "CandidateLayout": "layoutItems",
        "ArrowKeys": "arrowKeyItems",
        "ShuangpinScheme": "shuangpinItems",
        "ShiftToggle": "shiftItems",
        "InitialMode": "initialModeItems",
        "WindowMode": "windowModeItems",
        "SelectKeys": "selectKeyItems",
        "PunctuationStyle": "punctStyleItems",
        "TranslateTarget": "translateTargetItems",
    }
    for key, var in enum_tables.items():
        items = _ts_items(opts, var)
        if check(items is not None, f"settings-nsh：options.ts 缺少 {var}"):
            same([v for v, _ in items], enum_values(by_key[key]), f"settings-nsh：{key}（{var}）的选项值")
            spec_names = [
                (v["value"], v["name"])
                for v in by_key[key]["values"]
                if isinstance(v, dict) and "name" in v
            ]
            if spec_names:
                same(items, spec_names, f"settings-nsh：{key}（{var}）的显示名")

    preset_tables = {
        "EmojiKey": "emojiKeyItems",
        "VoiceKey": "voiceKeyItems",
        "ToggleKey": "toggleKeyItems",
        "TranslateModeKey": "translateModeKeyItems",
    }
    for key, var in preset_tables.items():
        items = _ts_items(opts, var)
        if check(items is not None, f"settings-nsh：options.ts 缺少 {var}"):
            same([v for v, _ in items], by_key[key]["presets"]["settings"], f"settings-nsh：{key}（{var}）的预设")

    # 5. PageSize 控件范围
    ps = re.search(
        r'StepInput\s+value=\{pageSize\(\)\}\s+min=\{(\d+)\}\s+max=\{(\d+)\}',
        app,
        re.S,
    )
    if check(ps is not None, "settings-nsh：App.tsx 未找到 PageSize 的 StepInput 范围"):
        same((int(ps.group(1)), int(ps.group(2))), (by_key["PageSize"]["min"], by_key["PageSize"]["max"]),
             "settings-nsh：PageSize 范围")

    # 6. 翻译引擎、哔哩哔哩模型与服务商预设
    eng_items = _ts_items(opts, "translateEngineItems")
    if check(eng_items is not None, "settings-nsh：options.ts 缺少 translateEngineItems"):
        same(eng_items, [(e["id"], e["name"]) for e in spec["translateEngines"]["items"]],
             "settings-nsh：translateEngineItems")
    notes_match = re.search(r"export const translateEngineNotes\b[^=]*=\s*\{(.*?)\};", opts, re.S)
    if check(notes_match is not None, "settings-nsh：options.ts 缺少 translateEngineNotes"):
        notes = dict(re.findall(r'(\w+):\s*"([^"]*)"', notes_match.group(1)))
        same(notes, {e["id"]: e["note"] for e in spec["translateEngines"]["items"]},
             "settings-nsh：translateEngineNotes")

    bili = spec["translateBilibili"]
    url_match = re.search(r'export const BILIBILI_URL\s*=\s*"([^"]+)";', opts)
    same(url_match.group(1) if url_match else None, bili["url"], "settings-nsh：BILIBILI_URL")
    bili_models = _ts_items(opts, "biliModelItems")
    if check(bili_models is not None, "settings-nsh：options.ts 缺少 biliModelItems"):
        same(bili_models, [(m["id"], m["name"]) for m in bili["models"]], "settings-nsh：biliModelItems")
    check(f'"{bili["host"]}"' in rust, "settings-nsh/src/lib.rs：包含哔哩哔哩主机名", bili["host"])
    check(f'"{bili["default"]}"' in rust, "settings-nsh/src/lib.rs：包含哔哩哔哩默认模型", bili["default"])

    prov_match = re.search(r"export const translateProviders\s*=\s*\[(.*?)\];", opts, re.S)
    if check(prov_match is not None, "settings-nsh：options.ts 缺少 translateProviders"):
        provs = re.findall(
            r'title:\s*"([^"]*)"\s*,\s*base:\s*"([^"]*)"\s*,\s*model:\s*"([^"]*)"',
            prov_match.group(1),
        )
        same(provs, [(p["name"], p["url"], p["model"]) for p in spec["translateProviders"]["items"]],
             "settings-nsh：translateProviders")

    # 7. 共享 crate 复用与万象词库包契约（spec/lexicon-pack.json）
    cargo_toml = (SETTINGS_NSH / "Cargo.toml").read_text(encoding="utf-8")
    check("archtype-net" in cargo_toml, "settings-nsh/Cargo.toml：依赖共享 archtype-net")
    check("archtype-lexicon" in cargo_toml, "settings-nsh/Cargo.toml：依赖共享 archtype-lexicon")
    check("archtype_net::ini::" in rust, "settings-nsh/src/lib.rs：复用 archtype_net::ini 读写配置")
    check("archtype_net::expected_digest" in rust, "settings-nsh/src/lib.rs：复用 archtype_net::expected_digest")
    check("archtype_lexicon::install_pack" in rust, "settings-nsh/src/lib.rs：复用 archtype_lexicon::install_pack")
    lexicon_rs = LEXICON_RS.read_text(encoding="utf-8")
    check(f'/{pack["folder"]}' in lexicon_rs, "lexicon/src/lib.rs：万象词库目录与规格一致", pack["folder"])
    check(f'"{pack["assetPrefix"]}"' in lexicon_rs, "lexicon/src/lib.rs：万象词库前缀与规格一致", pack["assetPrefix"])
    check(f'"{pack["assetSuffix"]}"' in lexicon_rs, "lexicon/src/lib.rs：万象词库后缀与规格一致", pack["assetSuffix"])
    check(f'{pack["minEntries"]:_}' in lexicon_rs or str(pack["minEntries"]) in lexicon_rs,
          "lexicon/src/lib.rs：万象词库最低词条数与规格一致", pack["minEntries"])
    for fname in pack["files"]:
        check(f'"{fname}"' in lexicon_rs, f"lexicon/src/lib.rs：包含词库包白名单文件 {fname}")

    # 8. Windows 平台分支（settings-nsh/src/lib.rs）
    for fn_name in ("config_path", "install_source", "fcitx_running", "font_size", "set_font_size", "voice_devices"):
        fn_match = re.search(rf"pub fn {fn_name}\b[^{{]*\{{(.*?)\n    \}}", rust, re.S)
        if check(fn_match is not None, f"settings-nsh/src/lib.rs：存在 {fn_name}"):
            check("on_windows()" in fn_match.group(1), f"settings-nsh/src/lib.rs：{fn_name} 处理 Windows 平台分支")


# ---------------------------------------------------------------- Windows（win-rs + archtype-shell）


def check_windows(spec):
    """对照 Windows TSF 外壳（win-rs）及其共享配置实现（shell/src/config.rs）。"""
    shell_rs = SHELL_CONFIG.read_text(encoding="utf-8")
    win_cargo = (WIN_RS / "Cargo.toml").read_text(encoding="utf-8")

    # 1. win-rs 复用共享 archtype-shell 与 archtype-lexicon
    check("archtype-shell" in win_cargo, "win-rs/Cargo.toml：依赖共享 archtype-shell")
    check("archtype-lexicon" in win_cargo, "win-rs/Cargo.toml：依赖共享 archtype-lexicon")

    # 2. shell/src/config.rs KEYS 与 spec 中 windows 平台键集合完全一致
    keys_match = re.search(r"pub const KEYS:\s*\[&str;\s*\d+\]\s*=\s*\[(.*?)\];", shell_rs, re.S)
    if check(keys_match is not None, "Windows（archtype-shell）：在 shell/src/config.rs 找到 KEYS"):
        shell_keys = re.findall(r'"([A-Za-z0-9_]+)"', keys_match.group(1))
        win_spec = settings_for(spec, "windows")
        same_set(shell_keys, [s["key"] for s in win_spec], "Windows（archtype-shell）：KEYS 键集合")

    # 3. shell/src/config.rs 对整数范围采用 clamp（与 spec readRules.outOfRange.windows 一致）
    same(spec["readRules"]["outOfRange"]["windows"], "clamp", "Windows：readRules.outOfRange 为 clamp")
    by_key = {s["key"]: s for s in spec["settings"]}
    for key, low, high in (
        ("PageSize", by_key["PageSize"]["min"], by_key["PageSize"]["max"]),
        ("TranslateIdleMinutes", by_key["TranslateIdleMinutes"]["min"], by_key["TranslateIdleMinutes"]["max"]),
    ):
        check(f".clamp({low}, {high})" in shell_rs, f"Windows（archtype-shell）：{key} 夹紧范围 {low}..={high}")
    cfs_low, cfs_high = by_key["CandidateFontSize"]["min"], by_key["CandidateFontSize"]["max"]
    check(
        f".clamp({cfs_low}.0, {cfs_high}.0)" in shell_rs,
        f"Windows（archtype-shell）：CandidateFontSize 夹紧范围 {cfs_low}..={cfs_high}",
    )

    # 4. shell/src/config.rs 复用共享 archtype_net::ini，并验证 win-rs 引用的 Config 字段均存在
    check("archtype_net::ini::unquote" in shell_rs, "Windows（archtype-shell）：复用 archtype_net::ini::unquote")
    check("archtype_net::ini::set_key_in_file" in shell_rs, "Windows（archtype-shell）：复用 archtype_net::ini::set_key_in_file")
    struct_match = re.search(r"pub struct Config\s*\{(.*?)\n\}", shell_rs, re.S)
    if check(struct_match is not None, "Windows（archtype-shell）：找到 pub struct Config"):
        config_fields = set(re.findall(r"pub\s+([a-z0-9_]+)\s*:", struct_match.group(1)))
        config_methods = set(re.findall(r"pub fn\s+([a-z0-9_]+)\s*\(", shell_rs))
        valid_members = config_fields | config_methods
        win_src = "\n".join(p.read_text(encoding="utf-8") for p in sorted((WIN_RS / "src").rglob("*.rs")))
        used_members = set(re.findall(r"\bconfig\.([a-z][a-z0-9_]*)\b", win_src))
        # 排除本地非 Config 方法（如 clone）
        unknown = sorted(used_members - valid_members - {"clone"})
        check(not unknown, "Windows（win-rs）：访问的 config 字段/方法均定义在 archtype_shell::Config", unknown)


# ---------------------------------------------------------------- fcitx5 插件（C++）


def run_dump(exe, *args):
    result = subprocess.run([exe, *args], capture_output=True, text=True, timeout=30)
    if result.returncode != 0:
        raise SystemExit(f"{exe} {' '.join(args)} 失败：{result.stderr}")
    return json.loads(result.stdout)


def check_fcitx5(spec, exe):
    options = run_dump(exe)["options"]
    external = [o["key"] for o in options if o["type"] == "External"]
    same(external, spec["fcitx5External"]["keys"], "fcitx5：ExternalOption")
    options = {o["key"]: o for o in options if o["type"] != "External"}
    by_key = {s["key"]: s for s in spec["settings"]}
    mine = settings_for(spec, "fcitx5")
    same_set(options, [s["key"] for s in mine], "fcitx5：配置工具里列出的键")
    saved = run_dump(exe, "--load")["values"]
    same_set(saved, [s["key"] for s in mine], "fcitx5：ArchtypeConfig 存盘的键")
    for s in mine:
        key = s["key"]
        option = options.get(key)
        if option is None:
            continue
        same(FCITX_TYPES.get(option["type"], option["type"]), s["type"], f"fcitx5：{key} 的类型")
        same(option["default"], default_for(s, "fcitx5"), f"fcitx5：{key} 的默认值")
        if s["type"] == "int":
            same((option["min"], option["max"]), (str(s["min"]), str(s["max"])), f"fcitx5：{key} 的范围")
        if s["type"] == "enum":
            same(option["values"], enum_values(s), f"fcitx5：{key} 的可选值")
            names = [v["name"] for v in s["values"] if isinstance(v, dict) and "name" in v]
            if names:
                same(option["names"], names, f"fcitx5：{key} 的可选值的名字（EnumI18n）")

    for s in mine:
        missing = s.get("whenMissing")
        for case in missing["cases"] if missing else ():
            values = run_dump(exe, "--load", *(f"{k}={v}" for k, v in case["file"].items()))["values"]
            same(values.get(s["key"]), file_text(case["expect"]), f"fcitx5：文件是 {case['file']} 时 {s['key']}")
            # 存盘的值（插件存盘只写 ArchtypeConfig 里有的项）里没有旧键
            check(legacy_key(s, by_key) not in values, f"fcitx5：文件是 {case['file']} 时存盘还写了旧键 {legacy_key(s, by_key)}")
    policy = spec["readRules"]["outOfRange"]["fcitx5"]
    for s in mine:
        if s["type"] == "int":
            for raw, expect in out_of_range_cases(s, policy, "fcitx5"):
                values = run_dump(exe, "--load", f"{s['key']}={raw}")["values"]
                same(values.get(s["key"]), expect, f"fcitx5：{s['key']}={raw} 读出来")
    with tempfile.TemporaryDirectory() as tmp:
        path = os.path.join(tmp, "archtype.conf")
        for case in spec["readRules"]["cases"]["items"]:
            with open(path, "w", encoding="utf-8") as f:
                f.write(case["file"] + "\n")
            values = run_dump(exe, "--load-file", path)["values"]
            for key, expect in case["expect"].items():
                same(values.get(key), expect, f"fcitx5：文件是 {case['file']!r} 时 {key}")


def main(argv):
    fcitx5 = None
    if argv[:1] == ["--fcitx5"] and len(argv) == 2:
        fcitx5 = argv[1]
    elif argv:
        print(__doc__)
        return 2
    spec, pack = load_spec("config.json"), load_spec("lexicon-pack.json")
    check_spec(spec, pack)
    ends = "规格"
    # 新跨平台设置界面（settings-nsh）
    if (SETTINGS_NSH / "App.tsx").is_file():
        check_settings_nsh(spec, pack)
        ends += "、settings-nsh"
    # Windows 外壳（win-rs + archtype-shell）
    if SHELL_CONFIG.is_file() and (WIN_RS / "Cargo.toml").is_file():
        check_windows(spec)
        ends += "、Windows"
    # Python 设置界面已删（命令行在 cli/，图形界面在 settings-nsh）：只在它还在时对照它。
    if SETTINGS.is_file():
        with tempfile.TemporaryDirectory() as home:
            wc = import_settings(home)
            check_settings(spec, wc, home)
            check_settings_lexicon(pack, wc, home)
        ends += "、设置界面"
    if fcitx5:
        check_fcitx5(spec, fcitx5)
        ends += "、fcitx5 插件"
    if failures:
        print(f"设置契约对不上（{len(failures)} 处）。改的是设置项就先改 spec/，再让各端跟上：\n")
        for failure in failures:
            print(f"FAIL {failure}")
        return 1
    print(f"config contract ok（{ends}，{checked} 项）")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
