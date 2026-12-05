// 统计页的图表：热力键盘、比例条、条形图、键位小格、指标块。
import { colorScheme, Text, View } from "nsh";
import { ui } from "./theme";

export function formatNumber(value: number): string {
  return Math.round(value)
    .toString()
    .replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

export function Metric(props: {
  title: string;
  value: string;
  unit?: string;
  note?: string;
  accent?: boolean;
}) {
  return (
    <View style={{ flex: 1, gap: 4, paddingTop: 6, paddingBottom: 6 }}>
      <Text style={{ color: ui().muted, fontSize: 12, fontWeight: "500" }}>{props.title}</Text>
      <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 4 }}>
        <Text
          style={{
            color: props.accent ? ui().accent : ui().text,
            fontSize: 24,
            fontWeight: "800",
          }}
        >
          {props.value}
        </Text>
        {props.unit ? (
          <Text style={{ color: ui().muted, fontSize: 12, paddingBottom: 3 }}>{props.unit}</Text>
        ) : null}
      </View>
      {props.note ? <Text style={{ color: ui().muted, fontSize: 11 }}>{props.note}</Text> : null}
    </View>
  );
}

export function heatColor(count: number, max: number): string {
  if (count <= 0 || max <= 0) return colorScheme() === "dark" ? "#232C3B" : "#EEF2F9";
  const level = Math.max(1, Math.min(4, Math.ceil((count * 4) / max)));
  if (colorScheme() === "dark") {
    return [
      "#232C3B",
      "rgba(75, 139, 255, 0.22)",
      "rgba(75, 139, 255, 0.44)",
      "rgba(75, 139, 255, 0.70)",
      "#4B8BFF",
    ][level];
  }
  return [
    "#EEF2F9",
    "rgba(47, 111, 237, 0.18)",
    "rgba(47, 111, 237, 0.38)",
    "rgba(47, 111, 237, 0.64)",
    "#2F6FED",
  ][level];
}

export function KeyCap(props: { label: string; weight: number; count: number; max: number }) {
  const level =
    props.count <= 0 ? 0 : Math.max(1, Math.min(4, Math.ceil((props.count * 4) / props.max)));
  const background = heatColor(props.count, props.max);
  return (
    <View
      style={{
        width: props.weight * 36 - 4,
        height: 32,
        borderRadius: 6,
        backgroundColor: background,
        borderWidth: 1,
        borderColor: level >= 3 ? "transparent" : ui().divider,
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <Text
        style={{
          color: level >= 3 ? (colorScheme() === "dark" ? "#0B1B33" : "white") : ui().text,
          fontSize: 11,
          fontWeight: level >= 3 ? "600" : "500",
        }}
      >
        {props.label}
      </Text>
    </View>
  );
}

// 类型 / 模式页的固定分类色，保持与蓝白主色协调。
export const kindColors: Record<string, string> = {
  han: "#2F6FED",
  latin: "#0EA5E9",
  number: "#F59E0B",
  punct: "#8A98B0",
  emoji: "#EC4899",
  other: "#CBD5E4",
};

export const sourceColors: Record<string, string> = {
  quanpin: "#2F6FED",
  shuangpin: "#0EA5E9",
  english: "#F59E0B",
  translate: "#8B5CF6",
  wubi: "#10B981",
};

/* 比例图：一条按份额着色的横条，下面每项色块 + 名称 + 「次数 · 占比」。 */
export function RatioChart(props: {
  parts: { label: string; value: number; color: string }[];
  empty: string;
}) {
  const present = props.parts.filter((part) => part.value > 0);
  if (present.length === 0) {
    return <Text style={{ color: ui().muted, fontSize: 12, paddingTop: 10 }}>{props.empty}</Text>;
  }
  const total = present.reduce((sum, part) => sum + part.value, 0);
  return (
    <View style={{ gap: 10, paddingTop: 12 }}>
      <View
        style={{
          flexDirection: "row",
          width: "100%",
          height: 12,
          borderRadius: 6,
          gap: 2,
        }}
      >
        {present.map((part) => (
          <View
            style={{
              flex: part.value,
              backgroundColor: part.color,
              borderRadius: 3,
            }}
          />
        ))}
      </View>
      <View style={{ gap: 6, paddingTop: 2 }}>
        {present.map((part) => (
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <View
              style={{ width: 10, height: 10, borderRadius: 3, backgroundColor: part.color }}
            />
            <Text style={{ color: ui().text, fontSize: 13, flex: 1 }}>{part.label}</Text>
            <Text style={{ color: ui().muted, fontSize: 12 }}>
              {formatNumber(part.value)} · {Math.round((part.value / total) * 100)}%
            </Text>
          </View>
        ))}
      </View>
    </View>
  );
}

/* 横条行：名称 + 横条 + 右侧次数。 */
export function BarRow(props: { label: string; value: number; max: number; suffix: string }) {
  const pct = props.max > 0 ? Math.min(100, Math.round((props.value / props.max) * 100)) : 0;
  return (
    <View
      style={{ flexDirection: "row", alignItems: "center", gap: 12, paddingTop: 5, paddingBottom: 5 }}
    >
      <Text style={{ color: ui().text, fontSize: 13, width: 96 }}>{props.label}</Text>
      <View style={{ flex: 1, height: 8, borderRadius: 4, backgroundColor: ui().surfaceSoft }}>
        <View
          style={{
            width: `${pct}%`,
            height: 8,
            borderRadius: 4,
            backgroundColor: ui().accent,
          }}
        />
      </View>
      <Text style={{ color: ui().muted, fontSize: 12, width: 72, textAlign: "right" }}>
        {props.suffix}
      </Text>
    </View>
  );
}

export function KeyChip(props: { label: string; count: number; max: number }) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 6,
        backgroundColor: ui().surfaceSoft,
        borderWidth: 1,
        borderColor: ui().divider,
        borderRadius: 7,
        paddingLeft: 8,
        paddingRight: 8,
        paddingTop: 5,
        paddingBottom: 5,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
        <View
          style={{
            width: 9,
            height: 9,
            borderRadius: 2,
            backgroundColor: heatColor(props.count, props.max),
          }}
        />
        <Text style={{ color: ui().text, fontSize: 12, fontWeight: "500" }}>{props.label}</Text>
      </View>
      <Text style={{ color: ui().muted, fontSize: 11 }}>{formatNumber(props.count)}</Text>
    </View>
  );
}
