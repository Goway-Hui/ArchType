// 设置界面复用的基础控件：分组、卡片、分隔线、一行设置、嵌套子组、下拉、开关、小按钮、进度条……
// 样式都从 theme.ts 的 ui() 取，不在这里写死颜色。
import { Text, View } from "nsh";
import { Button, Input, Select, Switch } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import { ui } from "./theme";

export function SmallButton(props: {
  title: string;
  onPress: () => void;
  tone?: "accent" | "soft" | "plain";
  disabled?: boolean;
}) {
  return (
    <View
      style={{
        backgroundColor:
          props.tone === "accent"
            ? ui().accent
            : props.tone === "soft"
              ? ui().accentSoft
              : ui().card,
        borderWidth: 1,
        borderColor:
          props.tone === "accent"
            ? ui().accent
            : props.tone === "soft"
              ? ui().sidebarBorder
              : ui().border,
        borderRadius: 8,
        opacity: props.disabled ? 0.5 : 1,
      }}
    >
      <Button onPress={props.onPress} disabled={props.disabled}>
        <Text
          style={{
            color:
              props.tone === "accent"
                ? "white"
                : props.tone === "soft"
                  ? ui().accent
                  : ui().text,
            fontSize: 13,
            fontWeight: props.tone === "accent" ? "600" : "500",
            paddingLeft: 13,
            paddingRight: 13,
            paddingTop: 5,
            paddingBottom: 5,
          }}
        >
          {props.title}
        </Text>
      </Button>
    </View>
  );
}

export function InputBox(props: {
  value: string;
  placeholder?: string;
  masked?: boolean;
  width?: number;
  suffix?: JSX.Element;
  onChange: (value: string) => void;
}) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 4,
        backgroundColor: ui().surfaceSoft,
        borderWidth: 1,
        borderColor: ui().border,
        borderRadius: 8,
        width: props.width ?? 248,
        flexShrink: 0,
        paddingRight: props.suffix ? 5 : 0,
      }}
    >
      <Input
        value={props.value}
        placeholder={props.placeholder}
        masked={props.masked}
        style={{
          flex: 1,
          color: ui().text,
          paddingLeft: 10,
          paddingRight: 10,
          paddingTop: 7,
          paddingBottom: 7,
          fontSize: 13,
        }}
        onChange={(event) => props.onChange(event.value)}
      />
      {props.suffix ? props.suffix : null}
    </View>
  );
}

export function Section(props: {
  title?: string;
  badge?: string;
  note?: string;
  children: JSX.Element;
}) {
  return (
    <View style={{ gap: 8 }}>
      {props.title ? (
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            paddingLeft: 4,
            paddingRight: 4,
          }}
        >
          <Text style={{ color: ui().muted, fontSize: 12, fontWeight: "600" }}>{props.title}</Text>
          {props.badge ? <Badge label={props.badge} tone="soft" /> : null}
        </View>
      ) : null}
      {props.children}
      {props.note ? (
        <Text style={{ color: ui().muted, fontSize: 12, paddingLeft: 4, paddingRight: 4 }}>
          {props.note}
        </Text>
      ) : null}
    </View>
  );
}

export function Card(props: { padded?: boolean; children: JSX.Element }) {
  const padV = props.padded ? 18 : 6;
  return (
    <View
      style={{
        backgroundColor: ui().card,
        borderRadius: 12,
        borderWidth: 1,
        borderColor: ui().border,
        paddingLeft: 20,
        paddingRight: 20,
        paddingTop: padV,
        paddingBottom: padV,
      }}
    >
      {props.children}
    </View>
  );
}

export function Divider() {
  return <View style={{ height: 1, backgroundColor: ui().divider }} />;
}

export function SubGroup(props: { children: JSX.Element }) {
  return (
    <View
      style={{
        backgroundColor: ui().surfaceSoft,
        borderRadius: 10,
        borderWidth: 1,
        borderColor: ui().divider,
        paddingLeft: 14,
        paddingRight: 14,
        paddingTop: 2,
        paddingBottom: 2,
        marginTop: 2,
        marginBottom: 10,
      }}
    >
      {props.children}
    </View>
  );
}

export function Badge(props: { label: string; tone?: "accent" | "soft" | "muted" }) {
  return (
    <View
      style={{
        backgroundColor: props.tone === "muted" ? ui().surfaceSoft : ui().accentSoft,
        borderRadius: 999,
        paddingLeft: 8,
        paddingRight: 8,
        paddingTop: 2,
        paddingBottom: 2,
      }}
    >
      <Text
        style={{
          color: props.tone === "muted" ? ui().muted : ui().accent,
          fontSize: 11,
          fontWeight: "600",
        }}
      >
        {props.label}
      </Text>
    </View>
  );
}

export function StatusDot(props: { color: string }) {
  return (
    <View
      style={{
        width: 8,
        height: 8,
        borderRadius: 4,
        backgroundColor: props.color,
        flexShrink: 0,
      }}
    />
  );
}

export function Row(props: {
  title: string;
  subtitle?: string;
  divided?: boolean;
  compact?: boolean;
  leading?: JSX.Element;
  children?: JSX.Element;
}) {
  const padV = props.compact ? 9 : 12;
  return (
    <>
      {props.divided ? <Divider /> : null}
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          paddingTop: padV,
          paddingBottom: padV,
          gap: 16,
        }}
      >
        <View style={{ flex: 1, gap: 3 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            {props.leading}
            <Text style={{ color: ui().text, fontSize: 14, fontWeight: "500" }}>{props.title}</Text>
          </View>
          {props.subtitle ? (
            <Text style={{ color: ui().muted, fontSize: 12 }}>{props.subtitle}</Text>
          ) : null}
        </View>
        {props.children}
      </View>
    </>
  );
}

export function SelectBox(props: {
  items: { value: string; title: string }[];
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <Select
      items={props.items}
      value={props.value}
      onChange={(e) => props.onChange(e.value ?? "")}
      cover={false}
      align="end"
      offset={6}
      popupStyle={{
        backgroundColor: ui().card,
        borderWidth: 1,
        borderColor: ui().border,
        borderRadius: 10,
        padding: 4,
        minWidth: 168,
      }}
      renderItem={(entry) => {
        const chosen = entry.value === props.value;
        return (
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 12,
              paddingLeft: 10,
              paddingRight: 10,
              paddingTop: 8,
              paddingBottom: 8,
              borderRadius: 6,
              backgroundColor: chosen ? ui().accentSoft : ui().card,
            }}
          >
            <Text
              style={{
                color: chosen ? ui().accent : ui().text,
                fontSize: 13,
                fontWeight: chosen ? "600" : "400",
              }}
            >
              {entry.title}
            </Text>
            {chosen ? <Text style={{ color: ui().accent, fontSize: 12, fontWeight: "700" }}>✓</Text> : null}
          </View>
        );
      }}
      trigger={
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            paddingTop: 6,
            paddingBottom: 6,
            paddingLeft: 11,
            paddingRight: 10,
            borderRadius: 8,
            borderWidth: 1,
            borderColor: ui().border,
            backgroundColor: ui().card,
            minWidth: 124,
            justifyContent: "space-between",
          }}
        >
          <Text style={{ color: ui().text, fontSize: 13 }}>
            {props.items.find((item) => item.value === props.value)?.title ?? "选择"}
          </Text>
          <Text style={{ color: ui().muted, fontSize: 10 }}>▾</Text>
        </View>
      }
    />
  );
}

// 标题右侧的窗口按钮：柔和圆形浅蓝灰底，融入蓝白风格。
export function WindowButton(props: { title: string; onPress: () => void; children: JSX.Element }) {
  return (
    <View
      accessibilityLabel={props.title}
      onPress={props.onPress}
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
      {props.children}
    </View>
  );
}

// 一体化分段步进器：[ − | 数值 | + ]
export function StepInput(props: {
  value: number;
  min: number;
  max: number;
  onChange: (value: number) => void;
}) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        backgroundColor: ui().card,
        borderWidth: 1,
        borderColor: ui().border,
        borderRadius: 8,
      }}
    >
      <View
        style={{
          width: 28,
          height: 28,
          alignItems: "center",
          justifyContent: "center",
          opacity: props.value <= props.min ? 0.35 : 1,
        }}
      >
        <Button
          disabled={props.value <= props.min}
          onPress={() => props.onChange(Math.max(props.min, props.value - 1))}
        >
          <Text style={{ color: ui().text, fontSize: 15 }}>−</Text>
        </Button>
      </View>
      <View style={{ width: 1, height: 16, backgroundColor: ui().divider }} />
      <Text
        style={{
          color: ui().text,
          fontSize: 13,
          fontWeight: "600",
          width: 36,
          textAlign: "center",
        }}
      >
        {props.value}
      </Text>
      <View style={{ width: 1, height: 16, backgroundColor: ui().divider }} />
      <View
        style={{
          width: 28,
          height: 28,
          alignItems: "center",
          justifyContent: "center",
          opacity: props.value >= props.max ? 0.35 : 1,
        }}
      >
        <Button
          disabled={props.value >= props.max}
          onPress={() => props.onChange(Math.min(props.max, props.value + 1))}
        >
          <Text style={{ color: ui().text, fontSize: 15 }}>+</Text>
        </Button>
      </View>
    </View>
  );
}

export function RadioDot(props: { selected: boolean }) {
  return (
    <View
      style={{
        width: 18,
        height: 18,
        borderRadius: 9,
        borderWidth: 2,
        borderColor: props.selected ? ui().accent : ui().trackOff,
        backgroundColor: props.selected ? ui().accentSoft : "transparent",
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      {props.selected ? (
        <View style={{ width: 8, height: 8, borderRadius: 4, backgroundColor: ui().accent }} />
      ) : null}
    </View>
  );
}

export function ProgressBar(props: { percent: number | null; phase?: number }) {
  return (
    <View style={{ width: "100%" }}>
      {props.percent !== null ? (
        <View
          style={{
            width: "100%",
            height: 6,
            borderRadius: 3,
            backgroundColor: ui().divider,
          }}
        >
          <View
            style={{
              width: `${Math.max(0, Math.min(100, Math.round(props.percent)))}%`,
              height: 6,
              borderRadius: 3,
              backgroundColor: ui().accent,
            }}
          />
        </View>
      ) : (
        (() => {
          // 正在连接 / 未知总大小 / 授权安装阶段：往返滑动的占位条
          const step = (props.phase ?? 0) % 14;
          const left = step <= 7 ? step : 14 - step;
          const right = 7 - left;
          return (
            <View
              style={{
                flexDirection: "row",
                width: "100%",
                height: 6,
                borderRadius: 3,
                backgroundColor: ui().divider,
              }}
            >
              {left > 0 ? <View style={{ flex: left }} /> : null}
              <View style={{ flex: 3, height: 6, borderRadius: 3, backgroundColor: ui().accent }} />
              {right > 0 ? <View style={{ flex: right }} /> : null}
            </View>
          );
        })()
      )}
    </View>
  );
}

export function PaletteChip(props: {
  label: string;
  dotColor: string;
  softColor: string;
  selected: boolean;
  onPress: () => void;
}) {
  return (
    <View
      onPress={props.onPress}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 7,
        paddingLeft: 10,
        paddingRight: 12,
        paddingTop: 6,
        paddingBottom: 6,
        borderRadius: 9,
        borderWidth: 1,
        borderColor: props.selected ? ui().accent : ui().border,
        backgroundColor: props.selected ? ui().accentSoft : ui().card,
      }}
    >
      <View
        style={{
          width: 16,
          height: 16,
          borderRadius: 8,
          backgroundColor: props.softColor,
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <View
          style={{
            width: 10,
            height: 10,
            borderRadius: 5,
            backgroundColor: props.dotColor,
          }}
        />
      </View>
      <Text
        style={{
          color: props.selected ? ui().accent : ui().text,
          fontSize: 13,
          fontWeight: props.selected ? "600" : "500",
        }}
      >
        {props.label}
      </Text>
    </View>
  );
}

export function Toggle(props: { checked: boolean; disabled?: boolean; onChange: (on: boolean) => void }) {
  return (
    <Switch
      checked={props.checked}
      disabled={props.disabled ?? false}
      onChange={(e) => props.onChange(e.checked)}
      trackStyle={{
        width: 40,
        height: 22,
        borderRadius: 11,
        padding: 2,
        backgroundColor: props.checked ? ui().accent : ui().trackOff,
      }}
      thumbStyle={{
        width: 18,
        height: 18,
        borderRadius: 9,
        backgroundColor: "white",
        marginLeft: props.checked ? 18 : 0,
      }}
    />
  );
}
