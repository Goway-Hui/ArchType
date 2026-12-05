// 设置界面的配色：蓝白与樱花粉白各含浅/深两套，ui() 跟着明暗与配色实时切换。
// 样式里写成 ui().xxx 的函数/属性只在渲染时读，切换主题或配色立刻重算。
import { colorScheme, computed, signal } from "nsh";

export type PaletteId = "blue" | "pink";

const paletteSignal = signal<PaletteId>("blue");

export function palette(): PaletteId {
  return paletteSignal();
}

export function setPalette(next: PaletteId): void {
  paletteSignal.set(next);
}

const blueLight = {
  page: "#F5F8FD",
  sidebar: "#E8F0FC",
  sidebarBorder: "#D7E3F7",
  card: "#FFFFFF",
  border: "#E2E8F2",
  divider: "#EDF2F8",
  surfaceSoft: "#F3F6FB",
  text: "#151D2B",
  muted: "#627086",
  accent: "#2F6FED",
  accentSoft: "#EAF1FE",
  trackOff: "#CBD5E4",
  success: "#16A34A",
  warning: "#D97706",
  heat: [
    "#EEF2F9",
    "rgba(47, 111, 237, 0.18)",
    "rgba(47, 111, 237, 0.38)",
    "rgba(47, 111, 237, 0.64)",
    "#2F6FED",
  ],
  heatOnAccent: "white",
};

const blueDark = {
  page: "#12161E",
  sidebar: "#171D28",
  sidebarBorder: "#232C3C",
  card: "#1B222E",
  border: "#2A3446",
  divider: "#232C3B",
  surfaceSoft: "#222B3A",
  text: "#ECF1F8",
  muted: "#8C9AB0",
  accent: "#4B8BFF",
  accentSoft: "#1F2E49",
  trackOff: "#374254",
  success: "#22C55E",
  warning: "#F59E0B",
  heat: [
    "#232C3B",
    "rgba(75, 139, 255, 0.22)",
    "rgba(75, 139, 255, 0.44)",
    "rgba(75, 139, 255, 0.70)",
    "#4B8BFF",
  ],
  heatOnAccent: "#0B1B33",
};

const pinkLight = {
  page: "#FDF7F9",
  sidebar: "#FBEAF0",
  sidebarBorder: "#F3D5E0",
  card: "#FFFFFF",
  border: "#F1E2E8",
  divider: "#F6ECF0",
  surfaceSoft: "#FAF2F5",
  text: "#261820",
  muted: "#7C6672",
  accent: "#E55381",
  accentSoft: "#FCEBF1",
  trackOff: "#DFCFD6",
  success: "#16A34A",
  warning: "#D97706",
  heat: [
    "#F7EDF1",
    "rgba(229, 83, 129, 0.18)",
    "rgba(229, 83, 129, 0.38)",
    "rgba(229, 83, 129, 0.64)",
    "#E55381",
  ],
  heatOnAccent: "white",
};

const pinkDark = {
  page: "#181216",
  sidebar: "#21171D",
  sidebarBorder: "#35242E",
  card: "#251B21",
  border: "#3B2B34",
  divider: "#30222A",
  surfaceSoft: "#2E2129",
  text: "#F7EEF2",
  muted: "#A68E9B",
  accent: "#F4729C",
  accentSoft: "#3B1F2B",
  trackOff: "#4A3842",
  success: "#22C55E",
  warning: "#F59E0B",
  heat: [
    "#30222A",
    "rgba(244, 114, 156, 0.22)",
    "rgba(244, 114, 156, 0.44)",
    "rgba(244, 114, 156, 0.70)",
    "#F4729C",
  ],
  heatOnAccent: "#2A0C18",
};

export const ui = computed(() => {
  const dark = colorScheme() === "dark";
  if (paletteSignal() === "pink") {
    return dark ? pinkDark : pinkLight;
  }
  return dark ? blueDark : blueLight;
});
