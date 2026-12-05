// 设置界面的配色：蓝白浅色与深蓝灰深色两套，ui() 跟着系统主题切换。
// 样式里写成 ui().xxx 的函数/属性只在渲染时读，主题一换就重算。
import { colorScheme, computed } from "nsh";

const lightUi = {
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
};

const darkUi = {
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
};

export const ui = computed(() => (colorScheme() === "dark" ? darkUi : lightUi));
