import { mount, setColorScheme, colorScheme, computed, signal, Image, Picker, Scroll, Text, View } from "nsh";
import { currentWindow } from "nsh/desktop";
import menuIcon from "./icons/menu.svg";
import minusIcon from "./icons/minus.svg";
import squareIcon from "./icons/square.svg";
import xIcon from "./icons/x.svg";
import settingsIcon from "./icons/settings.svg";
import keyboardIcon from "./icons/keyboard.svg";
import smileIcon from "./icons/smile.svg";
import micIcon from "./icons/mic.svg";
import languagesIcon from "./icons/languages.svg";
import bookIcon from "./icons/book-text.svg";
import chartIcon from "./icons/chart-column.svg";
import refreshIcon from "./icons/refresh-cw.svg";
import { AlertDialog, Button, Input, Popover, Select, Switch, TextView } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import { Config } from "archtype/native";
import { palette, setPalette, ui, type PaletteId } from "./theme";
import {
  BarRow, KeyCap, KeyChip, Metric, RatioChart, formatNumber, heatColor, kindColors, sourceColors,
} from "./charts";
import {
  Badge,
  Card,
  Divider,
  InputBox,
  PaletteChip,
  ProgressBar,
  RadioDot,
  Row,
  Section,
  SelectBox,
  SmallButton,
  StatusDot,
  StepInput,
  SubGroup,
  Toggle,
  WindowButton,
} from "./ui";
import {
  BILIBILI_URL, arrowKeyItems, biliModelItems, candidateShadeItems, candidateThemeItems,
  emojiKeyItems, engineOf,
  fuzzyGroups, initialModeItems, issuesUrl, layoutItems, macEmojiKeyItems, micDeviceChoices,
  providerIndexOf, providerItems, punctStyleItems, selectKeyItems, shiftItems, shuangpinItems,
  themeItems, tips, toggleKeyItems, translateEngineItems, translateEngineNotes,
  translateModeKeyItems, translateTargetItems, translateProviders, voiceKeyItems,
  windowModeItems, windowsEmojiKeyItems, withCurrentKey,
} from "./options";

const installGuideUrl = "https://github.com/Goway-Hui/ArchType/blob/main/docs/INSTALL.md";

const pages = ["常规", "输入", "表情", "语音", "翻译", "自定义词", "统计", "更新"];
const pageIcons = [
  settingsIcon,
  keyboardIcon,
  smileIcon,
  micIcon,
  languagesIcon,
  bookIcon,
  chartIcon,
  refreshIcon,
];


const platformName = Config.platform();
const isWindows = platformName === "windows";
const isMac = platformName === "macos";
const isLinux = !isWindows && !isMac;
const metaKeyLabel = isWindows ? "Win" : isMac ? "Cmd" : "Super";

const keySpecialNames: Record<string, string> = {
  Escape: "Esc",
  Backquote: "`",
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Comma: ",",
  Period: ".",
  Slash: "/",
  Backspace: "Backspace",
  Tab: "Tab",
  CapsLock: "Caps Lock",
  Enter: "Enter",
  ShiftLeft: "Shift",
  ShiftRight: "Shift",
  ControlLeft: "Ctrl",
  ControlRight: "Ctrl",
  AltLeft: "Alt",
  AltRight: "Alt",
  MetaLeft: metaKeyLabel,
  MetaRight: metaKeyLabel,
  ContextMenu: "Menu",
  Space: "Space",
  ArrowLeft: "左箭头",
  ArrowRight: "右箭头",
  ArrowUp: "上箭头",
  ArrowDown: "下箭头",
  Home: "Home",
  End: "End",
  PageUp: "Page Up",
  PageDown: "Page Down",
  Insert: "Insert",
  Delete: "Delete",
  NumLock: "Num Lock",
  NumpadEnter: "小键盘回车",
  NumpadAdd: "小键盘 +",
  NumpadSubtract: "小键盘 -",
  NumpadMultiply: "小键盘 *",
  NumpadDivide: "小键盘 /",
  NumpadDecimal: "小键盘 .",
  Fn: "Fn",
  IntlBackslash: "ISO \\",
  IntlRo: "ろ",
  IntlYen: "¥",
};

function keyLabel(code: string): string {
  if (code in keySpecialNames) return keySpecialNames[code];
  if (code.length === 4 && code.startsWith("Key")) return code[3];
  if (code.startsWith("Digit") && code.length === 6) return code[5];
  if (code.startsWith("Numpad") && code.length === 7 && code[6] >= "0" && code[6] <= "9") {
    return `小键盘 ${code[6]}`;
  }
  return code;
}

const kindNames: Record<string, string> = {
  han: "汉字",
  latin: "字母",
  number: "数字",
  punct: "标点",
  emoji: "emoji",
  other: "其他",
};

const sourceNames: Record<string, string> = {
  quanpin: "全拼",
  shuangpin: "双拼",
  wubi: "五笔",
  english: "英文",
  translate: "互译",
};

const schemeNames: Record<string, string> = {
  quanpin: "全拼",
  shuangpin: "双拼",
  ziranma: "自然码",
  xiaohe: "小鹤双拼",
  microsoft: "微软双拼",
  sogou: "搜狗双拼",
  abc: "智能 ABC",
  ziguang: "紫光双拼",
  pinyinjiajia: "拼音加加",
};

const keyboardRows: { code: string | null; label: string; weight: number }[][] = [
  [
    { code: "Escape", label: "Esc", weight: 1 },
    { code: null, label: "", weight: 1 },
    { code: "F1", label: "F1", weight: 1 },
    { code: "F2", label: "F2", weight: 1 },
    { code: "F3", label: "F3", weight: 1 },
    { code: "F4", label: "F4", weight: 1 },
    { code: null, label: "", weight: 0.5 },
    { code: "F5", label: "F5", weight: 1 },
    { code: "F6", label: "F6", weight: 1 },
    { code: "F7", label: "F7", weight: 1 },
    { code: "F8", label: "F8", weight: 1 },
    { code: null, label: "", weight: 0.5 },
    { code: "F9", label: "F9", weight: 1 },
    { code: "F10", label: "F10", weight: 1 },
    { code: "F11", label: "F11", weight: 1 },
    { code: "F12", label: "F12", weight: 1 },
  ],
  [
    { code: "Backquote", label: "`", weight: 1 },
    { code: "Digit1", label: "1", weight: 1 },
    { code: "Digit2", label: "2", weight: 1 },
    { code: "Digit3", label: "3", weight: 1 },
    { code: "Digit4", label: "4", weight: 1 },
    { code: "Digit5", label: "5", weight: 1 },
    { code: "Digit6", label: "6", weight: 1 },
    { code: "Digit7", label: "7", weight: 1 },
    { code: "Digit8", label: "8", weight: 1 },
    { code: "Digit9", label: "9", weight: 1 },
    { code: "Digit0", label: "0", weight: 1 },
    { code: "Minus", label: "-", weight: 1 },
    { code: "Equal", label: "=", weight: 1 },
    { code: "Backspace", label: "Backspace", weight: 2 },
  ],
  [
    { code: "Tab", label: "Tab", weight: 1.5 },
    { code: "KeyQ", label: "Q", weight: 1 },
    { code: "KeyW", label: "W", weight: 1 },
    { code: "KeyE", label: "E", weight: 1 },
    { code: "KeyR", label: "R", weight: 1 },
    { code: "KeyT", label: "T", weight: 1 },
    { code: "KeyY", label: "Y", weight: 1 },
    { code: "KeyU", label: "U", weight: 1 },
    { code: "KeyI", label: "I", weight: 1 },
    { code: "KeyO", label: "O", weight: 1 },
    { code: "KeyP", label: "P", weight: 1 },
    { code: "BracketLeft", label: "[", weight: 1 },
    { code: "BracketRight", label: "]", weight: 1 },
    { code: "Backslash", label: "\\", weight: 1.5 },
  ],
  [
    { code: "CapsLock", label: "Caps Lock", weight: 1.75 },
    { code: "KeyA", label: "A", weight: 1 },
    { code: "KeyS", label: "S", weight: 1 },
    { code: "KeyD", label: "D", weight: 1 },
    { code: "KeyF", label: "F", weight: 1 },
    { code: "KeyG", label: "G", weight: 1 },
    { code: "KeyH", label: "H", weight: 1 },
    { code: "KeyJ", label: "J", weight: 1 },
    { code: "KeyK", label: "K", weight: 1 },
    { code: "KeyL", label: "L", weight: 1 },
    { code: "Semicolon", label: ";", weight: 1 },
    { code: "Quote", label: "'", weight: 1 },
    { code: "Enter", label: "Enter", weight: 2.25 },
  ],
  [
    { code: "ShiftLeft", label: "Shift", weight: 2.25 },
    { code: "KeyZ", label: "Z", weight: 1 },
    { code: "KeyX", label: "X", weight: 1 },
    { code: "KeyC", label: "C", weight: 1 },
    { code: "KeyV", label: "V", weight: 1 },
    { code: "KeyB", label: "B", weight: 1 },
    { code: "KeyN", label: "N", weight: 1 },
    { code: "KeyM", label: "M", weight: 1 },
    { code: "Comma", label: ",", weight: 1 },
    { code: "Period", label: ".", weight: 1 },
    { code: "Slash", label: "/", weight: 1 },
    { code: "ShiftRight", label: "Shift", weight: 2.75 },
  ],
  [
    { code: "ControlLeft", label: "Ctrl", weight: 1.25 },
    { code: "MetaLeft", label: metaKeyLabel, weight: 1.25 },
    { code: "AltLeft", label: isMac ? "Option" : "Alt", weight: 1.25 },
    { code: "Space", label: "Space", weight: 6.25 },
    { code: "AltRight", label: isMac ? "Option" : "Alt", weight: 1.25 },
    { code: "MetaRight", label: metaKeyLabel, weight: 1.25 },
    { code: "ContextMenu", label: "Menu", weight: 1.25 },
    { code: "ControlRight", label: "Ctrl", weight: 1.25 },
  ],
];

const keyboardCodes = new Set(
  keyboardRows.flatMap((row) => row.map((key) => key.code).filter((code): code is string => code !== null)),
);

function maxKeyCount(keys: Record<string, number>): number {
  return Math.max(1, ...Object.values(keys));
}

function otherKeys(keys: Record<string, number>): { label: string; count: number }[] {
  return Object.entries(keys)
    .filter(([code]) => !keyboardCodes.has(code))
    .sort((a, b) => b[1] - a[1])
    .map(([code, count]) => ({ label: keyLabel(code), count }));
}









interface StatsDay {
  chars?: number;
  activeMs?: number;
  keys?: Record<string, number>;
  sources?: Record<string, number>;
  schemes?: Record<string, number>;
  kinds?: Record<string, number>;
  selections?: number[];
  beyond?: number;
}

interface StatsSummary {
  todayChars: number;
  totalChars: number;
  todayActive: number;
  totalActive: number;
  todayReadable: number;
  totalReadable: number;
  todaySpeed: number;
  avgSpeed: number;
  bestChars: number;
  bestDay: string;
  fastestSpeed: number;
  fastestDay: string;
  streak: number;
  longest: number;
  recordedDays: number;
  totalKeys: number;
  keys: Record<string, number>;
  kinds: Record<string, number>;
  todayKinds: Record<string, number>;
  sources: Record<string, number>;
  todaySources: Record<string, number>;
  schemes: Record<string, number>;
  todaySchemes: Record<string, number>;
  selections: number[];
  todaySelections: number[];
  beyond: number;
  todayBeyond: number;
  recent: { day: string; chars: number }[];
}

interface StatsFile {
  days?: Record<string, StatsDay>;
}

function isStatsFile(value: unknown): value is StatsFile {
  return typeof value === "object" && value !== null && "days" in value;
}

function parseStats(text: string): StatsFile {
  if (!text) return {};
  try {
    const value: unknown = JSON.parse(text);
    return isStatsFile(value) ? value : {};
  } catch {
    return {};
  }
}

function addCounts(target: Record<string, number>, source?: Record<string, number>): void {
  for (const [name, count] of Object.entries(source ?? {})) {
    target[name] = (target[name] ?? 0) + count;
  }
}

function readableOf(day: StatsDay | undefined): number {
  const kinds = day?.kinds ?? {};
  return (kinds.han ?? 0) + (kinds.latin ?? 0);
}

function shiftDay(key: string, offset: number): string {
  const [year, month, day] = key.split("-").map(Number);
  return dayKey(new Date(year, month - 1, day + offset));
}

function summarizeStats(days: Record<string, StatsDay>, today: string): StatsSummary {
  const recorded = Object.keys(days).sort();
  const day = days[today] ?? {};
  const keys: Record<string, number> = {};
  const kinds: Record<string, number> = {};
  const sources: Record<string, number> = {};
  const schemes: Record<string, number> = {};
  const selections = [0, 0, 0, 0, 0, 0, 0, 0, 0];
  let totalChars = 0;
  let totalActive = 0;
  let totalReadable = 0;
  let totalKeys = 0;
  let beyond = 0;
  let bestChars = 0;
  let bestDay = "";
  let fastestSpeed = 0;
  let fastestDay = "";
  for (const key of recorded) {
    const value = days[key] ?? {};
    const chars = value.chars ?? 0;
    const active = value.activeMs ?? 0;
    const readable = readableOf(value);
    totalChars += chars;
    totalKeys += Object.values(value.keys ?? {}).reduce((sum, count) => sum + count, 0);
    if (active > 0) {
      totalActive += active;
      totalReadable += readable;
    }
    if (chars > bestChars) {
      bestChars = chars;
      bestDay = key;
    }
    if (active >= 60000) {
      const cpm = readable / (active / 60000);
      if (cpm > fastestSpeed) {
        fastestSpeed = cpm;
        fastestDay = key;
      }
    }
    addCounts(keys, value.keys);
    addCounts(kinds, value.kinds);
    addCounts(sources, value.sources);
    addCounts(schemes, value.schemes);
    (value.selections ?? []).forEach((count, index) => {
      if (index < 9) selections[index] += count;
    });
    beyond += value.beyond ?? 0;
  }
  const present = new Set(recorded);
  let cursor = present.has(today) ? today : shiftDay(today, -1);
  let streak = 0;
  while (present.has(cursor)) {
    streak += 1;
    cursor = shiftDay(cursor, -1);
  }
  let longest = 0;
  let run = 0;
  let previous = "";
  for (const key of recorded) {
    run = previous !== "" && shiftDay(previous, 1) === key ? run + 1 : 1;
    longest = Math.max(longest, run);
    previous = key;
  }
  const recent: { day: string; chars: number }[] = [];
  for (let offset = 29; offset >= 0; offset -= 1) {
    const key = shiftDay(today, -offset);
    recent.push({ day: key, chars: days[key]?.chars ?? 0 });
  }
  const todayActive = day.activeMs ?? 0;
  const todayReadable = readableOf(day);
  const todayChars = day.chars ?? 0;
  return {
    todayChars,
    totalChars,
    todayActive,
    totalActive,
    todayReadable,
    totalReadable,
    todaySpeed: todayActive > 0 ? Math.round(todayReadable / (todayActive / 60000)) : 0,
    avgSpeed: totalActive > 0 ? Math.round(totalReadable / (totalActive / 60000)) : 0,
    bestChars,
    bestDay,
    fastestSpeed: Math.round(fastestSpeed),
    fastestDay,
    streak,
    longest,
    recordedDays: recorded.length,
    totalKeys,
    keys,
    kinds,
    todayKinds: day.kinds ?? {},
    sources,
    todaySources: day.sources ?? {},
    schemes,
    todaySchemes: day.schemes ?? {},
    selections,
    todaySelections: day.selections ?? [],
    beyond,
    todayBeyond: day.beyond ?? 0,
    recent,
  };
}

function versionNewer(candidate: string, installed: string): boolean {
  const parse = (text: string) =>
    text
      .trim()
      .replace(/^[vV]/, "")
      .split("-")[0]
      .match(/\d+/g)
      ?.map(Number) ?? [];
  const left = parse(candidate);
  const right = parse(installed);
  for (let i = 0; i < Math.max(left.length, right.length); i += 1) {
    const a = left[i] ?? 0;
    const b = right[i] ?? 0;
    if (a !== b) return a > b;
  }
  return false;
}

function humanSize(bytes: number): string {
  return bytes >= 1e9 ? `${(bytes / 1e9).toFixed(2)} GB` : `${Math.round(bytes / 1e6)} MB`;
}

/// 界面主题偏好："system" / "light" / "dark"。
function schemeOf(value: string): "light" | "dark" | "system" {
  if (value === "light") return "light";
  if (value === "dark") return "dark";
  return "system";
}

function shiftLabel(key: string): string {
  if (key === "Shift_L") return "左 Shift";
  if (key === "Shift_R") return "右 Shift";
  return key;
}

/// 下载按钮的文字：忙时是「取消」，装好了是「删除」，否则「下载」。
function downloadButtonTitle(busy: boolean, installed: boolean): string {
  if (busy) return "取消";
  return installed ? "删除" : "下载";
}



function formatActive(milliseconds: number): string {
  if (milliseconds <= 0) return "0 分";
  const minutes = Math.floor(milliseconds / 60000);
  if (minutes === 0) return `${Math.max(1, Math.round(milliseconds / 1000))} 秒`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  if (hours === 0) return `${rest} 分`;
  return rest === 0 ? `${hours} 小时` : `${hours} 小时 ${rest} 分`;
}

function dayKey(date: Date): string {
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${date.getFullYear()}-${month}-${day}`;
}

function boolOf(value: string, fallback: boolean): boolean {
  if (value === "True") return true;
  if (value === "False") return false;
  return fallback;
}

let voicePollStarted = false;

function App() {
  // 窗口引用要在渲染时取:回调里再调 currentWindow() 会抛 "call it while rendering"。
  const win = currentWindow();
  // 外壳或命令行（archtype-config --page <页>）打开设置时带 --page
  const startPage = (() => {
    const names: Record<string, string> = {
      general: "常规",
      input: "输入",
      emoji: "表情",
      voice: "语音",
      translate: "翻译",
      words: "自定义词",
      stats: "统计",
      update: "更新",
    };
    const index = pages.indexOf(names[Config.initialPage()] ?? "");
    return index >= 0 ? index : 0;
  })();
  const current = signal(startPage);

  const layout = signal(Config.get("CandidateLayout") || "Horizontal");
  const parsedPageSize = Number(Config.get("PageSize"));
  const pageSize = signal(
    Number.isFinite(parsedPageSize) && parsedPageSize >= 3 && parsedPageSize <= 9
      ? Math.round(parsedPageSize)
      : 9,
  );
  const theme = signal(Config.stateGet("theme") || "system");
  const detectCandidateTheme = (): "blue" | "pink" | "default" => {
    const t = Config.classicuiGet("Theme") || "";
    const d = Config.classicuiGet("DarkTheme") || "";
    if (t.startsWith("archtype-pink") || d.startsWith("archtype-pink")) return "pink";
    if (t.startsWith("archtype") || d.startsWith("archtype")) return "blue";
    return "default";
  };
  const candidateTheme = signal<"blue" | "pink" | "default">(detectCandidateTheme());
  // 候选框自己的深浅色,和设置界面的主题互不影响。
  const candidateShade = signal(Config.stateGet("candidateShade") || "system");
  const fontSize = signal(Number(Config.fontSize() || "10"));
  const inputScheme = signal(Config.initialInputScheme() || "Quanpin");
  const shuangpin = signal(Config.get("ShuangpinScheme") || "Ziranma");
  const typo = signal(boolOf(Config.get("TypoCorrection"), true));
  const shiftToggle = signal(Config.get("ShiftToggle") || "Both");
  const shiftConflicts = signal(isLinux ? Config.shiftConflicts() : "");
  const shiftFreed = signal(isLinux ? Config.shiftFreeState() : "");
  const shiftFreeOnState = signal(shiftFreed() !== "");
  const shiftConflictVisible = computed(
    () => isLinux && shiftToggle() !== "Off" && (shiftConflicts() !== "" || shiftFreed() !== ""),
  );
  const shiftConflictText = computed(() => {
    const names = shiftConflicts()
      .split("\n")
      .map((line) => line.split("=")[1] ?? "")
      .filter((key) => key !== "")
      .map(shiftLabel);
    const unique = Array.from(new Set(names));
    return unique.length > 0 ? `${unique.join("、")} 已被 fcitx5 的「临时切换输入法」占用` : "";
  });
  const autoPair = signal(boolOf(Config.get("AutoPairPunct"), false));
  const fuzzyOn = signal(boolOf(Config.get("Fuzzy"), false));
  const fuzzy = signal<Record<string, boolean>>(
    Object.fromEntries(fuzzyGroups.map((group) => [group.key, boolOf(Config.get(group.key), group.default)])),
  );
  const emojiSuggest = signal(boolOf(Config.get("EmojiSuggest"), true));
  const defaultEmojiKey = isLinux ? "Super+period" : "Control+period";
  // 显式写了 EmojiKey=（不用快捷键）时保留空串，不要回退成默认快捷键
  const emojiKey = signal(Config.hasKey("EmojiKey") ? Config.get("EmojiKey") : defaultEmojiKey);
  const emojiKeyPresets = isWindows
    ? windowsEmojiKeyItems
    : isMac
      ? macEmojiKeyItems
      : emojiKeyItems;
  const voiceOn = signal(boolOf(Config.get("Voice"), true));
  const voiceKey = signal(Config.get("VoiceKey") || "Alt_R");
  const platformVoiceKeyItems = isMac
    ? voiceKeyItems.filter((item) => item.value !== "Menu")
    : voiceKeyItems;
  const voiceCopy = signal(boolOf(Config.get("VoiceCopy"), false));
  const micDevice = signal(Config.get("MicDevice") || "");
  const voiceModel = signal(Config.voiceModel());
  const translateOn = signal(boolOf(Config.get("Translate"), false));
  const translateBase = signal(Config.get("TranslateBaseUrl") || "");
  // spec: TranslateLocal 缺失时，若已配 TranslateBaseUrl 则默认 false（在线服务），否则默认 true（本地）
  const translateLocal = signal(
    Config.hasKey("TranslateLocal")
      ? boolOf(Config.get("TranslateLocal"), true)
      : translateBase().trim() === "",
  );
  const translateLlamaServer = signal(Config.get("TranslateLlamaServer") || "");
  const localDownloadSupported = Config.localDownloadSupported();
  const translateTarget = signal(Config.get("TranslateTarget") || "en");
  const customWords = signal(Config.customWords());
  const translateModel = signal(Config.get("TranslateModel") || "");
  // 自定义引擎自己的地址 / 模型:切到哔哩哔哩或本地时留着,切回来照原样写回(旧版同此)。
  const customBase = signal(
    (Config.get("TranslateBaseUrl") || "").includes("index-translate.bilibili.com")
      ? ""
      : Config.get("TranslateBaseUrl") || "",
  );
  const customModel = signal(
    (Config.get("TranslateBaseUrl") || "").includes("index-translate.bilibili.com")
      ? ""
      : Config.get("TranslateModel") || "",
  );
  const keyVisible = signal(false);
  const modelsOpen = signal(false);
  const modelsText = signal("");
  const modelsLoading = signal(false);
  const modelSearch = signal("");
  const loadModels = () => {
    modelsLoading.set(true);
    modelsText.set("");
    // 同步网络调用会卡住界面一瞬:让出一帧再拉。
    setTimeout(() => {
      modelsText.set(Config.translateModels(translateBase(), translateKey()));
      modelsLoading.set(false);
    }, 16);
  };
  const translateFormal = signal(boolOf(Config.get("TranslateFormal"), false));
  const translateKey = signal(Config.translateKey());
  const translateProvider = signal(providerIndexOf(Config.get("TranslateBaseUrl") || ""));
  const testState = signal("");
  const customWord = signal("");
  const customPinyin = signal("");
  const customMessage = signal("");
  const customSearch = signal("");
  const customPinyinEdited = signal(false);
  const voiceState = signal(Config.voiceDownloadState());
  const voiceProgress = signal(Config.voiceDownloadProgress());
  const voicePartial = signal(Config.voicePartialBytes());
  const downloadPulse = signal(0);
  const parseDownloadPercent = (progressText: string, state: string): number | null => {
    if (state === "verifying") return 100;
    if (state !== "downloading") return null;
    const [doneText, totalText] = progressText.split("/");
    const done = Number(doneText) || 0;
    const total = Number(totalText) || 0;
    return total > 0 ? Math.min(100, Math.round((done / total) * 100)) : null;
  };
  const voiceBusy = computed(
    () =>
      voiceState().startsWith("downloading") ||
      voiceState().startsWith("verifying") ||
      voiceState().startsWith("extracting"),
  );
  const voiceProgressPercent = computed(() => parseDownloadPercent(voiceProgress(), voiceState()));
  const localMissing = signal(Config.localMissing());
  const localState = signal(Config.localDownloadState());
  const localProgress = signal(Config.localDownloadProgress());
  const localBusy = computed(() => localState().startsWith("downloading") || localState().startsWith("installing"));
  const localProgressPercent = computed(() => parseDownloadPercent(localProgress(), localState()));
  const localSubtitle = computed(() => {
    const state = localState();
    const [doneText, totalText] = localProgress().split("/");
    const done = Number(doneText) || 0;
    const total = Number(totalText) || 0;
    if (state === "downloading" && total > 0) {
      return `正在下载模型：${humanSize(done)} / ${humanSize(total)}（${Math.floor((done * 100) / total)}%）`;
    }
    if (state === "downloading") return "正在连接…";
    if (state === "installing") return "正在安装运行程序…";
    if (state === "done") return "已完成";
    if (state.startsWith("error:")) return `没下载好：${state.slice(6)}`;
    if (localMissing() === "ready") return "模型和运行程序都已就绪";
    const missing = localMissing();
    if (missing === "model") return "还差模型（约 1.1 GB）";
    if (missing === "llama") {
      return localDownloadSupported
        ? "还差运行程序（约 23 MB）"
        : "模型已就绪；当前平台请先安装 llama.cpp 并填写下方 llama-server 路径或加入 PATH";
    }
    return localDownloadSupported
      ? "要下载模型（约 1.1 GB）和运行程序（约 23 MB），翻译时占 1.5 GB 左右内存"
      : "当前平台暂无内置 llama-server 下载包，请先安装 llama.cpp 并填写下方路径或加入 PATH，再下载模型（约 1.1 GB）";
  });
  const voiceModelSubtitle = computed(() => {
    const state = voiceState();
    const [doneText, totalText] = voiceProgress().split("/");
    const done = Number(doneText) || 0;
    const total = Number(totalText) || 0;
    if (state === "downloading" && total > 0) {
      return `正在下载：${humanSize(done)} / ${humanSize(total)}（${Math.floor((done * 100) / total)}%）`;
    }
    if (state === "downloading") return "正在连接…";
    if (state === "verifying") return "正在校验…";
    if (state === "extracting") return "正在解包…";
    if (state === "done") return "已完成";
    if (state.startsWith("error:")) return `没下载好：${state.slice(6)}`;
    if (voiceModel()) return "已下载";
    const partial = Number(voicePartial()) || 0;
    if (partial > 0) return `下了 ${humanSize(partial)} / ${humanSize(102920639)}，可以接着下`;
    return "在本机识别，录音不上传。要下载 102.9 MB，解开后约 130 MB";
  });
  const checkUpdate = signal(boolOf(Config.get("CheckUpdate"), true));
  const betaUpdates = signal(boolOf(Config.get("BetaUpdates"), false));
  const updateNotes = signal("");
  const updateTag = signal("");
  const updateTitle = computed(() => (updateTag() ? `有新版本 ${updateTag()}` : "最新版本"));
  const updateSource = Config.installSource();
  const updateState = signal("");
  const updateUrl = signal("");

  if (!voicePollStarted) {
    voicePollStarted = true;
    setInterval(() => {
      const state = Config.voiceDownloadState();
      voiceState.set(state);
      voiceProgress.set(Config.voiceDownloadProgress());
      voicePartial.set(Config.voicePartialBytes());
      const local = Config.localDownloadState();
      localState.set(local);
      if (lexiconBusy()) {
        lexiconBusyState.set(Config.lexiconDownloadState());
        lexiconProgress.set(Config.lexiconDownloadProgress());
        if (Config.lexiconDownloadState().startsWith("done:")) refreshLexicon();
      }
      localProgress.set(Config.localDownloadProgress());
      if (voiceBusy() || lexiconBusy() || localBusy()) {
        downloadPulse.set(downloadPulse() + 1);
      }
      if (local === "done") localMissing.set(Config.localMissing());
      if (state === "done") voiceModel.set(Config.voiceModel());
    }, 500);
  }

  const statsRaw = signal(Config.stats());
  const statsTab = signal("keys");
  const typingStats = signal(boolOf(Config.get("TypingStats"), false));
  const clearState = signal("");
  const summary = computed(() =>
    summarizeStats(parseStats(statsRaw()).days ?? {}, dayKey(new Date())),
  );
  const trendPeak = computed(() =>
    Math.max(0, ...summary().recent.map((day) => day.chars)),
  );
  const trendTotal = computed(() =>
    summary().recent.reduce((sum, day) => sum + day.chars, 0),
  );
  // 方案页:全拼和五笔来自 sources,其余是 schemes 里的双拼方案(旧版顺序,没用过的也列)。
  const schemeChart = computed(() => {
    const rows = [
      { label: "全拼", value: summary().sources["quanpin"] ?? 0 },
      { label: "五笔", value: summary().sources["wubi"] ?? 0 },
      ...["ziranma", "xiaohe", "microsoft", "sogou", "abc", "ziguang", "pinyinjiajia"].map(
        (key) => ({ label: schemeNames[key], value: summary().schemes[key] ?? 0 }),
      ),
    ];
    const total = Math.max(1, rows.reduce((sum, row) => sum + row.value, 0));
    return { rows, total };
  });
  // 今日候选:与累计页同一套条形,没有记录时补 9 个 0 的空行留给占位判断。
  const todayRankChart = computed(() => {
    const source = summary().todaySelections;
    const ranks = source.length > 0 ? source : [0, 0, 0, 0, 0, 0, 0, 0, 0];
    const beyond = summary().todayBeyond;
    const total = ranks.reduce((sum, count) => sum + count, 0) + beyond;
    const maximum = Math.max(1, ...ranks, beyond);
    return { ranks, beyond, total, maximum };
  });
  // 候选页:各名次与「超过候选数」的命中次数。
  const rankChart = computed(() => {
    const ranks = summary().selections;
    const beyond = summary().beyond;
    const total = ranks.reduce((sum, count) => sum + count, 0) + beyond;
    const maximum = Math.max(1, ...ranks, beyond);
    return { ranks, beyond, total, maximum };
  });

  const shuangpinShowKeys = signal(boolOf(Config.get("ShuangpinShowKeys"), false));
  const shuangpinAbbrev = signal(boolOf(Config.get("ShuangpinAbbrev"), true));
  const wubiAutoCommit = signal(boolOf(Config.get("WubiAutoCommit"), true));
  const wubiHint = signal(boolOf(Config.get("WubiHint"), true));
  const initialMode = signal(Config.get("InitialMode") || "Chinese");
  const windowMode = signal(Config.get("WindowMode") || "Same");
  const toggleKey = signal(Config.get("ToggleKey"));
  const translateModeKey = signal(Config.get("TranslateModeKey"));
  const traditional = signal(boolOf(Config.get("Traditional"), false));
  const rareChars = signal(boolOf(Config.get("RareExtChars"), false));
  const punctStyle = signal(Config.get("PunctuationStyle") || "Fullwidth");
  const dateTime = signal(boolOf(Config.get("DateTime"), true));
  const calculator = signal(boolOf(Config.get("Calculator"), true));
  const toolbar = signal(boolOf(Config.get("Toolbar"), true));
  const clipboardHistory = signal(boolOf(Config.get("ClipboardHistory"), false));
  const selectKeys = signal(Config.get("SelectKeys") || "Off");
  const pickChar = signal(boolOf(Config.get("PickChar"), true));
  const association = signal(boolOf(Config.get("Association"), false));
  const autoSpace = signal(boolOf(Config.get("AutoSpace"), false));
  const autoSpaceLetters = signal(boolOf(Config.get("AutoSpaceLetters"), true));
  const autoSpaceDigits = signal(boolOf(Config.get("AutoSpaceDigits"), true));
  const calcHint = computed(() =>
    inputScheme() === "Shuangpin" || inputScheme() === "Wubi86"
      ? `${inputScheme() === "Shuangpin" ? "双拼" : "五笔"}时打大写 V：V1+2*3 → 7`
      : "v1+2*3 → 7",
  );
  const toolbarHint = computed(() =>
    inputScheme() === "Shuangpin" || inputScheme() === "Wubi86"
      ? `${inputScheme() === "Shuangpin" ? "双拼" : "五笔"}时不可用`
      : "打 v 再按空格：剪贴板、常用语、符号、表情",
  );
  const arrowKeys = signal(Config.get("ArrowKeys") || "Candidates");
  const pageKeysOpen = signal(false);
  const tipsOpen = signal(false);
  const arrowKeysHint = computed(() => {
    if (arrowKeys() === "Caret") return "↑ ↓ 选词，← → 在拼音里移动光标";
    return layout() === "Vertical" ? "↑ ↓ 选词，← → 翻页" : "← → 选词，↑ 上一页，↓ 展开更多候选";
  });
  const fcitxRunning = signal(isLinux ? Config.fcitxRunning() : true);
  const fcitxStatus = computed(() => {
    if (isWindows) return "ArchType 拼音（Windows TSF）";
    if (isMac) return "ArchType 拼音（macOS）";
    return fcitxRunning() ? "fcitx5 正在运行" : "fcitx5 没在运行";
  });
  const fcitxHint = computed(() => {
    if (isWindows) return "改完自动热重载（切词库与整句模型也在后台自动生效）";
    if (isMac) return "改完自动热重载（切词库与整句模型也在后台自动生效）";
    return fcitxRunning()
      ? "ArchType 已加载，改了设置会自动生效"
      : "在桌面设置里让 fcitx5 启动后再打字";
  });
  const keysMinus = signal(boolOf(Config.get("PageKeysMinusEqual"), true));
  const keysBracket = signal(boolOf(Config.get("PageKeysBracket"), false));
  const keysComma = signal(boolOf(Config.get("PageKeysCommaPeriod"), false));
  const keysTab = signal(boolOf(Config.get("PageKeysTab"), false));

  const setShiftFree = (on: boolean) => {
    const result = on ? Config.shiftFreeOn() : Config.shiftFreeOff();
    if (result === "memory") {
      shiftFreeOnState.set(on);
      return;
    }
    shiftFreeOnState.set(on);
    shiftFreed.set(Config.shiftFreeState());
    shiftConflicts.set(Config.shiftConflicts());
    if (result !== "ok" && result !== "没有要让出的 Shift" && result !== "没有记录要加回的 Shift") {
      shiftFreeOnState.set(!on);
    }
  };

  const wanxiangPath = signal(Config.lexiconWanxiangPath());
  // lexiconState() 纯本地读取不阻塞，后台静默查一次最新版本号
  const lexiconRaw = signal(Config.lexiconState());
  const lexiconBusyState = signal(Config.lexiconDownloadState());
  const lexiconProgress = signal(Config.lexiconDownloadProgress());
  const lexiconData = computed(() => {
    try {
      const value: unknown = JSON.parse(lexiconRaw());
      return typeof value === "object" && value !== null
        ? (value as { kind?: string; path?: string; wanxiangVersion?: string; latestVersion?: string })
        : {};
    } catch {
      return {};
    }
  });
  const lexiconKind = computed(() => lexiconData().kind ?? "rime-ice");
  const lexiconWanxiangVersion = computed(() => lexiconData().wanxiangVersion ?? "");
  const lexiconLatestVersion = computed(() => lexiconData().latestVersion ?? "");
  const lexiconCustomPath = computed(() => lexiconData().path ?? "");
  const lexiconBusy = computed(
    () =>
      lexiconBusyState().startsWith("downloading") || lexiconBusyState().startsWith("installing"),
  );
  const lexiconProgressPercent = computed(() =>
    parseDownloadPercent(lexiconProgress(), lexiconBusyState()),
  );
  // 整句增强模型(字级神经语言模型):自带一份,也能导入微信输入法的。
  const nnlmRaw = signal(Config.nnlmState());
  const nnlmMessage = signal("");
  const nnlmData = computed(() => {
    try {
      const value: unknown = JSON.parse(nnlmRaw());
      if (value && typeof value === "object") {
        return value as { kind?: string; path?: string };
      }
    } catch {
      // 读不出来就当没有
    }
    return { kind: "none", path: "" };
  });
  const nnlmSubtitle = computed(() => {
    const kind = nnlmData().kind;
    if (kind === "imported") return "用的是导入的微信输入法模型，长句的第一候选更准";
    if (kind === "bundled")
      return "已自带 ArchType 的整句增强模型，长句的第一候选更准；也可以导入微信输入法的（效果相近）";
    return "可选。微信输入法自带的小模型（16 MB），长句的第一候选更准。它是腾讯的，ArchType 不带：先下载微信输入法 macOS 版安装包（.zip），再点「导入」";
  });
  const importNnlm = async () => {
    try {
      const picked = await Picker.pickFiles({ maxSize: 200 * 1024 * 1024 });
      if (picked.length === 0) return;
      const file = picked[0].file;
      if (!file) {
        nnlmMessage.set("文件太大，没读进来");
        return;
      }
      nnlmMessage.set("正在导入…");
      const bytes = await file.bytes();
      const error = Config.nnlmImport(bytes);
      if (error === "") {
        nnlmRaw.set(Config.nnlmState());
        nnlmMessage.set(isWindows ? "已导入，新打开的应用里生效" : "已导入，重启输入法后生效");
        Config.reloadConfig();
      } else {
        nnlmMessage.set(error);
      }
    } catch (error) {
      // 选文件被取消之外的失败（文件被删除、权限、读取中断）也要有反馈，不能静默
      nnlmMessage.set(`导入失败：${error instanceof Error ? error.message : String(error)}`);
    }
  };
  const deleteNnlm = () => {
    if (!Config.nnlmDelete()) {
      nnlmMessage.set("删不掉，检查一下文件权限");
      return;
    }
    nnlmRaw.set(Config.nnlmState());
    nnlmMessage.set("已删除导入的模型，用回自带的");
    Config.reloadConfig();
  };

  const lexiconSubtitle = computed(() => {
    const state = lexiconBusyState();
    const [doneText, totalText] = lexiconProgress().split("/");
    const done = Number(doneText) || 0;
    const total = Number(totalText) || 0;
    if (state === "downloading" && total > 0) {
      return `正在下载：${humanSize(done)} / ${humanSize(total)}（${Math.floor((done * 100) / total)}%）`;
    }
    if (state === "downloading") return "正在连接…";
    if (state === "installing") return "正在安装…";
    if (state.startsWith("done:")) {
      return isWindows
        ? `装好了 ${state.slice(5)}，已切过去，新打开的应用里生效`
        : `装好了 ${state.slice(5)}，已切过去，几秒后生效`;
    }
    if (state.startsWith("error:")) return `没装好：${state.slice(6)}`;
    const version = lexiconWanxiangVersion();
    if (!version) return "词更多，要下载约 20 MB";
    return lexiconLatestVersion() && versionNewer(lexiconLatestVersion(), version)
      ? `已下载 ${version}，有新版 ${lexiconLatestVersion()}`
      : `已下载 ${version}`;
  });

  const refreshLexicon = () => {
    lexiconRaw.set(Config.lexiconState());
    lexiconBusyState.set(Config.lexiconDownloadState());
    lexiconProgress.set(Config.lexiconDownloadProgress());
  };

  const useLexicon = (path: string) => {
    Config.lexiconUse(path);
    refreshLexicon();
  };

  const cancelLexicon = () => {
    Config.lexiconDownloadCancel();
  };

  const downloadLexicon = () => {
    lexiconBusyState.set("downloading");
    Config.lexiconDownloadStart();
  };

  const deleteLexicon = () => {
    Config.lexiconDelete();
    refreshLexicon();
  };

  const clearStats = () => {
    if (clearState() !== "确认清除") {
      clearState.set("确认清除");
      return;
    }
    Config.statsClear();
    statsRaw.set(Config.stats());
    clearState.set("");
  };

  const statsTabs = [
    { key: "keys", title: "按键" },
    { key: "trend", title: "趋势" },
    { key: "types", title: "类型" },
    { key: "modes", title: "模式" },
    { key: "schemes", title: "方案" },
    { key: "candidates", title: "候选" },
  ];

  const applyProvider = (value: string) => {
    translateProvider.set(Number(value));
    const provider = translateProviders[Number(value)];
    // 「其他（自己填地址）」不清空已填的地址和模型,只等用户自己改。
    if (provider.base) {
      translateBase.set(provider.base);
      customBase.set(provider.base);
      Config.set("TranslateBaseUrl", provider.base);
      reloadSoon();
    }
    if (provider.model) {
      translateModel.set(provider.model);
      customModel.set(provider.model);
      Config.set("TranslateModel", provider.model);
      reloadSoon();
    }
  };

  const runTranslateTest = () => {
    testState.set("测试中…");
    // 原生调用同步做 curl（最长 45 秒）：让这一帧先把「测试中…」画出来再阻塞
    setTimeout(() => {
      const result: { ok: boolean; text?: string; error?: string } = JSON.parse(
        Config.translateTest(
          translateBase(),
          translateKey(),
          translateModel(),
          translateTarget(),
          translateFormal(),
        ),
      );
      testState.set(
        result.ok ? `成功：${result.text ?? ""}` : `失败：${result.error ?? "未知错误"}`,
      );
    }, 16);
  };

  const onCustomWordChange = (value: string) => {
    customWord.set(value);
    if (!customPinyinEdited()) {
      customPinyin.set(value.trim() === "" ? "" : Config.pinyinGuessWord(value.trim()));
    }
  };

  const onCustomPinyinChange = (value: string) => {
    customPinyin.set(value);
    customPinyinEdited.set(true);
  };

  const exportCustomWords = () => {
    const path = Config.customWordsExport();
    customMessage.set(path ? `已导出到 ${path}` : "导出失败");
  };

  const importCustomWords = () => {
    const result = Config.customWordsImport();
    customMessage.set(result);
    customWords.set(Config.customWords());
  };

  const addCustomWord = () => {
    const added = Config.customWordAdd(customWord(), customPinyin());
    customMessage.set(added ? "已添加" : "词和编码都要填");
    if (added) {
      customWord.set("");
      customPinyin.set("");
      customPinyinEdited.set(false);
      customWords.set(Config.customWords());
    }
  };

  const removeCustomWord = (word: string) => {
    Config.customWordRemove(word);
    customWords.set(Config.customWords());
  };

  const downloadVoice = () => {
    voiceState.set("downloading");
    Config.voiceDownloadStart();
  };

  const downloadLocal = () => {
    localState.set("downloading");
    Config.localDownloadStart();
  };

  const cancelLocal = () => {
    Config.localDownloadCancel();
  };

  const deleteLocal = () => {
    Config.localDelete();
    localMissing.set(Config.localMissing());
    localState.set("idle");
  };

  const cancelVoice = () => {
    Config.voiceDownloadCancel();
  };

  const deleteVoice = () => {
    Config.voiceModelDelete();
    voiceModel.set(Config.voiceModel());
    voiceState.set("idle");
  };

  // 一键更新：有新版且系统能用包管理器装时，在界面里下载并安装（旧版同此）。
  const updateRelease = signal("");
  const updateInstallState = signal("idle");
  const updateProgressText = signal("0/0");
  const updatePulse = signal(0);
  let updatePoll: ReturnType<typeof setInterval> | null = null;
  const updatePlanData = computed(() => {
    const raw = updateRelease();
    if (raw === "") return null;
    try {
      return JSON.parse(Config.updatePlan(raw)) as {
        can_install?: boolean;
        reason?: string;
        version?: string;
        files?: { name: string; size: number }[];
      };
    } catch {
      return null;
    }
  });
  const stopUpdatePoll = () => {
    if (updatePoll !== null) {
      clearInterval(updatePoll);
      updatePoll = null;
    }
  };
  const startUpdateInstall = () => {
    if (!Config.updateInstallStart(updateRelease())) return;
    updateInstallState.set("downloading");
    updateProgressText.set("0/0");
    updatePulse.set(0);
    stopUpdatePoll();
    updatePoll = setInterval(() => {
      const state = Config.updateInstallState();
      updateInstallState.set(state);
      updateProgressText.set(Config.updateInstallProgress());
      updatePulse.set(updatePulse() + 1);
      if (state.startsWith("done:") || state.startsWith("error:")) stopUpdatePoll();
    }, 250);
  };
  const updateInstallBusy = computed(() => {
    const state = updateInstallState();
    return state === "downloading" || state === "verifying" || state === "installing";
  });
  const updateProgressPercent = computed<number | null>(() => {
    const state = updateInstallState();
    if (state === "downloading") {
      const [doneText, totalText] = updateProgressText().split("/");
      const done = Number(doneText) || 0;
      const total = Number(totalText) || 0;
      if (total > 0) {
        return Math.min(100, Math.round((done / total) * 100));
      }
      return null;
    }
    if (state === "verifying") return 100;
    return null;
  });
  const installStatusText = computed(() => {
    const state = updateInstallState();
    if (state === "downloading") {
      const [doneText, totalText] = updateProgressText().split("/");
      const done = Number(doneText) || 0;
      const total = Number(totalText) || 0;
      if (total > 0) {
        return `正在下载… ${(done / 1048576).toFixed(1)} / ${(total / 1048576).toFixed(1)} MB`;
      }
      // 发布信息与响应头还没拿到文件大小时只说下载了多少，不显示假的百分比
      return done > 0 ? `正在下载… ${(done / 1048576).toFixed(1)} MB` : "正在连接并准备下载…";
    }
    if (state === "verifying") return "正在校验下载的文件…";
    if (state === "installing") return "等待授权，正在安装…";
    if (state.startsWith("done:")) {
      const doneVer = state.slice(5);
      if (isWindows) {
        return doneVer.includes("生效") ? `已安装 ${doneVer}` : `已安装 ${doneVer}，重新打开应用后生效`;
      }
      return `已安装 ${doneVer}，重启输入法后生效`;
    }
    if (state.startsWith("error:")) return state.slice(6);
    return "";
  });

  const runCheckUpdate = () => {
    updateState.set("检查中…");
    setTimeout(() => {
      const result: { ok: boolean; tag?: string; newer?: boolean; url?: string; notes?: string; error?: string } =
        JSON.parse(Config.checkUpdate());
      if (!result.ok) {
        updateState.set(`失败：${result.error ?? "未知错误"}`);
        return;
      }
      updateTag.set(result.newer ? (result.tag ?? "") : "");
      updateState.set(result.newer ? "可以下载安装" : "已是最新");
      updateUrl.set(result.url ?? "");
      // 已是最新时那一版说明不是「要更新到的东西」,不显示。
      updateNotes.set(result.newer ? (result.notes ?? "") : "");
      updateRelease.set(result.newer ? JSON.stringify(result) : "");
    }, 16);
  };


  const menuOpen = signal(false);
  // 右上角菜单,与旧版一致:打开自定义词、导出日志、恢复默认、关于。
  const menuItems = [
    { id: "custom", label: "用文本编辑器打开自定义词" },
    { id: "log", label: "导出日志…" },
    { id: "reset", label: "恢复默认设置" },
    { id: "about", label: "关于 ArchType" },
  ];
  const runMenu = async (id: string) => {
    if (id === "custom") {
      Config.customWordsOpen();
    } else if (id === "log") {
      const path = Config.diagnosticsExport();
      await AlertDialog.show({
        title: path ? "日志已导出" : "导出失败",
        description: path || "写不进下载目录，检查一下权限。",
        actions: [{ id: "ok", label: "好", role: "default" }],
      });
    } else if (id === "reset") {
      const answer = await AlertDialog.show({
        title: "恢复默认设置？",
        description:
          "排列方向、模糊音、语音键等回到默认值。自定义词和翻译服务（地址、模型、Key）不受影响。",
        actions: [
          { id: "cancel", label: "取消", role: "cancel" },
          { id: "reset", label: "恢复默认", role: "destructive" },
        ],
      });
      if (answer.action !== "reset") return;
      if (!Config.resetDefaults()) return;
      Config.restartFcitx();
      await AlertDialog.show({
        title: "已恢复默认",
        description: "重开这个设置窗口后，各项会显示默认值。",
        actions: [{ id: "ok", label: "好", role: "default" }],
      });
    } else if (id === "about") {
      await AlertDialog.show({
        title: "ArchType",
        description:
          `版本 ${Config.version() || "dev"}\n` +
          "好用的拼音输入法：整句、简拼、按错键纠正、语音输入。\n\n" +
          "代码按 MIT 或 Apache-2.0 双许可证发布。\n" +
          "词库数据来自 rime-ice（GPL-3.0）。",
        actions: [{ id: "ok", label: "好", role: "default" }],
      });
    }
  };

  // 改设置后让插件重新读配置。连着改几项(输入框每敲一下就写)时合成一次。
  let reloadTimer: ReturnType<typeof setTimeout> | null = null;
  const reloadSoon = () => {
    if (reloadTimer !== null) clearTimeout(reloadTimer);
    reloadTimer = setTimeout(() => {
      reloadTimer = null;
      Config.reloadConfig();
    }, 400);
  };

  const save = (key: string, value: string) => {
    Config.set(key, value);
    reloadSoon();
  };

  const applyTheme = (value: string) => {
    theme.set(value);
    Config.stateSet("theme", value);
    setColorScheme(schemeOf(value));
  };

  // fcitx5 按系统的深浅挑 Theme / DarkTheme 其中之一;把两个都写成同一套就等于钉死。
  const applyCandidateTheme = (kind = candidateTheme()) => {
    const light =
      kind === "pink" ? "archtype-pink" : kind === "blue" ? "archtype" : "default";
    const dark =
      kind === "pink" ? "archtype-pink-dark" : kind === "blue" ? "archtype-dark" : "default-dark";
    const shade = candidateShade();
    Config.classicuiSet("Theme", shade === "dark" ? dark : light);
    Config.classicuiSet("DarkTheme", shade === "light" ? light : dark);
    Config.restartFcitx();
  };

  const applyPalette = (next: PaletteId) => {
    setPalette(next);
    Config.stateSet("palette", next);
    // Linux 上若当前正在使用 ArchType 候选框主题，随界面配色一起切到对应的蓝白 / 粉白主题
    if (isLinux && candidateTheme() !== "default" && candidateTheme() !== next) {
      candidateTheme.set(next);
      applyCandidateTheme(next);
    }
  };

  return (
    <View style={{ flex: 1, width: "100%", height: "100%", flexDirection: "row", backgroundColor: ui().page }}>
      <View
        style={{
          width: 212,
          backgroundColor: ui().sidebar,
          paddingLeft: 12,
          paddingRight: 12,
          paddingTop: 18,
          paddingBottom: 14,
          gap: 3,
        }}
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 9,
            paddingLeft: 6,
            paddingRight: 6,
            marginBottom: 22,
          }}
        >
          <View
            style={{
              width: 28,
              height: 28,
              borderRadius: 9,
              backgroundColor: ui().accent,
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <Text style={{ color: "white", fontWeight: "800", fontSize: 15 }}>A</Text>
          </View>
          <Text style={{ color: ui().text, fontWeight: "800", fontSize: 16 }}>ArchType</Text>
          <View
            style={{
              backgroundColor: ui().card,
              borderWidth: 1,
              borderColor: ui().sidebarBorder,
              borderRadius: 6,
              paddingLeft: 6,
              paddingRight: 6,
              paddingTop: 1,
              paddingBottom: 1,
            }}
          >
            <Text style={{ color: ui().muted, fontSize: 11, fontWeight: "500" }}>设置</Text>
          </View>
        </View>
        {pages.map((p, i) => {
          const active = current() === i;
          const hasUpdateDot = i === 7 && updateTag() !== "";
          return (
            <View
              accessibilityLabel={`页面:${p}`}
              onPress={() => current.set(i)}
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 11,
                paddingTop: 9,
                paddingBottom: 9,
                paddingLeft: 12,
                paddingRight: 12,
                borderRadius: 9,
                backgroundColor: active ? ui().accent : "transparent",
              }}
            >
              <Image
                src={pageIcons[i]}
                style={{ width: 17, height: 17, tintColor: active ? "white" : ui().muted }}
              />
              <Text
                style={{
                  color: active ? "white" : ui().text,
                  fontSize: 14,
                  fontWeight: active ? "600" : "500",
                  flex: 1,
                }}
              >
                {p}
              </Text>
              {hasUpdateDot ? (
                <View
                  style={{
                    width: 7,
                    height: 7,
                    borderRadius: 4,
                    backgroundColor: active ? "white" : ui().accent,
                  }}
                />
              ) : null}
            </View>
          );
        })}
        <View style={{ flex: 1 }} />
        <View style={{ paddingLeft: 10, paddingRight: 10, paddingTop: 10, gap: 2 }}>
          <Text style={{ color: ui().muted, fontSize: 11 }}>ArchType 设置 · v{Config.version()}</Text>
        </View>
      </View>
      <View style={{ width: 1, backgroundColor: ui().sidebarBorder }} />

      <View style={{ flex: 1 }}>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            paddingLeft: 28,
            paddingRight: 24,
            paddingTop: 16,
            paddingBottom: 14,
          }}
        >
            <Text style={{ color: ui().text, fontWeight: "800", fontSize: 22, flex: 1 }}>{pages[current()]}</Text>
            <Popover
              open={menuOpen()}
              onOpenChange={(event) => menuOpen.set(event.open)}
              placement="bottom"
              align="end"
              offset={6}
              trigger={
                <View
                  accessibilityLabel="菜单"
                  style={{
                    width: 28,
                    height: 28,
                    borderRadius: 14,
                    backgroundColor: ui().surfaceSoft,
                    borderWidth: 1,
                    borderColor: ui().border,
                    alignItems: "center",
                    justifyContent: "center",
                  }}
                >
                  <Image src={menuIcon} style={{ width: 14, height: 14, tintColor: ui().muted }} />
                </View>
              }
              popupStyle={{
                minWidth: 216,
                backgroundColor: ui().card,
                borderWidth: 1,
                borderColor: ui().border,
                borderRadius: 10,
                paddingTop: 6,
                paddingBottom: 6,
                paddingLeft: 6,
                paddingRight: 6,
              }}
            >
              <View style={{ gap: 2 }}>
                {menuItems.map((item) => (
                  <View
                    onPress={() => {
                      menuOpen.set(false);
                      runMenu(item.id);
                    }}
                    style={{
                      paddingTop: 8,
                      paddingBottom: 8,
                      paddingLeft: 10,
                      paddingRight: 10,
                      borderRadius: 6,
                    }}
                  >
                    <Text style={{ color: ui().text, fontSize: 13 }}>{item.label}</Text>
                  </View>
                ))}
              </View>
            </Popover>
            <WindowButton title="最小化" onPress={() => win.minimize()}>
              <Image src={minusIcon} style={{ width: 13, height: 13, tintColor: ui().muted }} />
            </WindowButton>
            <WindowButton
              title="最大化"
              onPress={() =>
                win.setMode(win.state()?.mode === "maximized" ? "normal" : "maximized")
              }
            >
              <Image src={squareIcon} style={{ width: 12, height: 12, tintColor: ui().muted }} />
            </WindowButton>
            <WindowButton title="关闭" onPress={() => win.close()}>
              <Image src={xIcon} style={{ width: 13, height: 13, tintColor: ui().muted }} />
            </WindowButton>
        </View>
        <Divider />
        <Scroll style={{ flex: 1 }}>
          <View
            style={{
              width: "100%",
              maxWidth: 820,
              alignSelf: "center",
              paddingLeft: 28,
              paddingRight: 28,
              paddingTop: 20,
              paddingBottom: 32,
              gap: 20,
            }}
          >
          {current() === 0 ? (
            <>
              {/* 常规：输入法、候选词、外观、帮助 */}
              <Section title="输入法">
                <Card>
                  <Row
                    title={fcitxStatus()}
                    subtitle={fcitxHint()}
                    leading={<StatusDot color={fcitxRunning() ? ui().success : ui().warning} />}
                  >
                    {isLinux ? (
                      <SmallButton title="重启输入法" tone="soft" onPress={() => Config.restartFcitx()} />
                    ) : undefined}
                  </Row>
                </Card>
              </Section>

              <Section title="候选词">
                <Card>
                  <Row title="排列方向" subtitle="横排 / 竖排">
                    <SelectBox
                      items={layoutItems}
                      value={layout()}
                      onChange={(value) => {
                        layout.set(value);
                        save("CandidateLayout", value);
                      }}
                    />
                  </Row>
                  <Row divided title="方向键" subtitle={arrowKeysHint()}>
                    <SelectBox
                      items={arrowKeyItems}
                      value={arrowKeys()}
                      onChange={(value) => {
                        arrowKeys.set(value);
                        save("ArrowKeys", value);
                      }}
                    />
                  </Row>
                  <Row divided title="每页个数" subtitle="3–9">
                    <StepInput
                      value={pageSize()}
                      min={3}
                      max={9}
                      onChange={(value) => {
                        pageSize.set(value);
                        save("PageSize", String(value));
                      }}
                    />
                  </Row>
                  <Row divided title="翻页键" subtitle="除了 Page Up / Page Down">
                    <SmallButton
                      title={pageKeysOpen() ? "收起" : "展开"}
                      tone={pageKeysOpen() ? "soft" : "plain"}
                      onPress={() => pageKeysOpen.set(!pageKeysOpen())}
                    />
                  </Row>
                  {pageKeysOpen() ? (
                    <SubGroup>
                      <Row compact title="- 和 =">
                        <Toggle
                          checked={keysMinus()}
                          onChange={(on) => {
                            keysMinus.set(on);
                            save("PageKeysMinusEqual", on ? "True" : "False");
                          }}
                        />
                      </Row>
                      <Row divided compact title="[ 和 ]" subtitle="打字途中不再出【】">
                        <Toggle
                          checked={keysBracket()}
                          onChange={(on) => {
                            keysBracket.set(on);
                            save("PageKeysBracket", on ? "True" : "False");
                          }}
                        />
                      </Row>
                      <Row divided compact title=", 和 ." subtitle="打字途中要先选词再打标点">
                        <Toggle
                          checked={keysComma()}
                          onChange={(on) => {
                            keysComma.set(on);
                            save("PageKeysCommaPeriod", on ? "True" : "False");
                          }}
                        />
                      </Row>
                      <Row divided compact title="Shift+Tab 和 Tab">
                        <Toggle
                          checked={keysTab()}
                          onChange={(on) => {
                            keysTab.set(on);
                            save("PageKeysTab", on ? "True" : "False");
                          }}
                        />
                      </Row>
                    </SubGroup>
                  ) : null}
                </Card>
              </Section>

              <Section title="外观">
                <Card>
                  <Row title="界面主题" subtitle="跟随系统 / 浅色 / 深色">
                    <SelectBox
                      items={themeItems}
                      value={theme()}
                      onChange={(value) => applyTheme(value)}
                    />
                  </Row>
                  <Row
                    divided
                    title="界面配色"
                    subtitle={
                      isLinux
                        ? "蓝白 / 粉白，同时作用于设置界面、候选框与语音浮条"
                        : "蓝白 / 粉白，同时作用于设置界面与候选框"
                    }
                  >
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <PaletteChip
                        label="蓝白"
                        dotColor="#2F6FED"
                        softColor="#E8F0FC"
                        selected={palette() === "blue"}
                        onPress={() => applyPalette("blue")}
                      />
                      <PaletteChip
                        label="粉白"
                        dotColor="#E55381"
                        softColor="#FBEAF0"
                        selected={palette() === "pink"}
                        onPress={() => applyPalette("pink")}
                      />
                    </View>
                  </Row>
                  {isLinux ? (
                    <Row divided title="候选框主题" subtitle="选中的词使用 ArchType 配色，深色模式自动换深色版">
                      <SelectBox
                        items={candidateThemeItems}
                        value={candidateTheme()}
                        onChange={(value) => {
                          const next = value === "pink" ? "pink" : value === "blue" ? "blue" : "default";
                          candidateTheme.set(next);
                          applyCandidateTheme(next);
                        }}
                      />
                    </Row>
                  ) : null}
                  {!isMac ? (
                    <Row divided title="候选框深浅" subtitle="候选框自己的浅色 / 深色，和上面的界面主题分开">
                      <SelectBox
                        items={candidateShadeItems}
                        value={candidateShade()}
                        onChange={(value) => {
                          candidateShade.set(value);
                          Config.stateSet("candidateShade", value);
                          if (isLinux) applyCandidateTheme();
                        }}
                      />
                    </Row>
                  ) : null}
                  <Row divided title="候选字号" subtitle={`${isLinux ? "8" : "10"}–32 磅，改了马上生效`}>
                    <StepInput
                      value={fontSize()}
                      min={isLinux ? 8 : 10}
                      max={32}
                      onChange={(value) => {
                        fontSize.set(value);
                        Config.setFontSize(String(value));
                        if (isLinux) Config.restartFcitx();
                      }}
                    />
                  </Row>
                </Card>
              </Section>

              <Section title="帮助" note={`配置文件：${Config.configPath()}`}>
                <Card>
                  <Row title="小技巧" subtitle="点开看几个常用操作">
                    <SmallButton
                      title={tipsOpen() ? "收起" : "展开"}
                      tone={tipsOpen() ? "soft" : "plain"}
                      onPress={() => tipsOpen.set(!tipsOpen())}
                    />
                  </Row>
                  {tipsOpen() ? (
                    <SubGroup>
                      {tips.map((tip, idx) => (
                        <Row divided={idx > 0} compact title={tip[0]} subtitle={tip[1]} />
                      ))}
                    </SubGroup>
                  ) : null}
                  <Row divided title="提交问题" subtitle="在 GitHub 上报告问题">
                    <SmallButton title="打开" onPress={() => Config.openUrl(issuesUrl)} />
                  </Row>
                </Card>
              </Section>
            </>
          ) : current() === 1 ? (
            <>
              {/* 输入：词库、输入方案、模糊音、切换键、自动配对 */}
              <Section
                title="词库"
                note="万象拼音词更多，比雾凇多占约 300 MB 内存；从 amzxyz/rime_wanxiang（CC BY 4.0）转换，只用了它的词条。"
              >
                <Card>
                  <View onPress={() => { if (lexiconKind() !== "rime-ice" && !lexiconBusy()) useLexicon(""); }}>
                    <Row title="雾凇拼音（默认）" subtitle="在安装包里，不用下载">
                      <RadioDot selected={lexiconKind() === "rime-ice"} />
                    </Row>
                  </View>
                  <Divider />
                  <View
                    onPress={() => {
                      if (lexiconKind() === "wanxiang" || lexiconBusy()) return;
                      if (lexiconWanxiangVersion()) useLexicon(wanxiangPath());
                      else downloadLexicon();
                    }}
                  >
                    <Row title="万象拼音" subtitle={lexiconSubtitle()}>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                        {lexiconBusy() ? (
                          <SmallButton title="取消" onPress={cancelLexicon} />
                        ) : lexiconWanxiangVersion() && lexiconLatestVersion() && versionNewer(lexiconLatestVersion(), lexiconWanxiangVersion()) ? (
                          <SmallButton title="更新" tone="accent" onPress={downloadLexicon} />
                        ) : !lexiconWanxiangVersion() ? (
                          <SmallButton title="下载万象" tone="accent" onPress={downloadLexicon} />
                        ) : null}
                        {lexiconWanxiangVersion() && lexiconKind() !== "wanxiang" && !lexiconBusy() ? (
                          <SmallButton title="删除万象" onPress={deleteLexicon} />
                        ) : null}
                        <RadioDot selected={lexiconKind() === "wanxiang"} />
                      </View>
                    </Row>
                  </View>
                  {lexiconBusy() ? (
                    <View style={{ paddingBottom: 12 }}>
                      <ProgressBar percent={lexiconProgressPercent()} phase={downloadPulse()} />
                    </View>
                  ) : null}
                  {lexiconKind() === "custom" ? (
                    <Row divided title="自定义词库" subtitle={lexiconCustomPath()}>
                      <RadioDot selected />
                    </Row>
                  ) : null}
                  <Row divided title="整句增强模型" subtitle={nnlmSubtitle()}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      {nnlmData().kind === "imported" ? (
                        <SmallButton title="删除" onPress={deleteNnlm} />
                      ) : null}
                      <SmallButton
                        title={nnlmMessage().startsWith("正在") ? "导入中…" : "导入…"}
                        tone={nnlmData().kind === "imported" ? "plain" : "soft"}
                        onPress={importNnlm}
                      />
                    </View>
                  </Row>
                  {nnlmMessage() !== "" ? (
                    <Text style={{ color: ui().accent, fontSize: 12, paddingBottom: 10 }}>
                      {nnlmMessage()}
                    </Text>
                  ) : null}
                </Card>
              </Section>

              <Section title="输入方案">
                <Card>
                  <View
                    onPress={() => {
                      inputScheme.set("Quanpin");
                      save("InputScheme", "Quanpin");
                    }}
                  >
                    <Row title="拼音输入" subtitle="全拼，也能只打声母">
                      <RadioDot selected={inputScheme() === "Quanpin"} />
                    </Row>
                  </View>
                  <Divider />
                  <View
                    onPress={() => {
                      inputScheme.set("Shuangpin");
                      save("InputScheme", "Shuangpin");
                    }}
                  >
                    <Row title="双拼输入" subtitle="每个字打两个键">
                      <RadioDot selected={inputScheme() === "Shuangpin"} />
                    </Row>
                  </View>
                  {inputScheme() === "Shuangpin" ? (
                    <SubGroup>
                      <Row compact title="双拼方案">
                        <SelectBox
                          items={shuangpinItems}
                          value={shuangpin()}
                          onChange={(value) => {
                            shuangpin.set(value);
                            save("ShuangpinScheme", value);
                          }}
                        />
                      </Row>
                      <Row divided compact title="编辑区显示打的键" subtitle="不翻成全拼，中英混打时看得出打了什么">
                        <Toggle
                          checked={shuangpinShowKeys()}
                          onChange={(on) => {
                            shuangpinShowKeys.set(on);
                            save("ShuangpinShowKeys", on ? "True" : "False");
                          }}
                        />
                      </Row>
                      <Row divided compact title="双拼简拼" subtitle="全打声母键时也当简拼（如 sm → 什么）">
                        <Toggle
                          checked={shuangpinAbbrev()}
                          onChange={(on) => {
                            shuangpinAbbrev.set(on);
                            save("ShuangpinAbbrev", on ? "True" : "False");
                          }}
                        />
                      </Row>
                    </SubGroup>
                  ) : null}
                  <Divider />
                  <View
                    onPress={() => {
                      inputScheme.set("Wubi86");
                      save("InputScheme", "Wubi86");
                    }}
                  >
                    <Row title="五笔输入" subtitle="86 版，z 键临时打拼音">
                      <RadioDot selected={inputScheme() === "Wubi86"} />
                    </Row>
                  </View>
                  {inputScheme() === "Wubi86" ? (
                    <SubGroup>
                      <Row compact title="四码唯一自动上屏" subtitle="打满四码、只有一个字词时直接上屏">
                        <Toggle
                          checked={wubiAutoCommit()}
                          onChange={(on) => {
                            wubiAutoCommit.set(on);
                            save("WubiAutoCommit", on ? "True" : "False");
                          }}
                        />
                      </Row>
                      <Row divided compact title="编码提示" subtitle="候选后面显示还要打的码">
                        <Toggle
                          checked={wubiHint()}
                          onChange={(on) => {
                            wubiHint.set(on);
                            save("WubiHint", on ? "True" : "False");
                          }}
                        />
                      </Row>
                    </SubGroup>
                  ) : null}
                </Card>
              </Section>

              <Section title="中英文切换">
                <Card>
                  <Row title="单按 Shift" subtitle="单按一下 Shift 切到英文，再按一下回到中文">
                    <SelectBox
                      items={shiftItems}
                      value={shiftToggle()}
                      onChange={(value) => {
                        shiftToggle.set(value);
                        save("ShiftToggle", value);
                      }}
                    />
                  </Row>
                  <Row
                    divided
                    title="另设一个切换键"
                    subtitle="按它在中文、英文之间切（在「译」里按回到中文）。单按 Shift 照常能用。"
                  >
                    <SelectBox
                      items={withCurrentKey(toggleKeyItems, toggleKey())}
                      value={toggleKey()}
                      onChange={(value) => {
                        toggleKey.set(value);
                        save("ToggleKey", value);
                      }}
                    />
                  </Row>
                  <Row
                    divided
                    title="互译的快捷键"
                    subtitle="按它进「译」，在「译」里再按回到原来的模式。设了它，单按 Shift 就只在中文、英文之间切。"
                  >
                    <SelectBox
                      items={withCurrentKey(translateModeKeyItems, translateModeKey())}
                      value={translateModeKey()}
                      onChange={(value) => {
                        translateModeKey.set(value);
                        save("TranslateModeKey", value);
                      }}
                    />
                  </Row>
                  {shiftConflictVisible() ? (
                    <Row divided title="Shift 只给 ArchType 用" subtitle={shiftConflictText()}>
                      <Toggle
                        checked={shiftFreeOnState()}
                        onChange={(on) => setShiftFree(on)}
                      />
                    </Row>
                  ) : null}
                </Card>
              </Section>

              <Section title="默认状态">
                <Card>
                  <Row title="切到 ArchType 时" subtitle="从别的输入法切过来、开机后第一次用时；换窗口不变">
                    <SelectBox
                      items={initialModeItems}
                      value={initialMode()}
                      onChange={(value) => {
                        initialMode.set(value);
                        save("InitialMode", value);
                      }}
                    />
                  </Row>
                  <Row divided title="默认中/英文" subtitle="换到新窗口、新应用时定一次；在窗口里用 Shift 切了只算这一次">
                    <SelectBox
                      items={windowModeItems}
                      value={windowMode()}
                      onChange={(value) => {
                        windowMode.set(value);
                        save("WindowMode", value);
                      }}
                    />
                  </Row>
                  <Row divided title="标点样式" subtitle="数字后面的符号总是半角的，比如 3.14。">
                    <SelectBox
                      items={punctStyleItems}
                      value={punctStyle()}
                      onChange={(value) => {
                        punctStyle.set(value);
                        save("PunctuationStyle", value);
                      }}
                    />
                  </Row>
                </Card>
              </Section>

              <Section title="拼音">
                <Card>
                  <Row title="模糊音" subtitle="比如 n 和 l 不分">
                    <Toggle
                      checked={fuzzyOn()}
                      onChange={(on) => {
                        fuzzyOn.set(on);
                        save("Fuzzy", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  {fuzzyOn() ? (
                    <SubGroup>
                      {fuzzyGroups.map((group, idx) => (
                        <Row divided={idx > 0} compact title={group.label}>
                          <Toggle
                            checked={fuzzy()[group.key] ?? group.default}
                            onChange={(on) => {
                              fuzzy.update((current) => ({ ...current, [group.key]: on }));
                              save(group.key, on ? "True" : "False");
                            }}
                          />
                        </Row>
                      ))}
                    </SubGroup>
                  ) : null}
                  <Row divided title="按错键自动纠正" subtitle="zhognguo → 中国（全拼时）">
                    <Toggle
                      checked={typo()}
                      onChange={(on) => {
                        typo.set(on);
                        save("TypoCorrection", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="繁体字">
                    <Toggle
                      checked={traditional()}
                      onChange={(on) => {
                        traditional.set(on);
                        save("Traditional", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row
                    divided
                    title="更多生僻字"
                    subtitle={
                      isWindows
                        ? "要装能显示生僻字的扩展字体（如花园明朝 / 天珩字库）"
                        : "要装能显示它们的字体，比如 fonts-hanazono"
                    }
                  >
                    <Toggle
                      checked={rareChars()}
                      onChange={(on) => {
                        rareChars.set(on);
                        save("RareExtChars", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="中文标点自动配对" subtitle="打（【《「“‘ 时自动补上右半边">
                    <Toggle
                      checked={autoPair()}
                      onChange={(on) => {
                        autoPair.set(on);
                        save("AutoPairPunct", on ? "True" : "False");
                      }}
                    />
                  </Row>
                </Card>
              </Section>

              <Section title="快捷输入">
                <Card>
                  <Row title="日期和时间" subtitle="打 riqi、shijian、xingqi（五笔前面加 z）">
                    <Toggle
                      checked={dateTime()}
                      onChange={(on) => {
                        dateTime.set(on);
                        save("DateTime", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="计算器" subtitle={calcHint()}>
                    <Toggle
                      checked={calculator()}
                      onChange={(on) => {
                        calculator.set(on);
                        save("Calculator", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="工具栏" subtitle={toolbarHint()}>
                    <Toggle
                      checked={toolbar() && inputScheme() === "Quanpin"}
                      onChange={(on) => {
                        toolbar.set(on);
                        save("Toolbar", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="记录剪贴板历史" subtitle="复制的密码也可能被记下">
                    <Toggle
                      checked={clipboardHistory()}
                      onChange={(on) => {
                        clipboardHistory.set(on);
                        save("ClipboardHistory", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="分号、引号选词" subtitle="用引号选词后，引号不能再用来隔开拼音（xi'an）。">
                    <SelectBox
                      items={selectKeyItems}
                      value={selectKeys()}
                      onChange={(value) => {
                        selectKeys.set(value);
                        save("SelectKeys", value);
                      }}
                    />
                  </Row>
                  <Row divided title="以词定字" subtitle="按 [ 取第一个字，按 ] 取最后一个字">
                    <Toggle
                      checked={pickChar()}
                      onChange={(on) => {
                        pickChar.set(on);
                        save("PickChar", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="联想" subtitle="上屏以后给出常跟在后面的词，按 Tab 选">
                    <Toggle
                      checked={association()}
                      onChange={(on) => {
                        association.set(on);
                        save("Association", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="中英文之间自动加空格" subtitle="第5章 → 第 5 章">
                    <Toggle
                      checked={autoSpace()}
                      onChange={(on) => {
                        autoSpace.set(on);
                        save("AutoSpace", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  {autoSpace() ? (
                    <SubGroup>
                      <Row compact title="汉字和英文字母之间">
                        <Toggle
                          checked={autoSpaceLetters()}
                          onChange={(on) => {
                            autoSpaceLetters.set(on);
                            save("AutoSpaceLetters", on ? "True" : "False");
                          }}
                        />
                      </Row>
                      <Row divided compact title="汉字和数字之间">
                        <Toggle
                          checked={autoSpaceDigits()}
                          onChange={(on) => {
                            autoSpaceDigits.set(on);
                            save("AutoSpaceDigits", on ? "True" : "False");
                          }}
                        />
                      </Row>
                    </SubGroup>
                  ) : null}
                </Card>
              </Section>

            </>
          ) : current() === 2 ? (
            <>
              {/* 表情：推荐 emoji、表情面板快捷键 */}
              <Section title="表情">
                <Card>
                  <Row title="打字时推荐 emoji" subtitle="打「开心」「点赞」时，候选里有对应的 emoji">
                    <Toggle
                      checked={emojiSuggest()}
                      onChange={(on) => {
                        emojiSuggest.set(on);
                        save("EmojiSuggest", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row
                    divided
                    title="表情面板快捷键"
                    subtitle={
                      isLinux
                        ? "按快捷键打开，打拼音或英文搜 emoji 和符号（xiao、pizza、youjiantou），方向键挑，空格或回车上屏，Esc 关闭。Super 就是 Windows 键。"
                        : "按快捷键打开，打拼音或英文搜 emoji 和符号（xiao、pizza、youjiantou），方向键挑，空格或回车上屏，Esc 关闭。"
                    }
                  >
                    <SelectBox
                      items={withCurrentKey(emojiKeyPresets, emojiKey())}
                      value={emojiKey()}
                      onChange={(value) => {
                        emojiKey.set(value);
                        save("EmojiKey", value);
                      }}
                    />
                  </Row>
                </Card>
              </Section>
            </>
          ) : current() === 6 ? (
            <>
              {/* 统计：今日/累计、热力图、类型与模式、最近 30 天 */}
              <Section title="统计设置">
                <Card>
                  <Row title="记录打字统计" subtitle="只在本机按天记计数，不记打的字">
                    <Toggle
                      checked={typingStats()}
                      onChange={(on) => {
                        typingStats.set(on);
                        save("TypingStats", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="清除统计" subtitle="删掉已经记下的全部计数">
                    <SmallButton title={clearState() || "清除"} onPress={clearStats} />
                  </Row>
                </Card>
              </Section>

              <Section title="概览">
                <Card padded>
                  <View style={{ gap: 14 }}>
                    <View style={{ flexDirection: "row", gap: 16 }}>
                      <Metric
                        title="今日输入"
                        value={formatNumber(summary().todayChars)}
                        unit="字符"
                        accent
                        note={
                          summary().bestDay
                            ? `单日最多 ${formatNumber(summary().bestChars)} 字符 · ${summary().bestDay}`
                            : "还没有记录"
                        }
                      />
                      <Metric
                        title="累计输入"
                        value={formatNumber(summary().totalChars)}
                        unit="字符"
                        note={`日均 ${formatNumber(
                          summary().recordedDays ? summary().totalChars / summary().recordedDays : 0,
                        )} 字符 · ${summary().recordedDays} 天有记录`}
                      />
                      <Metric
                        title="今日活跃"
                        value={formatActive(summary().todayActive)}
                        note={`累计 ${formatActive(summary().totalActive)}`}
                      />
                    </View>
                    <Divider />
                    <View style={{ flexDirection: "row", gap: 16 }}>
                      <Metric
                        title="今日速度"
                        value={`${summary().todaySpeed}`}
                        unit="字/分钟"
                        note={
                          summary().fastestDay
                            ? `单日最快 ${summary().fastestSpeed} 字/分钟 · ${summary().fastestDay}`
                            : ""
                        }
                      />
                      <Metric
                        title="平均速度"
                        value={`${summary().avgSpeed}`}
                        unit="字/分钟"
                        note="汉字与字母 ÷ 活跃时间"
                      />
                      <Metric
                        title="连续天数"
                        value={`${summary().streak}`}
                        unit="天"
                        note={`最长 ${summary().longest} 天`}
                      />
                    </View>
                  </View>
                </Card>
              </Section>

              <View
                style={{
                  flexDirection: "row",
                  backgroundColor: ui().sidebar,
                  borderWidth: 1,
                  borderColor: ui().sidebarBorder,
                  borderRadius: 10,
                  padding: 3,
                  gap: 2,
                }}
              >
                {statsTabs.map((tab) => {
                  const active = statsTab() === tab.key;
                  return (
                    <View
                      onPress={() => statsTab.set(tab.key)}
                      style={{
                        flex: 1,
                        alignItems: "center",
                        paddingTop: 6,
                        paddingBottom: 6,
                        borderRadius: 7,
                        borderWidth: 1,
                        borderColor: active ? ui().border : "transparent",
                        backgroundColor: active ? ui().card : "transparent",
                      }}
                    >
                      <Text
                        style={{
                          color: active ? ui().accent : ui().muted,
                          fontSize: 13,
                          fontWeight: active ? "600" : "500",
                        }}
                      >
                        {tab.title}
                      </Text>
                    </View>
                  );
                })}
              </View>

              {statsTab() === "keys" ? (
                <>
                  <Card padded>
                    <View style={{ gap: 2 }}>
                      <Text style={{ color: ui().text, fontSize: 14, fontWeight: "700" }}>
                        按键热力图 · 累计
                      </Text>
                      <Text style={{ color: ui().muted, fontSize: 12 }}>
                        共 {formatNumber(summary().totalKeys)} 次按键，颜色越深按得越多
                      </Text>
                    </View>
                    <View style={{ alignItems: "center", gap: 4, paddingTop: 14, paddingBottom: 10 }}>
                      {keyboardRows.map((row) => (
                        <View style={{ flexDirection: "row", gap: 4 }}>
                          {row.map((key) =>
                            key.code ? (
                              <KeyCap
                                label={key.label}
                                weight={key.weight}
                                count={summary().keys[key.code] ?? 0}
                                max={maxKeyCount(summary().keys)}
                              />
                            ) : (
                              <View style={{ width: key.weight * 36 - 4 }} />
                            ),
                          )}
                        </View>
                      ))}
                    </View>
                    <View style={{ flexDirection: "row", justifyContent: "center", alignItems: "center", gap: 6, marginTop: 8 }}>
                      <Text style={{ color: ui().muted, fontSize: 11 }}>少</Text>
                      {[0, 1, 2, 3, 4].map((level) => (
                        <View
                          style={{
                            width: 12,
                            height: 12,
                            borderRadius: 3,
                            backgroundColor: heatColor(level, 4),
                          }}
                        />
                      ))}
                      <Text style={{ color: ui().muted, fontSize: 11 }}>多</Text>
                    </View>
                  </Card>
                  <Card padded>
                    <View style={{ gap: 10 }}>
                      <Text style={{ color: ui().muted, fontSize: 12, fontWeight: "600" }}>其他键</Text>
                      <View style={{ gap: 6 }}>
                        {Array.from({ length: Math.ceil(otherKeys(summary().keys).length / 5) }).map(
                          (_, rowIndex) => (
                            <View style={{ flexDirection: "row", width: "100%", gap: 6 }}>
                              {otherKeys(summary().keys)
                                .slice(rowIndex * 5, rowIndex * 5 + 5)
                                .map((key) => (
                                  <View style={{ flex: 1 }}>
                                    <KeyChip
                                      label={key.label}
                                      count={key.count}
                                      max={maxKeyCount(summary().keys)}
                                    />
                                  </View>
                                ))}
                            </View>
                          ),
                        )}
                      </View>
                      <Divider />
                      <Text style={{ color: ui().muted, fontSize: 12, fontWeight: "600" }}>
                        常用键 Top 5
                      </Text>
                      <View style={{ gap: 6 }}>
                        {Object.entries(summary().keys)
                          .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
                          .slice(0, 5)
                          .map(([code, count], index) => (
                            <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                              <View
                                style={{
                                  width: 20,
                                  height: 20,
                                  borderRadius: 6,
                                  backgroundColor: index === 0 ? ui().accentSoft : ui().surfaceSoft,
                                  alignItems: "center",
                                  justifyContent: "center",
                                }}
                              >
                                <Text
                                  style={{
                                    color: index === 0 ? ui().accent : ui().muted,
                                    fontSize: 11,
                                    fontWeight: "700",
                                  }}
                                >
                                  {index + 1}
                                </Text>
                              </View>
                              <Text style={{ color: ui().text, fontSize: 13, fontWeight: "500", flex: 1 }}>
                                {keyLabel(code)}
                              </Text>
                              <Text style={{ color: ui().muted, fontSize: 12 }}>
                                {formatNumber(count)} 次
                              </Text>
                            </View>
                          ))}
                      </View>
                    </View>
                  </Card>
                </>
              ) : statsTab() === "trend" ? (
                <Card padded>
                  <Text style={{ color: ui().text, fontSize: 14, fontWeight: "700" }}>
                    每日趋势 · 近 30 天
                  </Text>
                  {trendPeak() === 0 ? (
                    <Text style={{ color: ui().muted, fontSize: 12, paddingTop: 10 }}>
                      这 30 天还没有输入记录。
                    </Text>
                  ) : (
                    <>
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "flex-end",
                          width: "100%",
                          height: 140,
                          gap: 3,
                          paddingTop: 14,
                        }}
                      >
                        {summary().recent.map((day) => {
                          const has = day.chars > 0;
                          const h = has
                            ? Math.max(4, Math.round((day.chars / Math.max(1, trendPeak())) * 136))
                            : 2;
                          return (
                            <View
                              style={{
                                flex: 1,
                                height: h,
                                backgroundColor: has ? ui().accent : ui().divider,
                                borderRadius: 3,
                              }}
                            />
                          );
                        })}
                      </View>
                      <View style={{ height: 1, backgroundColor: ui().divider, marginTop: 4 }} />
                      <View
                        style={{ flexDirection: "row", justifyContent: "space-between", paddingTop: 6 }}
                      >
                        <Text style={{ color: ui().muted, fontSize: 11 }}>
                          {summary().recent[0].day.slice(5)}
                        </Text>
                        <Text style={{ color: ui().muted, fontSize: 11 }}>
                          {summary().recent[summary().recent.length - 1].day.slice(5)}
                        </Text>
                      </View>
                      <Text style={{ color: ui().muted, fontSize: 12, paddingTop: 8 }}>
                        共 {formatNumber(trendTotal())} 字符 · 最高一天 {formatNumber(trendPeak())} 字符
                      </Text>
                    </>
                  )}
                </Card>
              ) : statsTab() === "types" ? (
                <Card padded>
                  <Text style={{ color: ui().text, fontSize: 14, fontWeight: "700" }}>
                    字符类型 · 累计
                  </Text>
                  <RatioChart
                    parts={Object.entries(kindNames).map(([key, label]) => ({
                      label,
                      value: summary().kinds[key] ?? 0,
                      color: kindColors[key] ?? "#CBD5E4",
                    }))}
                    empty="还没有字符记录。"
                  />
                </Card>
              ) : statsTab() === "modes" ? (
                <Card padded>
                  <Text style={{ color: ui().text, fontSize: 14, fontWeight: "700" }}>
                    输入模式 · 累计
                  </Text>
                  <RatioChart
                    parts={Object.entries(sourceNames).map(([key, label]) => ({
                      label,
                      value: summary().sources[key] ?? 0,
                      color: sourceColors[key] ?? "#CBD5E4",
                    }))}
                    empty="还没有输入记录。"
                  />
                </Card>
              ) : statsTab() === "schemes" ? (
                <Card padded>
                  <Text style={{ color: ui().text, fontSize: 14, fontWeight: "700" }}>
                    方案 · 累计
                  </Text>
                  <View style={{ paddingTop: 10 }}>
                    {schemeChart().rows.map((row) => (
                      <BarRow
                        label={row.label}
                        value={row.value}
                        max={schemeChart().total}
                        suffix={`${formatNumber(row.value)} 字符`}
                      />
                    ))}
                  </View>
                </Card>
              ) : (
                <>
                  <Card padded>
                    <Text style={{ color: ui().text, fontSize: 14, fontWeight: "700" }}>
                      候选位置 · 累计
                    </Text>
                    {rankChart().total === 0 ? (
                      <Text style={{ color: ui().muted, fontSize: 12, paddingTop: 10 }}>
                        还没有候选记录。选几次候选再回来看看。
                      </Text>
                    ) : (
                      <>
                        <Text style={{ color: ui().muted, fontSize: 12, paddingTop: 4 }}>
                          首选命中{" "}
                          {Math.round(((rankChart().ranks[0] ?? 0) / rankChart().total) * 100)}%
                          {" · "}共 {formatNumber(rankChart().total)} 次上屏
                        </Text>
                        <View style={{ paddingTop: 10 }}>
                          {rankChart().ranks.map((count, index) => (
                            <BarRow
                              label={`第 ${index + 1} 个`}
                              value={count}
                              max={rankChart().maximum}
                              suffix={`${formatNumber(count)} 次`}
                            />
                          ))}
                          {rankChart().beyond > 0 ? (
                            <BarRow
                              label="第 10 个以后"
                              value={rankChart().beyond}
                              max={rankChart().maximum}
                              suffix={`${formatNumber(rankChart().beyond)} 次`}
                            />
                          ) : null}
                        </View>
                      </>
                    )}
                  </Card>
                  <Card padded>
                    <Text style={{ color: ui().text, fontSize: 14, fontWeight: "700" }}>
                      候选位置 · 今日
                    </Text>
                    {todayRankChart().total === 0 ? (
                      <Text style={{ color: ui().muted, fontSize: 12, paddingTop: 10 }}>
                        今天还没有候选记录。
                      </Text>
                    ) : (
                      <View style={{ paddingTop: 10 }}>
                        {todayRankChart().ranks.map((count, index) => (
                          <BarRow
                            label={`第 ${index + 1} 个`}
                            value={count}
                            max={todayRankChart().maximum}
                            suffix={`${formatNumber(count)} 次`}
                          />
                        ))}
                        {todayRankChart().beyond > 0 ? (
                          <BarRow
                            label="第 10 个以后"
                            value={todayRankChart().beyond}
                            max={todayRankChart().maximum}
                            suffix={`${formatNumber(todayRankChart().beyond)} 次`}
                          />
                        ) : null}
                      </View>
                    )}
                  </Card>
                </>
              )}

              <Text style={{ color: ui().muted, fontSize: 12, paddingLeft: 4, paddingRight: 4 }}>
                速度统计汉字与字母；两次上屏间隔超过 10 秒算休息，不计入活跃时长。统计只在本机，清除后输入法会丢掉攒着的旧计数。
              </Text>
            </>
          ) : current() === 3 ? (
            <>
              {/* 语音：开关、语音键、麦克风、模型下载 */}
              <Section title="语音输入">
                <Card>
                  <Row title="语音输入" subtitle={voiceModel() ? "按住语音键说话，松开就上屏" : "先在下面下载语音模型"}>
                    <Toggle
                      checked={voiceOn() && voiceModel() !== ""}
                      disabled={voiceModel() === ""}
                      onChange={(on) => {
                        voiceOn.set(on);
                        save("Voice", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="语音键">
                    <SelectBox
                      items={platformVoiceKeyItems}
                      value={voiceKey()}
                      onChange={(value) => {
                        voiceKey.set(value);
                        save("VoiceKey", value);
                      }}
                    />
                  </Row>
                  {isLinux ? (
                    <Row divided title="麦克风" subtitle="录音用的输入设备；默认用系统默认设备">
                      <SelectBox
                        items={[
                          { value: "", title: "系统默认" },
                          ...micDeviceChoices.map((name) => ({ value: name, title: name })),
                        ]}
                        value={micDevice()}
                        onChange={(value) => {
                          micDevice.set(value);
                          save("MicDevice", value);
                        }}
                      />
                    </Row>
                  ) : null}
                  <Row
                    divided
                    title="同时复制到剪贴板"
                    subtitle={isLinux ? "要装 wl-clipboard 或 xclip" : "识别结果同步写入系统剪贴板"}
                  >
                    <Toggle
                      checked={voiceCopy()}
                      onChange={(on) => {
                        voiceCopy.set(on);
                        save("VoiceCopy", on ? "True" : "False");
                      }}
                    />
                  </Row>
                </Card>
              </Section>

              <Section title="识别模型">
                <Card>
                  <Row title="语音模型" subtitle={voiceModelSubtitle()}>
                    <SmallButton
                      title={downloadButtonTitle(voiceBusy(), Boolean(voiceModel()))}
                      tone={voiceModel() || voiceBusy() ? "plain" : "accent"}
                      onPress={voiceBusy() ? cancelVoice : voiceModel() ? deleteVoice : downloadVoice}
                    />
                  </Row>
                  {voiceBusy() ? (
                    <View style={{ paddingBottom: 12 }}>
                      <ProgressBar percent={voiceProgressPercent()} phase={downloadPulse()} />
                    </View>
                  ) : null}
                </Card>
              </Section>
            </>
          ) : current() === 4 ? (
            <>
              {/* 翻译：引擎、目标语言、服务商、测试连接 */}
              <Section title="互译">
                <Card>
                  <Row title="互译" subtitle="单按 Shift 切到「译」，照常打中文，停一下就翻成外文。回车用译文，Shift+回车用原文，Esc 取消。">
                    <Toggle
                      checked={translateOn()}
                      onChange={(on) => {
                        translateOn.set(on);
                        save("Translate", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="翻译成" subtitle="中文翻成这种语言；这种语言（和别的外文）翻成中文。">
                    <SelectBox
                      items={translateTargetItems}
                      value={translateTarget()}
                      onChange={(value) => {
                        translateTarget.set(value);
                        save("TranslateTarget", value);
                      }}
                    />
                  </Row>
                  <Row divided title="正式语气" subtitle="默认是聊天的口吻">
                    <Toggle
                      checked={translateFormal()}
                      onChange={(on) => {
                        translateFormal.set(on);
                        save("TranslateFormal", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="翻译引擎" subtitle={translateEngineNotes[engineOf(translateLocal(), translateBase())]}>
                    <SelectBox
                      items={translateEngineItems}
                      value={engineOf(translateLocal(), translateBase())}
                      onChange={(value) => {
                        if (value === "local") {
                          translateLocal.set(true);
                          Config.set("TranslateLocal", "True");
                        } else if (value === "bilibili") {
                          translateLocal.set(false);
                          translateBase.set(BILIBILI_URL);
                          Config.set("TranslateLocal", "False");
                          Config.set("TranslateBaseUrl", BILIBILI_URL);
                        } else {
                          translateLocal.set(false);
                          Config.set("TranslateLocal", "False");
                          translateBase.set(customBase());
                          translateModel.set(customModel());
                          Config.set("TranslateBaseUrl", customBase());
                          Config.set("TranslateModel", customModel());
                        }
                        reloadSoon();
                      }}
                    />
                  </Row>
                </Card>
              </Section>

              {engineOf(translateLocal(), translateBase()) !== "local" ? (
                <Section title="翻译服务">
                  <Card>
                    {engineOf(translateLocal(), translateBase()) === "custom" ? (
                      <>
                        <Row title="服务商" subtitle="选一家，自动填地址和建议的模型">
                          <SelectBox
                            items={providerItems}
                            value={String(translateProvider())}
                            onChange={applyProvider}
                          />
                        </Row>
                        <Row divided title="接口地址" subtitle="OpenAI 格式，最后不用带 /chat/completions">
                          <InputBox
                            value={translateBase()}
                            placeholder="https://api.example.com/v1"
                            onChange={(value) => {
                              translateBase.set(value);
                              customBase.set(value);
                              Config.set("TranslateBaseUrl", value);
                              reloadSoon();
                            }}
                          />
                        </Row>
                        <Row divided title="API Key" subtitle="只存在这台电脑上；本机服务可以不填">
                          <InputBox
                            value={translateKey()}
                            masked={!keyVisible()}
                            onChange={(value) => {
                              translateKey.set(value);
                              Config.setTranslateKey(value);
                              reloadSoon();
                            }}
                            suffix={
                              <SmallButton
                                title={keyVisible() ? "隐藏" : "显示"}
                                onPress={() => keyVisible.set(!keyVisible())}
                              />
                            }
                          />
                        </Row>
                        <Row divided title="模型" subtitle="留空用服务商的默认模型">
                          <InputBox
                            value={translateModel()}
                            placeholder="deepseek-chat"
                            onChange={(value) => {
                              translateModel.set(value);
                              customModel.set(value);
                              Config.set("TranslateModel", value);
                              reloadSoon();
                            }}
                            suffix={
                              <Popover
                                open={modelsOpen()}
                                onOpenChange={(event) => {
                                  modelsOpen.set(event.open);
                                  if (event.open) {
                                    modelSearch.set("");
                                    loadModels();
                                  }
                                }}
                                placement="bottom"
                                align="end"
                                offset={6}
                                trigger={
                                  <SmallButton
                                    title="列表"
                                    onPress={() => {
                                      modelsOpen.set(!modelsOpen());
                                    }}
                                  />
                                }
                                popupStyle={{
                                  width: 300,
                                  backgroundColor: ui().card,
                                  borderWidth: 1,
                                  borderColor: ui().border,
                                  borderRadius: 10,
                                  padding: 8,
                                }}
                              >
                                <View style={{ gap: 6 }}>
                                  <InputBox
                                    value={modelSearch()}
                                    placeholder="搜模型"
                                    width={284}
                                    onChange={(value) => modelSearch.set(value)}
                                  />
                                  <Text style={{ color: ui().muted, fontSize: 11 }}>
                                    {modelsLoading()
                                      ? "正在拉模型列表…"
                                      : modelsText().startsWith("ERR:")
                                        ? modelsText().slice(4)
                                        : ""}
                                  </Text>
                                  <Scroll style={{ maxHeight: 240 }}>
                                    <View>
                                      {modelsText()
                                        .split("\n")
                                        .filter((name) => name !== "")
                                        .filter(
                                          (name) =>
                                            modelSearch().trim() === "" ||
                                            name
                                              .toLowerCase()
                                              .includes(modelSearch().trim().toLowerCase()),
                                        )
                                        .slice(0, 200)
                                        .map((name) => (
                                          <View
                                            onPress={() => {
                                              translateModel.set(name);
                                              customModel.set(name);
                                              Config.set("TranslateModel", name);
                                              reloadSoon();
                                              modelsOpen.set(false);
                                            }}
                                            style={{
                                              paddingTop: 6,
                                              paddingBottom: 6,
                                              paddingLeft: 8,
                                              paddingRight: 8,
                                              borderRadius: 6,
                                            }}
                                          >
                                            <Text style={{ color: ui().text, fontSize: 12 }}>
                                              {name}
                                            </Text>
                                          </View>
                                        ))}
                                    </View>
                                  </Scroll>
                                </View>
                              </Popover>
                            }
                          />
                        </Row>
                      </>
                    ) : null}
                    <Row
                      divided={engineOf(translateLocal(), translateBase()) === "custom"}
                      title="测试连接"
                      subtitle={testState() || "用「你好」试一下"}
                    >
                      <SmallButton title="测试" tone="soft" onPress={runTranslateTest} />
                    </Row>
                  </Card>
                </Section>
              ) : null}

              {engineOf(translateLocal(), translateBase()) === "bilibili" ? (
                <Section
                  title="哔哩哔哩 Index-Translate"
                  note="要翻译的文字会发到哔哩哔哩的服务器（index-translate.bilibili.com）"
                >
                  <Card>
                    <Row title="模型" subtitle="2B 最快；9B 译得更好一点，稍慢；35B-A3B 是预览版">
                      <SelectBox
                        items={biliModelItems}
                        value={translateModel() || "Index-Translate-2B"}
                        onChange={(value) => {
                          translateModel.set(value);
                          save("TranslateModel", value);
                        }}
                      />
                    </Row>
                    <Row divided title="测试连接" subtitle={testState() || "用「你好」试一下"}>
                      <SmallButton title="测试" tone="soft" onPress={runTranslateTest} />
                    </Row>
                  </Card>
                </Section>
              ) : null}

              {engineOf(translateLocal(), translateBase()) === "local" ? (
                <Section
                  title="离线翻译模型"
                  note="模型属于腾讯，用的是《腾讯混元社区许可协议》：不适用于欧盟、英国和韩国境内，月活超过 1 亿的产品要另外向腾讯申请。模型从 Hugging Face 下载，ArchType 不分发它。"
                >
                  <Card>
                    <Row title="翻译模型" subtitle={localSubtitle()}>
                      {localMissing() === "llama" && !localDownloadSupported ? null : (
                        <SmallButton
                          title={downloadButtonTitle(localBusy(), localMissing() === "ready")}
                          tone={localMissing() === "ready" || localBusy() ? "plain" : "accent"}
                          onPress={
                            localBusy()
                              ? cancelLocal
                              : localMissing() === "ready"
                                ? deleteLocal
                                : downloadLocal
                          }
                        />
                      )}
                    </Row>
                    {localBusy() ? (
                      <View style={{ paddingBottom: 12 }}>
                        <ProgressBar percent={localProgressPercent()} phase={downloadPulse()} />
                      </View>
                    ) : null}
                    {!localDownloadSupported || translateLlamaServer() !== "" ? (
                      <Row
                        divided
                        title="llama-server 路径"
                        subtitle="留空则从 PATH 或内置目录自动查找"
                      >
                        <InputBox
                          value={translateLlamaServer()}
                          placeholder={isWindows ? "例如：C:\\llama\\llama-server.exe" : "例如：/usr/bin/llama-server"}
                          onChange={(value) => {
                            translateLlamaServer.set(value);
                            save("TranslateLlamaServer", value.trim());
                            localMissing.set(Config.localMissing());
                          }}
                        />
                      </Row>
                    ) : null}
                  </Card>
                </Section>
              ) : null}
            </>
          ) : current() === 5 ? (
            (() => {
              const allLines = customWords()
                .split("\n")
                .filter((line) => line.trim() !== "" && !line.trimStart().startsWith("#"));
              const query = customSearch().trim().toLowerCase();
              const matched = allLines.filter((line) => {
                if (query === "") return true;
                const parts = line.split("\t");
                return (
                  (parts[1] ?? "").toLowerCase().includes(query) ||
                  (parts[0] ?? "").toLowerCase().includes(query)
                );
              });
              return (
                <>
                  {/* 自定义词：添加、删除、导入导出 */}
                  <Section title="添加词条">
                    <Card>
                      <Row title="词" subtitle="编码会按词自动填好，多音字请检查">
                        <InputBox
                          value={customWord()}
                          placeholder="例如：ArchType"
                          onChange={onCustomWordChange}
                        />
                      </Row>
                      <Row divided title="编码" subtitle="拼音（空格分开音节），也可以是 mail 这类字母">
                        <InputBox
                          value={customPinyin()}
                          placeholder="例如：arch 或 ni hao"
                          onChange={onCustomPinyinChange}
                        />
                      </Row>
                      <Row divided title="添加" subtitle={customMessage() || "添加到本机 custom.tsv，立即生效"}>
                        <SmallButton title="添加" tone="accent" onPress={addCustomWord} />
                      </Row>
                    </Card>
                  </Section>

                  <Section title="搜索与备份">
                    <Card>
                      <Row title="搜索" subtitle="按词或编码过滤">
                        <InputBox
                          value={customSearch()}
                          placeholder="输入词或编码"
                          onChange={(value) => customSearch.set(value)}
                        />
                      </Row>
                      <Row
                        divided
                        title="导入导出"
                        subtitle={
                          isWindows
                            ? "下载\\archtype-custom-words.tsv"
                            : "~/Downloads/archtype-custom-words.tsv"
                        }
                      >
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                          <SmallButton title="导出" onPress={exportCustomWords} />
                          <SmallButton title="导入" tone="soft" onPress={importCustomWords} />
                        </View>
                      </Row>
                    </Card>
                  </Section>

                  <Section
                    title="已保存词条"
                    badge={allLines.length > 0 ? `${matched.length} / ${allLines.length} 条` : undefined}
                  >
                    <Card>
                      {allLines.length > 0 ? (
                        matched.length > 0 ? (
                          matched.map((line, idx) => {
                            const parts = line.split("\t");
                            const code = parts[0] ?? "";
                            const word = parts[1] ?? code;
                            return (
                              <Row divided={idx > 0} title={word}>
                                <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                                  {code ? <Badge label={code} tone="soft" /> : null}
                                  <SmallButton title="删除" onPress={() => removeCustomWord(word)} />
                                </View>
                              </Row>
                            );
                          })
                        ) : (
                          <Row title="没找到" subtitle="换个词或编码再搜" />
                        )
                      ) : (
                        <Row title="还没有自定义词" subtitle="在上面的卡片里添加" />
                      )}
                    </Card>
                  </Section>
                </>
              );
            })()
          ) : current() === 7 ? (
            <>
              {/* 更新：检查更新、下载安装、自动检查与 Beta */}
              <Section title="版本">
                <Card>
                  <Row title={`当前版本 ${Config.version()}`} subtitle={updateSource}>
                    <SmallButton title="检查更新" tone="soft" onPress={runCheckUpdate} />
                  </Row>
                  <Row
                    divided
                    title={updateTitle()}
                    subtitle={
                      updateTag() !== "" && updatePlanData()?.reason
                        ? `${updateState()}｜${updatePlanData()?.reason}`
                        : updateState()
                    }
                  >
                    {updatePlanData()?.can_install ? (
                      updateInstallBusy() ? (
                        <SmallButton title="取消" onPress={() => Config.updateInstallCancel()} />
                      ) : (
                        <SmallButton title="下载并安装" tone="accent" onPress={startUpdateInstall} />
                      )
                    ) : updateTag() !== "" && updateUrl() ? (
                      <SmallButton
                        title="打开安装说明"
                        onPress={() => Config.openUrl(installGuideUrl)}
                      />
                    ) : null}
                  </Row>
                  {updateInstallBusy() ? (
                    <>
                      <Divider />
                      <View style={{ paddingTop: 12, paddingBottom: 12, gap: 8 }}>
                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 12,
                          }}
                        >
                          <Text style={{ color: ui().text, fontSize: 13 }}>{installStatusText()}</Text>
                          {updateProgressPercent() !== null ? (
                            <Text style={{ color: ui().accent, fontSize: 12, fontWeight: "700" }}>
                              {updateProgressPercent()}%
                            </Text>
                          ) : null}
                        </View>
                        <ProgressBar percent={updateProgressPercent()} phase={updatePulse()} />
                      </View>
                    </>
                  ) : installStatusText() !== "" ? (
                    <Row
                      divided
                      title={installStatusText()}
                      subtitle={
                        updateInstallState().startsWith("done:")
                          ? isWindows
                            ? "装好了重新打开设置或重开应用生效"
                            : isMac
                              ? "装好了重新打开设置生效"
                              : "装好了重启一次 fcitx5"
                          : undefined
                      }
                    >
                      {updateInstallState().startsWith("done:") ? (
                        <SmallButton
                          title={isLinux ? "重启输入法" : "重新打开设置"}
                          tone="accent"
                          onPress={() => Config.updateFinishRestart()}
                        />
                      ) : null}
                    </Row>
                  ) : null}
                </Card>
              </Section>

              {updateNotes() ? (
                <Section title="更新内容">
                  <Card padded>
                    <TextView
                      markdown={updateNotes()}
                      selectable
                      onLinkPress={(event) => Config.openUrl(event.url)}
                    />
                  </Card>
                </Section>
              ) : null}

              <Section title="自动">
                <Card>
                  <Row title="自动检查更新" subtitle="有新版本时发通知">
                    <Toggle
                      checked={checkUpdate()}
                      onChange={(on) => {
                        checkUpdate.set(on);
                        save("CheckUpdate", on ? "True" : "False");
                      }}
                    />
                  </Row>
                  <Row divided title="Beta 计划" subtitle="也接收预发布版的更新">
                    <Toggle
                      checked={betaUpdates()}
                      onChange={(on) => {
                        betaUpdates.set(on);
                        save("BetaUpdates", on ? "True" : "False");
                      }}
                    />
                  </Row>
                </Card>
              </Section>
            </>
          ) : (
            <Card>
              <Row title={pages[current()]} subtitle="这一页的设置在逐步迁移中" />
            </Card>
          )}
          </View>
        </Scroll>
      </View>
    </View>
  );
}

// 启动时就应用保存的主题与配色:否则 colorScheme / palette 还是默认值。
{
  const saved = Config.stateGet("theme") || "system";
  setColorScheme(schemeOf(saved));
  const savedPalette = Config.stateGet("palette");
  setPalette(savedPalette === "pink" ? "pink" : "blue");
}

mount(App);
