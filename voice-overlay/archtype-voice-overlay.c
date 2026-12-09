//! 语音浮条（Wayland / layer-shell 版）：和 GNOME 扩展的 voice.js 画同一条——
//! 蓝色话筒（外圈跟着音量呼吸）、「正在听… 离线」、24 根跟着真实音量跳的竖条，
//! 光标右边再画 5 根蓝色竖条，像光标裂成了声波。
//!
//! 数据来自 fcitx5 里的 ArchType 插件：它发现 BUS_NAME 被注册，就不再在候选框里写文字提示，
//! 改为每 50 毫秒发一次 State 信号（状态、文字、音量、光标矩形）。每画好一个状态回一个 Ack；
//! 一次说话里等不到回执，插件就退回候选框里的文字提示（#170），所以没有回执会退化成方块。
//!
//! 构建：pkg-config gtk4 gtk4-layer-shell-0
//! 用：archtype-voice-overlay（常驻；退出后插件自动退回候选框提示）

#include <math.h>
#include <stdio.h>
#include <string.h>

#include <gtk/gtk.h>
#include <gtk4-layer-shell.h>

#define BUS_NAME "io.github.gowayhui.ArchType.VoiceOverlay"
#define OBJECT_PATH "/io/github/gowayhui/ArchType"
#define INTERFACE "io.github.gowayhui.ArchType.Voice1"

enum {
    ST_HIDE = 0,
    ST_LISTENING = 1,
    ST_RECOGNIZING = 2,
    ST_DONE = 3,
    ST_ERROR = 4,
};

#define BAR_COUNT 24
#define BAR_W 3.0
#define BAR_PITCH 5.5
#define BAR_MIN 4.0
#define BAR_MAX 30.0
#define BARS_H 34.0
#define MIC_SIZE 46.0
#define MIC_R 15.0
#define HALO_R0 16.0
#define HALO_R1 22.5

static const double BLUE[3] = {47.0 / 255.0, 111.0 / 255.0, 237.0 / 255.0};
static const double PINK[3] = {229.0 / 255.0, 83.0 / 255.0, 129.0 / 255.0};

typedef struct {
    GtkApplication *app;
    GtkWindow *win;

    GtkWidget *pill;
    GtkWidget *mic;
    GtkWidget *label;
    GtkWidget *wave;

    gboolean pink;
    gint64 palette_checked_us;

    guint32 state;
    char label_text[256];
    double level_smooth;
    double level_target;
    double bars[BAR_COUNT];
    double t;
    int64_t last_frame_us;
    int64_t last_signal_us;

    gboolean has_rect;
    gboolean relative;
    double rect_x, rect_y, rect_w, rect_h;

    double opacity;
    double opacity_target;

    guint tick_id;
    guint hide_id;
    guint tick_count;

    GDBusConnection *bus;
    guint sub_id;
} Overlay;

static double clampd(double v, double lo, double hi) {
    return v < lo ? lo : (v > hi ? hi : v);
}

static void rounded_rect(cairo_t *cr, double x, double y, double w, double h, double r) {
    r = fmin(r, fmin(w / 2, h / 2));
    cairo_new_sub_path(cr);
    cairo_arc(cr, x + w - r, y + r, r, -M_PI / 2, 0);
    cairo_arc(cr, x + w - r, y + h - r, r, 0, M_PI / 2);
    cairo_arc(cr, x + r, y + h - r, r, M_PI / 2, M_PI);
    cairo_arc(cr, x + r, y + r, r, M_PI, 1.5 * M_PI);
    cairo_close_path(cr);
}

/// 插件给的音量 0–100（-60 dB 到 -10 dB），安静房间大概 20 以下。
/// 说话时整体在 0.5–1 之间，乘个增益让波形像宣传片里那样站得起来。
static double level_to_voice(int level) {
    double v = clampd((level - 20.0) / 60.0, 0, 1);
    return clampd(1.6 * pow(v, 0.9), 0, 1);
}

/// 读取 $XDG_STATE_HOME/archtype/state.json（默认 ~/.local/state/archtype/state.json）的 "palette" 字段（1 秒缓存），
/// 与 settings-nsh 的 state_home() 保持一致，支持蓝白/粉白实时切换。
static void refresh_palette(Overlay *o) {
    gint64 now = g_get_monotonic_time();
    if (o->palette_checked_us && now - o->palette_checked_us < G_USEC_PER_SEC) {
        return;
    }
    o->palette_checked_us = now;

    gboolean pink = FALSE;
    const char *state_dir = g_getenv("XDG_STATE_HOME");
    char *path = NULL;
    if (state_dir && *state_dir) {
        path = g_build_filename(state_dir, "archtype", "state.json", NULL);
    } else {
        const char *home = g_get_home_dir();
        if (home && *home) {
            path = g_build_filename(home, ".local", "state", "archtype", "state.json", NULL);
        }
    }
    if (path) {
        char *contents = NULL;
        if (g_file_get_contents(path, &contents, NULL, NULL) && contents) {
            const char *p = strstr(contents, "\"palette\"");
            if (p) {
                p += strlen("\"palette\"");
                while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') p++;
                if (*p == ':') {
                    p++;
                    while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') p++;
                    if (strncmp(p, "\"pink\"", 6) == 0) {
                        pink = TRUE;
                    }
                }
            }
            g_free(contents);
        }
        g_free(path);
    }
    o->pink = pink;
    if (o->pill) {
        if (pink) {
            gtk_widget_add_css_class(o->pill, "pink");
        } else {
            gtk_widget_remove_css_class(o->pill, "pink");
        }
    }
    if (o->label) {
        if (pink) {
            gtk_widget_add_css_class(o->label, "pink");
        } else {
            gtk_widget_remove_css_class(o->label, "pink");
        }
    }
}

static void draw_mic(GtkDrawingArea *area, cairo_t *cr, int width, int height, gpointer data) {
    (void)area;
    (void)width;
    Overlay *o = data;
    const double *accent = o->pink ? PINK : BLUE;
    double k = height / MIC_SIZE;
    cairo_scale(cr, k, k);
    double cx = MIC_SIZE / 2, cy = MIC_SIZE / 2;

    cairo_set_source_rgba(cr, accent[0], accent[1], accent[2],
                          0.16);
    cairo_arc(cr, cx, cy, HALO_R0 + (HALO_R1 - HALO_R0) * o->level_smooth, 0, 2 * M_PI);
    cairo_fill(cr);

    cairo_set_source_rgb(cr, accent[0], accent[1], accent[2]);
    cairo_arc(cr, cx, cy, MIC_R, 0, 2 * M_PI);
    cairo_fill(cr);

    // 白色话筒：头、托、柄
    cairo_set_source_rgb(cr, 1, 1, 1);
    rounded_rect(cr, cx - 3.2, cy - 8.2, 6.4, 10.8, 3.2);
    cairo_fill(cr);
    cairo_set_line_width(cr, 1.6);
    cairo_set_line_cap(cr, CAIRO_LINE_CAP_ROUND);
    cairo_arc(cr, cx, cy - 1.4, 5.4, 0.15 * M_PI, 0.85 * M_PI);
    cairo_stroke(cr);
    cairo_move_to(cr, cx, cy + 4);
    cairo_line_to(cr, cx, cy + 7.2);
    cairo_stroke(cr);
}

static void draw_wave(GtkDrawingArea *area, cairo_t *cr, int width, int height, gpointer data) {
    (void)area;
    (void)width;
    Overlay *o = data;
    const double *accent = o->pink ? PINK : BLUE;
    double k = height / BARS_H;
    cairo_scale(cr, k, k);
    double env = o->state == ST_LISTENING ? o->level_smooth : 0;
    cairo_set_source_rgba(cr, accent[0], accent[1], accent[2], 0.55 + 0.45 * env);
    for (int i = 0; i < BAR_COUNT; i++) {
        double bh = BAR_MIN + (BAR_MAX - BAR_MIN) * clampd(o->bars[i], 0, 1);
        rounded_rect(cr, i * BAR_PITCH, (BARS_H - bh) / 2, BAR_W, bh, BAR_W / 2);
    }
    cairo_fill(cr);
}

/// 第 i 根竖条该有多高（0–1）：真实音量乘上一道从左往右走的起伏，安静时全部矮下去。
static double bar_target(Overlay *o, int i) {
    double t = o->t;
    if (o->state == ST_RECOGNIZING) {
        double v = sin(t * 7 - i * 0.45);
        return 0.12 * (v > 0 ? v : 0);
    }
    if (o->state != ST_LISTENING) {
        return 0;
    }
    double syl = 0.5 + 0.5 * sin(2 * M_PI * 3.1 * t - i * 0.35 + 0.8 * sin(2 * M_PI * 0.8 * t));
    double v = 0.3 + 0.7 * fabs(sin(2 * M_PI * (1.7 + 0.23 * i) * t + i * 2.1));
    return o->level_smooth * (0.25 + 0.75 * syl) * v;
}

static gboolean tick_cb(gpointer data) {
    Overlay *o = data;
    int64_t now = g_get_monotonic_time();
    double dt = o->last_frame_us ? fmin(0.1, (now - o->last_frame_us) / 1e6) : 1.0 / 60;
    o->last_frame_us = now;
    o->t += dt;

    // 插件没了（fcitx5 退出、崩溃）就自己收起
    if (o->state != ST_HIDE && o->state != ST_DONE && o->last_signal_us &&
        now - o->last_signal_us > 1500 * 1000) {
        o->state = ST_HIDE;
        o->opacity_target = 0;
    }

    double rate = o->level_target > o->level_smooth ? 18 : 5;
    o->level_smooth += (o->level_target - o->level_smooth) * (1 - exp(-rate * dt));
    for (int i = 0; i < BAR_COUNT; i++) {
        o->bars[i] += (bar_target(o, i) - o->bars[i]) * (1 - exp(-16 * dt));
    }

    o->opacity += (o->opacity_target - o->opacity) * (1 - exp(-14 * dt));
    if (o->state == ST_HIDE && o->opacity < 0.02) {
        o->opacity = 0;
        gtk_widget_set_opacity(GTK_WIDGET(o->win), 0);
        gtk_widget_set_visible(GTK_WIDGET(o->win), FALSE);
        // 完全收起后停止 60 FPS 定时器，避免后台常驻时无谓唤醒 CPU
        o->tick_id = 0;
        o->last_frame_us = 0;
        return G_SOURCE_REMOVE;
    }
    gtk_widget_set_opacity(GTK_WIDGET(o->win), o->opacity);

    gtk_widget_queue_draw(o->mic);
    gtk_widget_queue_draw(o->wave);
    return G_SOURCE_CONTINUE;
}

static void ensure_tick(Overlay *o) {
    if (!o->tick_id) {
        o->last_frame_us = 0;
        o->tick_id = g_timeout_add(16, tick_cb, o);
    }
}

/// 在 GdkSurface 真正就绪后应用空输入区域，确保 GTK4 layer-shell 窗口真正鼠标穿透。
static void apply_click_through(GtkWidget *widget, gpointer data) {
    (void)data;
    GdkSurface *surface = gtk_native_get_surface(GTK_NATIVE(widget));
    if (!surface) {
        return;
    }
    cairo_region_t *empty = cairo_region_create();
    gdk_surface_set_input_region(surface, empty);
    cairo_region_destroy(empty);
}

/// 点落在哪块屏；不在任何屏上返回 NULL（调用方再回退）。
static GdkMonitor *monitor_at(GdkDisplay *display, int x, int y) {
    GListModel *mons = gdk_display_get_monitors(display);
    guint n = g_list_model_get_n_items(mons);
    for (guint i = 0; i < n; i++) {
        GdkMonitor *m = g_list_model_get_item(mons, i);
        GdkRectangle geo;
        gdk_monitor_get_geometry(m, &geo);
        if (x >= geo.x && x < geo.x + geo.width && y >= geo.y && y < geo.y + geo.height) {
            return m;
        }
        g_object_unref(m);
    }
    return NULL;
}

/// 按 connector 名找屏（niri 的 focused-output 给的就是这个，比如 HDMI-A-1）。
static GdkMonitor *monitor_by_name(GdkDisplay *display, const char *name) {
    if (!name || !*name) {
        return NULL;
    }
    GListModel *mons = gdk_display_get_monitors(display);
    guint n = g_list_model_get_n_items(mons);
    for (guint i = 0; i < n; i++) {
        GdkMonitor *m = g_list_model_get_item(mons, i);
        if (g_strcmp0(gdk_monitor_get_connector(m), name) == 0) {
            return m;
        }
        g_object_unref(m);
    }
    return NULL;
}

/// 当前聚焦的屏（niri 的 focused-output）。应用拿不到光标时（微信这类），
/// 浮条跟着聚焦屏走，别落到另一块屏上。1 秒缓存，避免 50ms 一次起进程。
static const char *focused_output_name(void) {
    static char name[64];
    static gint64 cached_at;
    static gboolean has_cache;
    gint64 now = g_get_monotonic_time();
    // 命中时缓存 1 秒；非 niri 桌面未命中时负缓存 5 秒，避免 50ms 一次同步 fork 阻塞 UI
    gint64 ttl = name[0] ? (1 * G_USEC_PER_SEC) : (5 * G_USEC_PER_SEC);
    if (has_cache && now - cached_at < ttl) {
        return name;
    }
    cached_at = now;
    has_cache = TRUE;
    name[0] = 0;
    FILE *pipe = popen("niri msg --json focused-output 2>/dev/null", "r");
    if (!pipe) {
        return name;
    }
    char buf[4096];
    size_t len = fread(buf, 1, sizeof(buf) - 1, pipe);
    pclose(pipe);
    buf[len] = 0;
    const char *key = "\"name\":\"";
    char *found = strstr(buf, key);
    if (found) {
        found += strlen(key);
        char *end = strchr(found, '"');
        if (end && (size_t)(end - found) < sizeof(name)) {
            size_t n = (size_t)(end - found);
            memcpy(name, found, n);
            name[n] = 0;
        }
    }
    return name;
}

static void place(Overlay *o) {
    GtkWidget *pill = gtk_window_get_child(o->win);
    if (!pill) {
        return;
    }
    int pw = 0, ph = 0, minw = 0, minh = 0;
    gtk_widget_measure(pill, GTK_ORIENTATION_HORIZONTAL, -1, &minw, &pw, NULL, NULL);
    gtk_widget_measure(pill, GTK_ORIENTATION_VERTICAL, -1, &minh, &ph, NULL, NULL);
    if (pw < minw) pw = minw;
    if (ph < minh) ph = minh;
    gtk_window_set_default_size(o->win, pw, ph);

    GdkDisplay *display = gtk_widget_get_display(GTK_WIDGET(o->win));
    // 只认「屏幕坐标」的光标矩形；相对窗口的（微信）和没有光标的，跟聚焦屏走
    GdkMonitor *monitor = NULL;
    if (o->has_rect && !o->relative) {
        monitor = monitor_at(display, (int)o->rect_x, (int)o->rect_y);
    }
    if (!monitor) {
        monitor = monitor_by_name(display, focused_output_name());
    }
    if (!monitor) {
        GListModel *mons = gdk_display_get_monitors(display);
        if (g_list_model_get_n_items(mons) > 0) {
            monitor = g_list_model_get_item(mons, 0);
        }
    }
    if (!monitor) {
        return;
    }
    GdkRectangle geo;
    gdk_monitor_get_geometry(monitor, &geo);
    gtk_layer_set_monitor(o->win, monitor);

    int x, y;
    if (o->has_rect && !o->relative && o->rect_w > 0 && o->rect_h > 0) {
        x = (int)(o->rect_x - 10);
        y = (int)(o->rect_y + o->rect_h + 10);
        if (y + ph > geo.y + geo.height) {
            y = (int)(o->rect_y - ph - 10);
        }
    } else {
        // 应用没给光标位置：放在屏幕下方正中
        x = geo.x + (geo.width - pw) / 2;
        y = geo.y + geo.height - ph - 96;
    }
    x = (int)clampd(x, geo.x + 8, geo.x + geo.width - pw - 8);
    y = (int)clampd(y, geo.y + 8, geo.y + geo.height - ph - 8);

    gtk_layer_set_margin(o->win, GTK_LAYER_SHELL_EDGE_LEFT, x - geo.x);
    gtk_layer_set_margin(o->win, GTK_LAYER_SHELL_EDGE_TOP, y - geo.y);
    g_object_unref(monitor);
}

static void hide_now(Overlay *o) {
    if (o->hide_id) {
        g_source_remove(o->hide_id);
        o->hide_id = 0;
    }
    o->state = ST_HIDE;
    o->opacity_target = 0;
}

static gboolean hide_cb(gpointer data) {
    Overlay *o = data;
    o->hide_id = 0;
    hide_now(o);
    return G_SOURCE_REMOVE;
}

static void on_state(Overlay *o, guint32 state, const char *label, int level,
                     int x, int y, int w, int h, gboolean relative, double scale) {
    o->relative = relative;
    o->last_signal_us = g_get_monotonic_time();
    if (state == ST_HIDE) {
        if (o->state != ST_DONE) {
            hide_now(o);
        }
        return;
    }
    if (w > 0 && h > 0) {
        // !relative 时插件传物理像素坐标，而 GDK monitor geometry 是逻辑像素，按 scale 折算。
        double k = (!relative && scale > 0.0) ? scale : 1.0;
        o->has_rect = TRUE;
        o->rect_x = x / k;
        o->rect_y = y / k;
        o->rect_w = w / k;
        o->rect_h = h / k;
    } else {
        o->has_rect = FALSE;
    }

    if (o->hide_id) {
        g_source_remove(o->hide_id);
        o->hide_id = 0;
    }
    o->state = state;
    g_strlcpy(o->label_text, label ? label : "", sizeof(o->label_text));
    gtk_label_set_text(GTK_LABEL(o->label), o->label_text);
    gtk_widget_remove_css_class(o->label, "error");
    if (state == ST_ERROR) {
        gtk_widget_add_css_class(o->label, "error");
    }

    o->level_target = state == ST_LISTENING ? level_to_voice(level) : 0;
    refresh_palette(o);

    gtk_widget_set_visible(GTK_WIDGET(o->win), TRUE);
    apply_click_through(GTK_WIDGET(o->win), NULL);
    o->opacity_target = 1;
    ensure_tick(o);
    place(o);
    if (state == ST_DONE) {
        o->hide_id = g_timeout_add(350, hide_cb, o);
    }
}

static void on_signal(GDBusConnection *conn, const gchar *sender, const gchar *path,
                      const gchar *iface, const gchar *signal, GVariant *params, gpointer data) {

    (void)path;
    (void)iface;
    (void)signal;
    Overlay *o = data;
    if (!params || !g_variant_is_of_type(params, G_VARIANT_TYPE("(usiiiiibd)"))) {
        return;
    }
    guint32 state = ST_HIDE;
    const gchar *label = "";
    gint32 level = 0, x = 0, y = 0, w = 0, h = 0;
    gboolean relative = FALSE;
    gdouble scale = 1.0;
    g_variant_get(params, "(usiiiiibd)", &state, &label, &level, &x, &y, &w, &h, &relative, &scale);
    on_state(o, state, label, level, x, y, w, h, relative, scale);
    if (state != ST_HIDE) {
        GError *err = NULL;
        g_dbus_connection_emit_signal(conn, sender, OBJECT_PATH, INTERFACE, "Ack",
                                      g_variant_new("(u)", state), &err);
        if (err) {
            g_warning("Ack 发不出去：%s", err->message);
            g_error_free(err);
        }
    }
}

static void on_name_acquired(GDBusConnection *conn, const gchar *name, gpointer data) {
    Overlay *o = data;
    if (o->bus && o->sub_id) {
        g_dbus_connection_signal_unsubscribe(o->bus, o->sub_id);
        o->sub_id = 0;
    }
    o->bus = conn;
    o->sub_id = g_dbus_connection_signal_subscribe(
        conn, NULL, INTERFACE, "State", OBJECT_PATH, NULL, G_DBUS_SIGNAL_FLAGS_NONE, on_signal, o,
        NULL);
    g_print("语音浮条已就绪（%s）\n", name);
}

static void on_name_lost(GDBusConnection *conn, const gchar *name, gpointer data) {
    Overlay *o = data;
    if (o && o->bus && o->sub_id) {
        g_dbus_connection_signal_unsubscribe(o->bus, o->sub_id);
        o->sub_id = 0;
    }
    if (o && conn == o->bus) {
        o->bus = NULL;
    }
    g_printerr("注册 %s 失败（可能已有别的浮条在跑）\n", name);
}

static void activate(GtkApplication *app, gpointer data) {
    Overlay *o = data;

    GtkWidget *win = gtk_application_window_new(app);
    o->win = GTK_WINDOW(win);
    gtk_window_set_decorated(o->win, FALSE);
    gtk_window_set_resizable(o->win, FALSE);
    gtk_widget_set_focusable(GTK_WIDGET(o->win), FALSE);

    gtk_layer_init_for_window(o->win);
    gtk_layer_set_namespace(o->win, "archtype-voice-overlay");
    gtk_layer_set_layer(o->win, GTK_LAYER_SHELL_LAYER_OVERLAY);
    gtk_layer_set_anchor(o->win, GTK_LAYER_SHELL_EDGE_TOP, TRUE);
    gtk_layer_set_anchor(o->win, GTK_LAYER_SHELL_EDGE_LEFT, TRUE);
    gtk_layer_set_keyboard_mode(o->win, GTK_LAYER_SHELL_KEYBOARD_MODE_NONE);
    // 不设这个的话 layer-shell 窗口的四角是合成器画的实底黑角
    gtk_widget_add_css_class(GTK_WIDGET(o->win), "transparent");
    // 抗锯齿圆角：pill 自身的圆角 14px，比它小就裁不干净
    gtk_widget_set_overflow(GTK_WIDGET(o->win), GTK_OVERFLOW_HIDDEN);

    GtkWidget *pill = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 0);
    o->pill = pill;
    gtk_widget_add_css_class(pill, "archtype-voice-pill");

    o->mic = gtk_drawing_area_new();
    gtk_widget_set_size_request(o->mic, (int)MIC_SIZE, (int)MIC_SIZE);
    gtk_widget_set_valign(o->mic, GTK_ALIGN_CENTER);
    gtk_widget_set_halign(o->mic, GTK_ALIGN_CENTER);
    gtk_drawing_area_set_draw_func(GTK_DRAWING_AREA(o->mic), draw_mic, o, NULL);
    gtk_box_append(GTK_BOX(pill), o->mic);

    o->label = gtk_label_new("正在听…");
    gtk_widget_add_css_class(o->label, "archtype-voice-label");
    gtk_widget_set_valign(o->label, GTK_ALIGN_CENTER);
    gtk_box_append(GTK_BOX(pill), o->label);

    o->wave = gtk_drawing_area_new();
    gtk_widget_set_size_request(o->wave, 130, (int)BARS_H);
    gtk_widget_set_valign(o->wave, GTK_ALIGN_CENTER);
    gtk_drawing_area_set_draw_func(GTK_DRAWING_AREA(o->wave), draw_wave, o, NULL);
    gtk_box_append(GTK_BOX(pill), o->wave);

    gtk_window_set_child(o->win, pill);

    GtkCssProvider *css = gtk_css_provider_new();
    gtk_css_provider_load_from_string(css,
        // 顶层窗口的默认底色是实色，四角会露出主题的深色块：把窗口背景透明掉，pill 自己画底。
        // 主题（libadwaita / adw-gtk3）用 window.background，比 .transparent 更具体，
        // 所以这里同时点名窗口节点和它的 background 节点。GTK CSS 不支持 !important（写了
        // 整条规则会被丢掉，四角又会露出来），别再加。
        "window.transparent,"
        "window.transparent.background,"
        ".transparent.background,"
        ".transparent > .background,"
        ".transparent .background {"
        "  background: none;"
        "  background-color: transparent;"
        "}"
        // 圆角裁剪靠代码里的 gtk_widget_set_overflow（GTK CSS 没有 overflow 属性）
        "window.transparent {"
        "  border-radius: 14px;"
        "}"
        ".archtype-voice-pill {"
        "  background-color: #ffffff;"
        "  border: 1.5px solid #e2e8f2;"
        "  border-radius: 14px;"
        "  box-shadow: 0 4px 18px 0 rgba(21, 29, 43, 0.14);"
        "  padding: 3px 16px 3px 4px;"
        "}"
        ".archtype-voice-pill.pink {"
        "  border-color: #f1e2e8;"
        "  box-shadow: 0 4px 18px 0 rgba(229, 83, 129, 0.16);"
        "}"
        ".archtype-voice-label {"
        "  color: #151d2b;"
        "  font-size: 15px;"
        "  font-weight: 500;"
        "  margin-left: 4px;"
        "}"
        ".archtype-voice-label.pink { color: #261820; }"
        ".archtype-voice-label.error { color: #e5484d; }"
        ".archtype-voice-wave { margin-left: 18px; }");
    gtk_style_context_add_provider_for_display(gtk_widget_get_display(GTK_WIDGET(o->win)),
                                               GTK_STYLE_PROVIDER(css),
                                               GTK_STYLE_PROVIDER_PRIORITY_USER);
    g_object_unref(css);

    // 指针穿透：等 realize / map 时 GdkSurface 创建后再设置空输入区域，真正放行鼠标点击
    g_signal_connect(o->win, "realize", G_CALLBACK(apply_click_through), NULL);
    g_signal_connect(o->win, "map", G_CALLBACK(apply_click_through), NULL);

    gtk_widget_set_visible(GTK_WIDGET(o->win), FALSE);
    o->opacity_target = 0;
    o->tick_id = 0;

    g_bus_own_name(G_BUS_TYPE_SESSION, BUS_NAME, G_BUS_NAME_OWNER_FLAGS_NONE,
                   NULL, on_name_acquired, on_name_lost, o, NULL);
}

int main(int argc, char **argv) {
    Overlay o;
    memset(&o, 0, sizeof(o));
    o.opacity = 0;

    GtkApplication *app = gtk_application_new("io.github.gowayhui.ArchType.VoiceOverlayApp",
                                              G_APPLICATION_DEFAULT_FLAGS);
    o.app = app;
    g_signal_connect(app, "activate", G_CALLBACK(activate), &o);
    setvbuf(stdout, NULL, _IONBF, 0);
    setvbuf(stderr, NULL, _IONBF, 0);
    int status = g_application_run(G_APPLICATION(app), argc, argv);
    g_object_unref(app);
    return status;
}
