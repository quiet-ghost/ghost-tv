// The demo's UI scale: GTV_BLOOD_SCALE when pinned, else the scale of the screen holding most of
// the window, from GTV_BLOOD_OUTPUTS and RandR, else the display's Xft.dpi. Included by input_x11.h
// only, which owns `demo_scale`; `display` and `window` are bridge.c's.
#ifndef TV_DISPLAY_SCALE_H
#define TV_DISPLAY_SCALE_H

#include <X11/Xresource.h>
#include <X11/extensions/Xrandr.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define SCALE_SCREENS 32
#define SCALE_NAME 64
// The longest record and its separator, for every screen.
#define SCALE_MAP_CAP (SCALE_SCREENS * 98)

// A screen as the compositor reports it: logical origin, physical size.
struct scale_record {
    char name[SCALE_NAME];
    int32_t x, y, width, height, percent;
};

// A screen as the X server lays it out, in root window pixels, which need not follow the logical
// layout. A zero percent means no record could be told to be this screen.
struct scale_screen {
    Atom id;
    char name[SCALE_NAME];
    int32_t x, y, width, height, percent;
};

static struct scale_record scale_map[SCALE_SCREENS];
static size_t scale_records;
static struct scale_screen scale_screens[SCALE_SCREENS];
static size_t scale_screen_count;
// The screen last chosen, which keeps the window on an exact tie.
static Atom scale_chosen;
static int32_t scale_fallback = 100;
// RandR's first event number, or -1 while the scale does not follow the window.
static int scale_events = -1;

// The display's Xft.dpi as a percentage of 96, held to 100..200; 100 where none is set.
static int32_t scale_from_resources(void)
{
    const char *resources = XResourceManagerString(display);
    if (!resources)
        return 100;
    XrmInitialize();
    XrmDatabase database = XrmGetStringDatabase(resources);
    if (!database)
        return 100;
    double dpi = 96;
    char *type = NULL;
    XrmValue value = {0};
    if (XrmGetResource(database, "Xft.dpi", "Xft.Dpi", &type, &value) && value.addr) {
        char *end = NULL;
        double set = strtod(value.addr, &end);
        // A value that is not a number fails the comparison too.
        if (end != value.addr && !*end && set > 96)
            dpi = set < 192 ? set : 192;
    }
    XrmDestroyDatabase(database);
    return (int32_t)(dpi * 100 / 96 + 0.5);
}

// GTV_BLOOD_SCALE, when set, overrides the display, so a run can pin its geometry.
static int32_t scale_from_desktop(void)
{
    const char *value = getenv("GTV_BLOOD_SCALE");
    if (!value)
        return scale_from_resources();
    if (strlen(value) != 3 || strspn(value, "0123456789") != 3)
        return 100;
    long percent = strtol(value, NULL, 10);
    return percent >= 100 && percent <= 200 ? (int32_t)percent : 100;
}

// A decimal within low..high at `*at`, which is moved past it.
static int scale_number(const char **at, int32_t low, int32_t high, int32_t *out)
{
    const char *next = *at;
    int negative = low < 0 && *next == '-';
    next += negative;
    int32_t value = 0;
    int digits = 0;
    for (; digits < 8 && *next >= '0' && *next <= '9'; next++, digits++)
        value = value * 10 + (*next - '0');
    if (negative)
        value = -value;
    if (!digits || value < low || value > high)
        return 0;
    *at = next;
    *out = value;
    return 1;
}

// Reads "name,x,y,width,height,percent" records joined by ';'. Returns how many, or 0 if any part
// is wrong, since half a map would mis-scale some screens. The text is never printed.
static size_t scale_parse(const char *text, struct scale_record *records)
{
    static const char name_bytes[] =
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-";
    static const int32_t low[] = {-1000000, -1000000, 1, 1, 100};
    static const int32_t high[] = {1000000, 1000000, 65535, 65535, 200};
    if (!text || strnlen(text, SCALE_MAP_CAP + 1) > SCALE_MAP_CAP)
        return 0;
    for (size_t count = 0; count < SCALE_SCREENS;) {
        struct scale_record *record = &records[count];
        size_t length = strspn(text, name_bytes);
        if (!length || length >= SCALE_NAME || text[length] != ',')
            return 0;
        memcpy(record->name, text, length);
        record->name[length] = '\0';
        for (size_t i = 0; i < count; i++) {
            if (!strcmp(records[i].name, record->name))
                return 0;
        }
        text += length;
        int32_t *fields[] = {&record->x, &record->y, &record->width, &record->height,
                             &record->percent};
        for (size_t i = 0; i < sizeof fields / sizeof *fields; i++) {
            if (*text++ != ',' || !scale_number(&text, low[i], high[i], fields[i]))
                return 0;
        }
        count++;
        if (!*text)
            return count;
        if (*text++ != ';')
            return 0;
    }
    return 0;
}

static int scale_distinct(const int32_t *values, size_t count)
{
    for (size_t i = 0; i < count; i++) {
        for (size_t j = i + 1; j < count; j++) {
            if (values[i] == values[j])
                return 0;
        }
    }
    return 1;
}

static size_t scale_rank(const int32_t *values, size_t count, int32_t value)
{
    size_t rank = 0;
    for (size_t i = 0; i < count; i++)
        rank += values[i] < value;
    return rank;
}

// By connector name. An X server may rename outputs, so the rest go by size, and screens of one
// size but different scales by their order along an axis on which both layouts keep them apart.
static void scale_match(void)
{
    int named[SCALE_SCREENS] = {0};
    int taken[SCALE_SCREENS] = {0};
    for (size_t i = 0; i < scale_screen_count; i++) {
        scale_screens[i].percent = 0;
        for (size_t j = 0; j < scale_records; j++) {
            if (!taken[j] && !strcmp(scale_screens[i].name, scale_map[j].name)) {
                scale_screens[i].percent = scale_map[j].percent;
                named[i] = taken[j] = 1;
                break;
            }
        }
    }
    for (size_t i = 0; i < scale_screen_count; i++) {
        struct scale_screen *screen = &scale_screens[i];
        if (named[i])
            continue;
        // Index 0 is x and 1 is y, for the unnamed screens and records of this size.
        int32_t seen[2][SCALE_SCREENS];
        int32_t told[2][SCALE_SCREENS];
        int32_t percent[SCALE_SCREENS];
        size_t peers = 0;
        size_t candidates = 0;
        int agreed = 1;
        for (size_t j = 0; j < scale_screen_count; j++) {
            const struct scale_screen *peer = &scale_screens[j];
            if (!named[j] && peer->width == screen->width && peer->height == screen->height) {
                seen[0][peers] = peer->x;
                seen[1][peers++] = peer->y;
            }
        }
        for (size_t j = 0; j < scale_records; j++) {
            const struct scale_record *record = &scale_map[j];
            if (!taken[j] && record->width == screen->width && record->height == screen->height) {
                told[0][candidates] = record->x;
                told[1][candidates] = record->y;
                percent[candidates] = record->percent;
                agreed = agreed && record->percent == percent[0];
                candidates++;
            }
        }
        if (candidates && agreed && peers <= candidates) {
            screen->percent = percent[0];
            continue;
        }
        if (peers != candidates)
            continue;
        for (int axis = 0; !screen->percent && axis < 2; axis++) {
            if (!scale_distinct(seen[axis], peers) || !scale_distinct(told[axis], peers))
                continue;
            size_t rank = scale_rank(seen[axis], peers, axis ? screen->y : screen->x);
            for (size_t j = 0; j < candidates; j++) {
                if (scale_rank(told[axis], candidates, told[axis][j]) == rank)
                    screen->percent = percent[j];
            }
        }
    }
}

// Costs round trips, so only at start and when RandR reports a change.
static void scale_read_screens(void)
{
    scale_screen_count = 0;
    int count = 0;
    XRRMonitorInfo *found = XRRGetMonitors(display, XDefaultRootWindow(display), True, &count);
    if (!found)
        return;
    for (int i = 0; i < count && scale_screen_count < SCALE_SCREENS; i++) {
        struct scale_screen *screen = &scale_screens[scale_screen_count++];
        *screen = (struct scale_screen){.id = found[i].name,
                                        .x = found[i].x,
                                        .y = found[i].y,
                                        .width = found[i].width,
                                        .height = found[i].height};
        char *name = XGetAtomName(display, found[i].name);
        if (name) {
            size_t length = strnlen(name, SCALE_NAME);
            if (length < SCALE_NAME)
                memcpy(screen->name, name, length);
            XFree(name);
        }
    }
    XRRFreeMonitors(found);
    scale_match();
}

static int64_t scale_overlap(int64_t start, int64_t length, int64_t other, int64_t other_length)
{
    int64_t low = start > other ? start : other;
    int64_t high = start + length < other + other_length ? start + length : other + other_length;
    return high > low ? high - low : 0;
}

// Takes the scale of the screen holding most of the window. A hidden or off-screen window keeps the
// scale it had. Returns 1 if `demo_scale` changed.
static int scale_place(void)
{
    XWindowAttributes shape;
    int x = 0;
    int y = 0;
    Window child = None;
    if (!window || !XGetWindowAttributes(display, window, &shape) ||
        shape.map_state != IsViewable ||
        !XTranslateCoordinates(display, window, shape.root, 0, 0, &x, &y, &child))
        return 0;
    const struct scale_screen *chosen = NULL;
    int64_t most = 0;
    for (size_t i = 0; i < scale_screen_count; i++) {
        const struct scale_screen *screen = &scale_screens[i];
        int64_t area = scale_overlap(x, shape.width, screen->x, screen->width) *
                       scale_overlap(y, shape.height, screen->y, screen->height);
        if (area > most || (area && area == most && screen->id == scale_chosen)) {
            chosen = screen;
            most = area;
        }
    }
    if (!chosen)
        return 0;
    scale_chosen = chosen->id;
    int32_t percent = chosen->percent ? chosen->percent : scale_fallback;
    if (percent == demo_scale)
        return 0;
    demo_scale = percent;
    return 1;
}

// While the display is still open. Safe to repeat.
static void ui_scale_close(void)
{
    if (scale_events >= 0 && display)
        XRRSelectInput(display, XDefaultRootWindow(display), 0);
    scale_events = -1;
    scale_records = 0;
    scale_screen_count = 0;
    scale_chosen = None;
    scale_fallback = 100;
}

// Once the window exists and before it is mapped: sets `demo_scale`, and watches the screens when
// the launcher described them.
static void ui_scale_start(void)
{
    ui_scale_close();
    demo_scale = scale_from_desktop();
    if (getenv("GTV_BLOOD_SCALE"))
        return;
    scale_fallback = demo_scale;
    scale_records = scale_parse(getenv("GTV_BLOOD_OUTPUTS"), scale_map);
    int events = 0;
    int errors = 0;
    int major = 0;
    int minor = 0;
    // Monitors arrived in RandR 1.5.
    if (!scale_records || !XRRQueryExtension(display, &events, &errors) ||
        !XRRQueryVersion(display, &major, &minor) || major < 1 || (major == 1 && minor < 5))
        return;
    XRRSelectInput(display, XDefaultRootWindow(display),
                   RRScreenChangeNotifyMask | RRCrtcChangeNotifyMask | RROutputChangeNotifyMask);
    scale_events = events;
    scale_read_screens();
}

// For the window's MapNotify and ConfigureNotify, a move alone included, and for events the bridge
// does not know, among them RandR's. Returns 1 only when `demo_scale` changed.
static int ui_scale_event(const XEvent *event)
{
    if (scale_events < 0)
        return 0;
    if (event->type == scale_events + RRScreenChangeNotify ||
        event->type == scale_events + RRNotify) {
        XEvent seen = *event;
        XRRUpdateConfiguration(&seen);
        scale_read_screens();
    } else if (!(event->type == MapNotify && event->xmap.window == window) &&
               !(event->type == ConfigureNotify && event->xconfigure.window == window)) {
        return 0;
    }
    return scale_place();
}

#endif
