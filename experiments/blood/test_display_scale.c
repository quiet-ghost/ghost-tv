// Stands in for the X server, so the scale rules run with no display. test_display_scale.py builds
// and runs it; every screen here is made up.
#define _DEFAULT_SOURCE
#define _POSIX_C_SOURCE 200809L

#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static Display *display;
static Window window;
static int32_t demo_scale = 100;

#include "display_scale.h"

#define ROOT 1
#define WINDOW 2
#define RANDR_EVENTS 89

struct fake_screen {
    const char *name;
    int x, y, width, height;
};

static struct fake_screen screens[40];
static int screen_count;
static char resources[64];
static int window_x, window_y, window_width, window_height, window_mapped;
static int randr_minor;
static int selected;
static int screen_reads;
static int configurations;
static int failures;

char *XResourceManagerString(Display *from)
{
    (void)from;
    return resources[0] ? resources : NULL;
}

Window XDefaultRootWindow(Display *from)
{
    (void)from;
    return ROOT;
}

Status XGetWindowAttributes(Display *from, Window of, XWindowAttributes *out)
{
    (void)from;
    (void)of;
    memset(out, 0, sizeof *out);
    out->root = ROOT;
    out->width = window_width;
    out->height = window_height;
    out->map_state = window_mapped ? IsViewable : IsUnmapped;
    return 1;
}

Bool XTranslateCoordinates(Display *from, Window source, Window target, int x, int y, int *out_x,
                           int *out_y, Window *child)
{
    (void)from;
    (void)source;
    (void)target;
    *out_x = window_x + x;
    *out_y = window_y + y;
    *child = None;
    return True;
}

char *XGetAtomName(Display *from, Atom atom)
{
    (void)from;
    return strdup(screens[atom - 100].name);
}

int XFree(void *data)
{
    free(data);
    return 1;
}

Bool XRRQueryExtension(Display *from, int *events, int *errors)
{
    (void)from;
    *events = RANDR_EVENTS;
    *errors = 0;
    return True;
}

Status XRRQueryVersion(Display *from, int *major, int *minor)
{
    (void)from;
    *major = 1;
    *minor = randr_minor;
    return 1;
}

void XRRSelectInput(Display *from, Window of, int mask)
{
    (void)from;
    (void)of;
    selected = mask;
}

XRRMonitorInfo *XRRGetMonitors(Display *from, Window of, Bool active, int *count)
{
    (void)from;
    (void)of;
    (void)active;
    screen_reads++;
    XRRMonitorInfo *found = calloc((size_t)screen_count + 1, sizeof *found);
    if (!found)
        abort();
    for (int i = 0; i < screen_count; i++) {
        found[i].name = (Atom)(100 + i);
        found[i].x = screens[i].x;
        found[i].y = screens[i].y;
        found[i].width = screens[i].width;
        found[i].height = screens[i].height;
    }
    *count = screen_count;
    return found;
}

void XRRFreeMonitors(XRRMonitorInfo *found)
{
    free(found);
}

int XRRUpdateConfiguration(XEvent *event)
{
    (void)event;
    configurations++;
    return 1;
}

static void check(int held, int line)
{
    if (!held) {
        fprintf(stderr, "test_display_scale.c:%d failed\n", line);
        failures++;
    }
}

#define CHECK(condition) check((condition), __LINE__)

static void reset(const char *map)
{
    ui_scale_close();
    unsetenv("GTV_BLOOD_SCALE");
    if (map)
        setenv("GTV_BLOOD_OUTPUTS", map, 1);
    else
        unsetenv("GTV_BLOOD_OUTPUTS");
    memset(screens, 0, sizeof screens);
    screen_count = 0;
    resources[0] = '\0';
    window_x = 100;
    window_y = 100;
    window_width = 800;
    window_height = 600;
    window_mapped = 0;
    randr_minor = 6;
    selected = 0;
    screen_reads = 0;
    configurations = 0;
    demo_scale = 100;
}

static void add(const char *name, int x, int y, int width, int height)
{
    screens[screen_count++] = (struct fake_screen){name, x, y, width, height};
}

static int deliver(int type, Window to)
{
    XEvent event = {0};
    event.type = type;
    if (type == MapNotify)
        event.xmap.window = to;
    else if (type == ConfigureNotify)
        event.xconfigure.window = to;
    return ui_scale_event(&event);
}

static int map_window(void)
{
    window_mapped = 1;
    return deliver(MapNotify, WINDOW);
}

static int move(int x, int y)
{
    window_x = x;
    window_y = y;
    return deliver(ConfigureNotify, WINDOW);
}

#define MIXED "DP-1,-2560,0,2560,1440,100;DP-2,0,0,3840,2160,150"

// The X layout starts at 0,0 while the logical one starts at -2560,0.
static void mixed_screens(const char *first, const char *second)
{
    add(first, 0, 0, 2560, 1440);
    add(second, 2560, 0, 3840, 2160);
}

static void follows_the_window(void)
{
    reset(MIXED);
    mixed_screens("DP-1", "DP-2");
    ui_scale_start();
    CHECK(demo_scale == 100 && selected != 0);
    CHECK(move(3000, 100) == 0 && demo_scale == 100); // not mapped yet
    window_x = 100;
    CHECK(map_window() == 0 && demo_scale == 100);
    CHECK(move(3000, 100) == 1 && demo_scale == 150);
    CHECK(move(3100, 100) == 0);
    CHECK(move(100, 100) == 1 && demo_scale == 100);
    window_width = 6000;
    CHECK(deliver(ConfigureNotify, WINDOW) == 1 && demo_scale == 150);
    CHECK(screen_reads == 1);
}

static void keeps_the_old_screen(void)
{
    reset(MIXED);
    mixed_screens("DP-1", "DP-2");
    ui_scale_start();
    map_window();
    CHECK(move(2160, 100) == 0 && demo_scale == 100); // an exact half on each
    CHECK(move(2161, 100) == 1 && demo_scale == 150);
    CHECK(move(2160, 100) == 0 && demo_scale == 150);
    CHECK(move(2159, 100) == 1 && demo_scale == 100);
    CHECK(move(20000, 20000) == 0 && demo_scale == 100);
    window_x = 3000;
    window_y = 100;
    CHECK(deliver(ConfigureNotify, WINDOW + 1) == 0 && deliver(MapNotify, WINDOW + 1) == 0);
    CHECK(deliver(KeyPress, WINDOW) == 0 && demo_scale == 100);
    window_mapped = 0;
    CHECK(deliver(ConfigureNotify, WINDOW) == 0 && demo_scale == 100);
}

static void matches_renamed_screens(void)
{
    reset(MIXED);
    mixed_screens("XWAYLAND0", "XWAYLAND1");
    ui_scale_start();
    map_window();
    CHECK(move(3000, 100) == 1 && demo_scale == 150);

    // Rotated screens arrive with their sides already swapped.
    reset("DP-1,0,0,1440,2560,125;DP-2,1152,0,2560,1440,100");
    add("XWAYLAND0", 0, 0, 1440, 2560);
    add("XWAYLAND1", 1440, 0, 2560, 1440);
    ui_scale_start();
    CHECK(map_window() == 1 && demo_scale == 125);

    reset("DP-2,0,0,1920,1080,150;DP-1,-1920,0,1920,1080,100");
    add("XWAYLAND0", -1920, 0, 1920, 1080);
    add("XWAYLAND1", 0, 0, 1920, 1080);
    window_x = -1500;
    ui_scale_start();
    CHECK(map_window() == 0 && demo_scale == 100);
    CHECK(move(100, 100) == 1 && demo_scale == 150);

    reset("DP-1,0,0,1920,1080,125;DP-2,0,864,1920,1080,175");
    add("XWAYLAND0", 0, 0, 1920, 1080);
    add("XWAYLAND1", 0, 1080, 1920, 1080);
    ui_scale_start();
    CHECK(map_window() == 1 && demo_scale == 125);
    CHECK(move(100, 1500) == 1 && demo_scale == 175);
}

static void falls_back_when_unsure(void)
{
    // Stacked in one layout and side by side in the other: neither order can be trusted.
    reset("DP-1,0,0,1920,1080,125;DP-2,0,864,1920,1080,175");
    snprintf(resources, sizeof resources, "Xft.dpi: 144\n");
    add("XWAYLAND0", 0, 0, 1920, 1080);
    add("XWAYLAND1", 1920, 0, 1920, 1080);
    ui_scale_start();
    CHECK(map_window() == 0 && demo_scale == 150);

    reset(MIXED);
    snprintf(resources, sizeof resources, "Xft.dpi: 120\n");
    add("DP-1", 0, 0, 2560, 1440);
    add("OTHER", 2560, 0, 1280, 720);
    ui_scale_start();
    CHECK(demo_scale == 125);
    CHECK(map_window() == 1 && demo_scale == 100);
    CHECK(move(2600, 0) == 1 && demo_scale == 125);
}

static void follows_new_layouts(void)
{
    reset(MIXED);
    mixed_screens("DP-1", "DP-2");
    ui_scale_start();
    map_window();
    screens[0] = (struct fake_screen){"DP-2", 0, 0, 3840, 2160};
    screen_count = 1;
    CHECK(deliver(RANDR_EVENTS + RRNotify, ROOT) == 1 && demo_scale == 150);
    CHECK(deliver(RANDR_EVENTS + RRScreenChangeNotify, ROOT) == 0);
    CHECK(screen_reads == 3 && configurations == 2);
    ui_scale_close();
    CHECK(selected == 0 && deliver(RANDR_EVENTS + RRNotify, ROOT) == 0 && screen_reads == 3);
}

static void obeys_the_override(void)
{
    static const struct {
        const char *value;
        int32_t percent;
    } pins[] = {{"100", 100}, {"175", 175}, {"200", 200}, {"201", 100}, {"1.5", 100}, {"", 100}};
    for (size_t i = 0; i < sizeof pins / sizeof *pins; i++) {
        reset(MIXED);
        setenv("GTV_BLOOD_SCALE", pins[i].value, 1);
        snprintf(resources, sizeof resources, "Xft.dpi: 144\n");
        mixed_screens("DP-1", "DP-2");
        ui_scale_start();
        CHECK(demo_scale == pins[i].percent);
        CHECK(map_window() == 0 && move(3000, 100) == 0 && demo_scale == pins[i].percent);
        CHECK(screen_reads == 0 && selected == 0);
    }
}

static void refuses_bad_maps(void)
{
    static const char *const bad[] = {
        "",
        "DP-1",
        "DP-1,0,0,3840,2160,150;",
        ";DP-1,0,0,3840,2160,150",
        "DP-1,0,0,3840,2160",
        "DP-1,0,0,3840,2160,150,1",
        "DP-1,0,0,3840,2160,150 ",
        "DP 1,0,0,3840,2160,150",
        "DP/1,0,0,3840,2160,150",
        ",0,0,3840,2160,150",
        "DP-1,+0,0,3840,2160,150",
        "DP-1,-,0,3840,2160,150",
        "DP-1,1000001,0,3840,2160,150",
        "DP-1,0,-1000001,3840,2160,150",
        "DP-1,0,0,0,2160,150",
        "DP-1,0,0,3840,65536,150",
        "DP-1,0,0,-3840,2160,150",
        "DP-1,0,0,3840,2160,99",
        "DP-1,0,0,3840,2160,201",
        "DP-1,0,0,3840,2160,1.5",
        "DP-1,0,0,3840,2160,999999999999",
        "DP-1,0,0,3840,2160,150;DP-1,0,0,3840,2160,100",
        "DP-1,0,0,3840,2160,150;DP-2",
    };
    struct scale_record records[SCALE_SCREENS];
    for (size_t i = 0; i < sizeof bad / sizeof *bad; i++) {
        if (scale_parse(bad[i], records)) {
            fprintf(stderr, "bad map %zu was accepted\n", i);
            failures++;
        }
    }
    CHECK(scale_parse(NULL, records) == 0);
    CHECK(scale_parse("a.b:c_d-1,-1000000,1000000,1,65535,200", records) == 1);
    CHECK(records[0].x == -1000000 && records[0].y == 1000000 && records[0].height == 65535);

    char many[2048];
    size_t length = 0;
    for (int i = 0; i < SCALE_SCREENS; i++)
        length += (size_t)snprintf(many + length, sizeof many - length, "%sO%d,0,0,1,1,100",
                                   i ? ";" : "", i);
    CHECK(scale_parse(many, records) == SCALE_SCREENS);
    snprintf(many + length, sizeof many - length, ";last,0,0,1,1,100");
    CHECK(scale_parse(many, records) == 0);

    reset("DP-1,0,0,3840,2160,150;");
    snprintf(resources, sizeof resources, "Xft.dpi: 120\n");
    add("DP-1", 0, 0, 3840, 2160);
    ui_scale_start();
    CHECK(demo_scale == 125 && selected == 0 && map_window() == 0 && screen_reads == 0);
}

static void reads_the_display_without_a_map(void)
{
    static const struct {
        const char *resources;
        int32_t percent;
    } cases[] = {{"", 100},
                 {"Xft.dpi: 144\n", 150},
                 {"Xft.dpi: 500\n", 200},
                 {"Xft.dpi: 72\n", 100},
                 {"Xft.dpi: large\n", 100}};
    for (size_t i = 0; i < sizeof cases / sizeof *cases; i++) {
        reset(NULL);
        snprintf(resources, sizeof resources, "%s", cases[i].resources);
        ui_scale_start();
        CHECK(demo_scale == cases[i].percent && map_window() == 0 && screen_reads == 0);
    }
    // Before RandR 1.5 there are no monitors to ask for.
    reset(MIXED);
    randr_minor = 4;
    mixed_screens("DP-1", "DP-2");
    ui_scale_start();
    CHECK(map_window() == 0 && screen_reads == 0 && selected == 0);
}

int main(void)
{
    static int server;
    display = (Display *)&server;
    window = WINDOW;
    follows_the_window();
    keeps_the_old_screen();
    matches_renamed_screens();
    falls_back_when_unsure();
    follows_new_layouts();
    obeys_the_override();
    refuses_bad_maps();
    reads_the_display_without_a_map();
    return failures != 0;
}
