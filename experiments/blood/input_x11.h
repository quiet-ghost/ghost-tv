// The demo's text input: XIM composition, a typed Unicode fallback, the clipboard and the demo's
// key map, all delivered in order as event codes, and the desktop's scale. Included by bridge.c
// only, which owns `display`, `window`, `demo_mode` and `provider_mode`.
#ifndef TV_INPUT_X11_H
#define TV_INPUT_X11_H

#include <X11/Xresource.h>
#include <langinfo.h>
#include <locale.h>
#include <stdlib.h>
#include <wchar.h>

#define PACKETS 16
#define PREEDIT_POINTS (TV_TEXT_CAP / 4)
#define HEX_DIGITS 6
#define PASTE_WAIT_MS 2000
#define CODE_SHORTEST 4
#define CODE_LONGEST 16

struct packet {
    int code;
    size_t length;
    uint8_t text[TV_TEXT_CAP];
};

// Events not yet returned, and the last one returned, whose text tv_input_text reads.
static struct packet packets[PACKETS];
static size_t packet_head;
static size_t packet_count;
static struct packet current;

static int32_t input_mode;
static int32_t demo_scale = 100;
// The newest key or button time, which selection requests have to carry.
static Time input_time;

static XIM xim;
static XIC xic;
// The input method server went away; reopen with the built-in one.
static int xim_lost;
static int resetting;
static XPoint spot;
static uint32_t preedit[PREEDIT_POINTS];
static size_t preedit_length;
// Ctrl+Shift+U entry: "u" followed by the digits.
static char hex[HEX_DIGITS + 2];
static size_t hex_length;

static Atom clipboard;
static Atom utf8_string;
static Atom utf8_mime;
static Atom targets;
static Atom timestamp;
static Atom incr;
static Atom paste_property;
static uint8_t copied[TV_TEXT_CAP];
static size_t copied_length;
static Time copied_time;
// One unmapped window per request, so a late reply cannot be mistaken for a newer one.
static Window paste_window;
static uint64_t paste_deadline;

static int carries_text(int code)
{
    return code == TV_COMMIT || code == TV_PREEDIT || code == TV_PASTED;
}

static int valid_utf8(const uint8_t *text, size_t length)
{
    for (size_t i = 0; i < length;) {
        uint8_t lead = text[i];
        size_t size = lead < 0x80   ? 1
                      : lead < 0xc2 ? 0
                      : lead < 0xe0 ? 2
                      : lead < 0xf0 ? 3
                      : lead < 0xf5 ? 4
                                    : 0;
        if (!lead || !size || size > length - i)
            return 0;
        for (size_t j = 1; j < size; j++) {
            if ((text[i + j] & 0xc0) != 0x80)
                return 0;
        }
        // Overlong forms, surrogates and values past U+10FFFF.
        if ((lead == 0xe0 && text[i + 1] < 0xa0) || (lead == 0xed && text[i + 1] > 0x9f) ||
            (lead == 0xf0 && text[i + 1] < 0x90) || (lead == 0xf4 && text[i + 1] > 0x8f))
            return 0;
        i += size;
    }
    return 1;
}

// Writes at most 4 bytes; returns 0 for a value that is not a character.
static size_t encode_utf8(uint32_t point, uint8_t *out)
{
    if (!point || point > 0x10ffff || (point >= 0xd800 && point <= 0xdfff))
        return 0;
    if (point < 0x80) {
        out[0] = (uint8_t)point;
        return 1;
    }
    size_t size = point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
    for (size_t i = size - 1; i > 0; i--) {
        out[i] = (uint8_t)(0x80 | (point & 0x3f));
        point >>= 6;
    }
    out[0] = (uint8_t)((0xf00 >> size) | point);
    return size;
}

static void push_text(int code, const void *text, size_t length)
{
    if (carries_text(code) && (length > TV_TEXT_CAP || !valid_utf8(text, length))) {
        code = TV_INPUT_ERROR;
        length = 0;
    }
    struct packet *slot_for = NULL;
    // Only the newest preedit matters.
    if (code == TV_PREEDIT && packet_count) {
        struct packet *last = &packets[(packet_head + packet_count - 1) % PACKETS];
        if (last->code == TV_PREEDIT)
            slot_for = last;
    }
    if (!slot_for) {
        if (packet_count == PACKETS)
            return;
        slot_for = &packets[(packet_head + packet_count++) % PACKETS];
    }
    slot_for->code = code;
    slot_for->length = length;
    if (length)
        memcpy(slot_for->text, text, length);
}

static void push_code(int code)
{
    push_text(code, NULL, 0);
}

static int pop_code(void)
{
    if (!packet_count)
        return TV_NONE;
    current = packets[packet_head];
    packet_head = (packet_head + 1) % PACKETS;
    packet_count--;
    return current.code;
}

int32_t tv_input_text(uint8_t *out, size_t capacity)
{
    if (!out || !carries_text(current.code) || current.length > capacity)
        return -1;
    memcpy(out, current.text, current.length);
    if (current.length < capacity)
        out[current.length] = '\0';
    return (int32_t)current.length;
}

static int composing(void)
{
    return hex_length || preedit_length;
}

// Drops any half-typed composition without committing it.
static void compose_reset(void)
{
    hex_length = 0;
    preedit_length = 0;
    if (!xic || !input_mode)
        return;
    resetting = 1;
    char *left = Xutf8ResetIC(xic);
    if (left)
        XFree(left);
    resetting = 0;
}

static void compose_cancel(void)
{
    int shown = composing();
    compose_reset();
    if (shown)
        push_code(TV_COMPOSE_CANCEL);
}

static void publish_preedit(void)
{
    uint8_t text[TV_TEXT_CAP];
    size_t length = 0;
    for (size_t i = 0; i < preedit_length; i++)
        length += encode_utf8(preedit[i], text + length);
    push_text(TV_PREEDIT, text, length);
}

// Xlib types this as returning Bool, but reads it as the longest preedit allowed.
static Bool preedit_start(XIC context, XPointer client, XPointer call)
{
    (void)context;
    (void)client;
    (void)call;
    preedit_length = 0;
    return PREEDIT_POINTS;
}

static void preedit_done(XIM context, XPointer client, XPointer call)
{
    (void)context;
    (void)client;
    (void)call;
    int shown = preedit_length != 0;
    preedit_length = 0;
    if (shown && !resetting && input_mode)
        publish_preedit();
}

// The field always draws its caret at the end of the preedit.
static void preedit_caret(XIM context, XPointer client, XPointer call)
{
    (void)context;
    (void)client;
    (void)call;
}

static void preedit_draw(XIM context, XPointer client, XPointer call)
{
    (void)context;
    (void)client;
    const XIMPreeditDrawCallbackStruct *draw = (const void *)call;
    if (resetting || !input_mode || !draw)
        return;
    const XIMText *text = draw->text;
    // Text without a string only restyles what is already there.
    if (text && !text->string.multi_byte)
        return;

    uint32_t added[PREEDIT_POINTS];
    size_t count = 0;
    if (text) {
        const char *bytes = text->encoding_is_wchar ? NULL : text->string.multi_byte;
        size_t left = bytes ? strlen(bytes) : 0;
        mbstate_t state = {0};
        for (size_t i = 0; i < text->length; i++) {
            wchar_t point;
            if (bytes) {
                // Multibyte preedit is in the locale's encoding, which need not be UTF-8.
                size_t used = mbrtowc(&point, bytes, left, &state);
                if (used == 0 || used > left) {
                    push_code(TV_INPUT_ERROR);
                    return;
                }
                bytes += used;
                left -= used;
            } else {
                point = text->string.wide_char[i];
            }
            if (count == PREEDIT_POINTS) {
                push_code(TV_INPUT_ERROR);
                return;
            }
            added[count++] = (uint32_t)point;
        }
    }

    size_t first = draw->chg_first > 0 ? (size_t)draw->chg_first : 0;
    if (first > preedit_length)
        first = preedit_length;
    size_t removed = draw->chg_length > 0 ? (size_t)draw->chg_length : 0;
    if (removed > preedit_length - first)
        removed = preedit_length - first;
    if (preedit_length - removed + count > PREEDIT_POINTS) {
        push_code(TV_INPUT_ERROR);
        return;
    }
    memmove(preedit + first + count, preedit + first + removed,
            (preedit_length - first - removed) * sizeof *preedit);
    memcpy(preedit + first, added, count * sizeof *preedit);
    preedit_length = preedit_length - removed + count;
    publish_preedit();
}

// The IM and its contexts are already gone here, so they must not be freed.
static void ime_destroyed(XIM method, XPointer client, XPointer call)
{
    (void)method;
    (void)client;
    (void)call;
    int shown = preedit_length != 0;
    xim = NULL;
    xic = NULL;
    preedit_length = 0;
    xim_lost = 1;
    if (shown && input_mode)
        publish_preedit();
}

static void apply_spot(void)
{
    if (!xic)
        return;
    XVaNestedList list = XVaCreateNestedList(0, XNSpotLocation, &spot, NULL);
    if (!list)
        return;
    XSetICValues(xic, XNPreeditAttributes, list, NULL);
    XFree(list);
}

void tv_ime_spot(int32_t x, int32_t y)
{
    short left = (short)(x < 0 ? 0 : x > LARGEST_SIDE ? LARGEST_SIDE : x);
    short top = (short)(y < 0 ? 0 : y > LARGEST_SIDE ? LARGEST_SIDE : y);
    if (!demo_mode || !display || (left == spot.x && top == spot.y))
        return;
    spot.x = left;
    spot.y = top;
    apply_spot();
}

// Preedit callbacks where the input method offers them, else one that draws nothing of ours.
static XIMStyle input_style(void)
{
    static const XIMStyle wanted[] = {
        XIMPreeditCallbacks | XIMStatusNothing,
        XIMPreeditCallbacks | XIMStatusNone,
        XIMPreeditNothing | XIMStatusNothing,
        XIMPreeditNone | XIMStatusNone,
    };
    XIMStyles *styles = NULL;
    XIMStyle chosen = 0;
    if (XGetIMValues(xim, XNQueryInputStyle, &styles, NULL) || !styles)
        return 0;
    for (size_t i = 0; !chosen && i < sizeof wanted / sizeof *wanted; i++) {
        for (unsigned short j = 0; j < styles->count_styles; j++) {
            if (styles->supported_styles[j] == wanted[i])
                chosen = wanted[i];
        }
    }
    XFree(styles);
    return chosen;
}

static void ime_close(void)
{
    if (xic)
        XDestroyIC(xic);
    if (xim)
        XCloseIM(xim);
    xic = NULL;
    xim = NULL;
}

// `modifiers` "" follows XMODIFIERS; "@im=none" is Xlib's own compose handling.
static int ime_try(const char *modifiers, long events)
{
    static XICCallback start = {NULL, preedit_start};
    static XIMCallback done = {NULL, preedit_done};
    static XIMCallback draw = {NULL, preedit_draw};
    static XIMCallback caret = {NULL, preedit_caret};
    static XIMCallback destroyed = {NULL, ime_destroyed};

    if (!XSetLocaleModifiers(modifiers))
        return 0;
    xim = XOpenIM(display, NULL, NULL, NULL);
    if (!xim)
        return 0;
    XSetIMValues(xim, XNDestroyCallback, &destroyed, NULL);
    XIMStyle style = input_style();
    if (style & XIMPreeditCallbacks) {
        XVaNestedList list =
            XVaCreateNestedList(0, XNPreeditStartCallback, &start, XNPreeditDoneCallback, &done,
                                XNPreeditDrawCallback, &draw, XNPreeditCaretCallback, &caret, NULL);
        if (list) {
            xic = XCreateIC(xim, XNInputStyle, style, XNClientWindow, window, XNFocusWindow, window,
                            XNPreeditAttributes, list, NULL);
            XFree(list);
        }
    } else if (style) {
        xic = XCreateIC(xim, XNInputStyle, style, XNClientWindow, window, XNFocusWindow, window,
                        NULL);
    }
    if (!xic) {
        ime_close();
        return 0;
    }
    unsigned long filtered = 0;
    if (!XGetICValues(xic, XNFilterEvents, &filtered, NULL))
        XSelectInput(display, window, events | (long)filtered);
    XUnsetICFocus(xic);
    return 1;
}

static void ime_open(long events)
{
    int lost = xim_lost;
    xim_lost = 0;
    if ((!lost && ime_try("", events)) || ime_try("@im=none", events)) {
        if (input_mode)
            XSetICFocus(xic);
        apply_spot();
        return;
    }
    fprintf(stderr, "blood bridge: no X input method; typing works without compose or IME; "
                    "use a UTF-8 locale, or Ctrl+Shift+U to enter a character by its number\n");
}

// Before XOpenDisplay. Only the character type changes: mpv needs the C numeric locale.
static void input_locale(void)
{
    const char *set = setlocale(LC_CTYPE, "");
    if (!set || !strcmp(nl_langinfo(CODESET), "ANSI_X3.4-1968"))
        setlocale(LC_CTYPE, "C.UTF-8");
}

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

int32_t tv_scale(void)
{
    return demo_scale;
}

int32_t tv_reduced_motion(void)
{
    const char *forced = getenv("GTV_BLOOD_REDUCED_MOTION");
    const char *gtk = getenv("GTK_ENABLE_ANIMATIONS");
    return (forced && !strcmp(forced, "1")) || (gtk && !strcmp(gtk, "0"));
}

static void paste_cancel(void)
{
    if (paste_window) {
        XDestroyWindow(display, paste_window);
        paste_window = None;
        XFlush(display);
    }
}

static void paste_fail(void)
{
    paste_cancel();
    push_code(TV_INPUT_ERROR);
}

static void clipboard_atoms(void)
{
    if (clipboard)
        return;
    clipboard = XInternAtom(display, "CLIPBOARD", False);
    utf8_string = XInternAtom(display, "UTF8_STRING", False);
    utf8_mime = XInternAtom(display, "text/plain;charset=utf-8", False);
    targets = XInternAtom(display, "TARGETS", False);
    timestamp = XInternAtom(display, "TIMESTAMP", False);
    incr = XInternAtom(display, "INCR", False);
    paste_property = XInternAtom(display, "GTV_BLOOD_PASTE", False);
}

// Takes the clipboard as of the last key or button event; `length` fits `copied`.
static int own_clipboard(const uint8_t *text, size_t length)
{
    clipboard_atoms();
    XSetSelectionOwner(display, clipboard, window, input_time);
    if (XGetSelectionOwner(display, clipboard) != window)
        return -1;
    memcpy(copied, text, length);
    copied_length = length;
    copied_time = input_time;
    return 0;
}

int32_t tv_copy(const uint8_t *text, size_t length)
{
    if (!demo_mode || !display || !window || !input_mode || !text || !length ||
        length > TV_TEXT_CAP || !valid_utf8(text, length))
        return -1;
    if (own_clipboard(text, length) < 0) {
        fprintf(stderr, "blood bridge: the clipboard could not be taken; "
                        "it keeps its old contents; copy again\n");
        return -1;
    }
    return 0;
}

// The sign-in dialog has no text field, so its Copy button has its own way in, limited to the
// shape of a device code. Failure is returned for the dialog to show, and never logged.
int32_t tv_copy_code(const uint8_t *text, size_t length)
{
    if (!provider_mode || !demo_mode || !display || !window || input_mode || !text ||
        length < CODE_SHORTEST || length > CODE_LONGEST)
        return -1;
    for (size_t i = 0; i < length; i++) {
        uint8_t at = text[i];
        if (!((at >= 'A' && at <= 'Z') || (at >= '0' && at <= '9') || at == '-'))
            return -1;
    }
    return own_clipboard(text, length);
}

int32_t tv_paste(void)
{
    if (!demo_mode || !display || !window || !input_mode)
        return -1;
    if (paste_window)
        return 0;
    clipboard_atoms();
    paste_window = XCreateWindow(display, DefaultRootWindow(display), 0, 0, 1, 1, 0, 0, InputOnly,
                                 CopyFromParent, 0, NULL);
    XConvertSelection(display, clipboard, utf8_string, paste_property, paste_window, input_time);
    XFlush(display);
    paste_deadline = tv_now_ms() + PASTE_WAIT_MS;
    return 0;
}

static void paste_reply(const XSelectionEvent *event)
{
    if (!paste_window || event->requestor != paste_window || event->selection != clipboard)
        return;
    Atom type = None;
    int format = 0;
    unsigned long count = 0;
    unsigned long left = 0;
    unsigned char *data = NULL;
    // An oversized or incremental reply is refused rather than collected.
    int ok = event->property != None &&
             XGetWindowProperty(display, paste_window, event->property, 0, TV_TEXT_CAP / 4, False,
                                AnyPropertyType, &type, &format, &count, &left, &data) == Success &&
             type != incr && (type == utf8_string || type == utf8_mime) && format == 8 && !left &&
             count && count <= TV_TEXT_CAP && valid_utf8(data, count);
    if (ok) {
        push_text(TV_PASTED, data, count);
        paste_cancel();
    } else {
        paste_fail();
    }
    if (data)
        XFree(data);
}

static XErrorHandler previous_error_handler;

// A requestor may vanish before its reply, which must not end the player.
static int ignore_requestor_error(Display *from, XErrorEvent *error)
{
    if (from != display && previous_error_handler)
        return previous_error_handler(from, error);
    return 0;
}

static void serve_clipboard(const XSelectionRequestEvent *request)
{
    XEvent reply = {0};
    reply.xselection.type = SelectionNotify;
    reply.xselection.requestor = request->requestor;
    reply.xselection.selection = request->selection;
    reply.xselection.target = request->target;
    reply.xselection.time = request->time;
    reply.xselection.property = None;
    // Old clients leave the property unset and expect the target's name.
    Atom property = request->property != None ? request->property : request->target;

    XSync(display, False);
    previous_error_handler = XSetErrorHandler(ignore_requestor_error);
    if (copied_length && request->selection == clipboard) {
        if (request->target == targets) {
            Atom offered[] = {targets, timestamp, utf8_string, utf8_mime};
            XChangeProperty(display, request->requestor, property, XA_ATOM, 32, PropModeReplace,
                            (const unsigned char *)offered, sizeof offered / sizeof *offered);
            reply.xselection.property = property;
        } else if (request->target == timestamp) {
            long since = (long)copied_time;
            XChangeProperty(display, request->requestor, property, XA_INTEGER, 32, PropModeReplace,
                            (const unsigned char *)&since, 1);
            reply.xselection.property = property;
        } else if (request->target == utf8_string || request->target == utf8_mime) {
            XChangeProperty(display, request->requestor, property, request->target, 8,
                            PropModeReplace, copied, (int)copied_length);
            reply.xselection.property = property;
        }
    }
    XSendEvent(display, request->requestor, False, NoEventMask, &reply);
    XSync(display, False);
    XSetErrorHandler(previous_error_handler);
}

static void drop_clipboard(const XSelectionClearEvent *event)
{
    if (event->selection == clipboard) {
        memset(copied, 0, sizeof copied);
        copied_length = 0;
    }
}

void tv_input_mode(int32_t mode)
{
    if (mode < 0 || mode > 3)
        mode = 0;
    if (!demo_mode || !display || mode == input_mode)
        return;
    compose_reset();
    paste_cancel();
    // Text still queued belongs to the field being left.
    size_t kept = 0;
    for (size_t i = 0; i < packet_count; i++) {
        const struct packet *queued = &packets[(packet_head + i) % PACKETS];
        int code = queued->code;
        if (carries_text(code) || code == TV_COPY || code == TV_CUT || code == TV_PASTE ||
            code == TV_INPUT_ERROR || code == TV_COMPOSE_CANCEL)
            continue;
        if (kept != i)
            packets[(packet_head + kept) % PACKETS] = *queued;
        kept++;
    }
    packet_count = kept;
    input_mode = mode;
    if (xic) {
        if (mode)
            XSetICFocus(xic);
        else
            XUnsetICFocus(xic);
    }
}

// Before the window exists again, and before it is destroyed.
static void input_reset(void)
{
    packet_head = 0;
    packet_count = 0;
    current.code = TV_NONE;
    input_mode = 0;
    demo_scale = 100;
    input_time = CurrentTime;
    xim_lost = 0;
    resetting = 0;
    spot.x = 0;
    spot.y = 0;
    preedit_length = 0;
    hex_length = 0;
    clipboard = None;
    memset(copied, 0, sizeof copied);
    copied_length = 0;
    paste_window = None;
}

static void input_close(void)
{
    paste_cancel();
    ime_close();
    input_reset();
}

// Returns nonzero when the input method took the event.
static int input_filtered(XEvent *event)
{
    if (!demo_mode)
        return 0;
    // Outside a text field keys are shortcuts, which no input method may swallow.
    if (!input_mode && (event->type == KeyPress || event->type == KeyRelease))
        return 0;
    return XFilterEvent(event, None);
}

static void input_focus(int focused)
{
    if (!input_mode)
        return;
    if (focused) {
        if (xic)
            XSetICFocus(xic);
        return;
    }
    int shown = composing();
    compose_reset();
    if (shown)
        push_code(TV_COMPOSE_CANCEL);
    if (xic)
        XUnsetICFocus(xic);
}

static void hex_publish(void)
{
    push_text(TV_PREEDIT, hex, hex_length);
}

// Every key belongs to the entry until Return or Escape ends it.
static void hex_key(XKeyEvent *event, int again)
{
    KeySym key = XLookupKeysym(event, 0);
    if (key == XK_BackSpace) {
        hex_length--;
        hex_publish();
        return;
    }
    if (again)
        return;
    if (key == XK_Escape) {
        hex_length = 0;
        hex_publish();
        return;
    }
    if (key == XK_Return || key == XK_KP_Enter) {
        hex[hex_length] = '\0';
        unsigned long point = hex_length > 1 ? strtoul(hex + 1, NULL, 16) : 0;
        uint8_t text[4];
        size_t length = point < 0x20 || (point >= 0x7f && point <= 0x9f) || point > 0x10ffff
                            ? 0
                            : encode_utf8((uint32_t)point, text);
        hex_length = 0;
        hex_publish();
        if (length)
            push_text(TV_COMMIT, text, length);
        else
            push_code(TV_INPUT_ERROR);
        return;
    }
    // The digit may be typed with Ctrl+Shift still held, or need Shift on this layout.
    XKeyEvent plain = *event;
    plain.state &= ~(unsigned)ControlMask;
    char typed[8];
    int length = XLookupString(&plain, typed, sizeof typed, NULL, NULL);
    char digit = 0;
    if (length == 1 && typed[0] && strchr("0123456789abcdefABCDEF", typed[0]))
        digit = typed[0];
    else if (key >= XK_0 && key <= XK_9)
        digit = (char)('0' + (key - XK_0));
    else if (key >= XK_a && key <= XK_f)
        digit = (char)('a' + (key - XK_a));
    if (digit && hex_length <= HEX_DIGITS) {
        hex[hex_length++] = digit;
        hex_publish();
    }
}

// The text of a key press or an input method commit: returns a TV_TEXT code, or queues a commit
// and returns TV_NONE. Sets `typed` when the event produced text at all.
static int key_text(XKeyEvent *event, int *typed)
{
    char text[TV_TEXT_CAP + 1];
    int length = 0;
    *typed = 0;
    if (input_mode && xic) {
        KeySym key;
        Status status = XLookupNone;
        length = Xutf8LookupString(xic, event, text, TV_TEXT_CAP, &key, &status);
        if (status == XBufferOverflow) {
            *typed = 1;
            push_code(TV_INPUT_ERROR);
            return TV_NONE;
        }
        if (status != XLookupChars && status != XLookupBoth)
            length = 0;
    } else {
        KeySym key = NoSymbol;
        length = XLookupString(event, text, 8, &key, NULL);
        if (input_mode) {
            // Without an input method only Latin-1 and direct Unicode keysyms are known.
            uint32_t point = key >= 0xa0 && key <= 0xff               ? (uint32_t)key
                             : key >= 0x01000100 && key <= 0x0110ffff ? (uint32_t)key - 0x01000000
                                                                      : 0;
            if (point)
                length = (int)encode_utf8(point, (uint8_t *)text);
        } else if (length != 1 || (unsigned char)text[0] > '~') {
            length = 0;
        }
    }
    // Control characters are the editing keys, handled by keysym.
    if (length <= 0 ||
        (event->keycode && ((unsigned char)text[0] < ' ' || (unsigned char)text[0] == 0x7f)))
        return TV_NONE;
    *typed = 1;
    // A commit is never a shortcut, even when it is one ASCII character.
    if (event->keycode && length == 1 && (unsigned char)text[0] <= '~' && !preedit_length)
        return TV_TEXT + text[0];
    push_text(TV_COMMIT, text, (size_t)length);
    return TV_NONE;
}

static int control_code(KeySym key, int shift)
{
    switch (key) {
    case XK_k:
        return TV_PALETTE;
    case XK_b:
        return TV_SIDEBAR;
    case XK_p:
        return TV_SETTINGS;
    case XK_a:
        return TV_SELECT_ALL;
    default:
        break;
    }
    if (!input_mode)
        return TV_NONE;
    switch (key) {
    case XK_c:
        return TV_COPY;
    case XK_x:
        return TV_CUT;
    case XK_v:
        return TV_PASTE;
    case XK_Left:
    case XK_KP_Left:
        return shift ? TV_SELECT_WORD_LEFT : TV_WORD_LEFT;
    case XK_Right:
    case XK_KP_Right:
        return shift ? TV_SELECT_WORD_RIGHT : TV_WORD_RIGHT;
    case XK_BackSpace:
        return TV_DELETE_WORD_LEFT;
    case XK_Delete:
    case XK_KP_Delete:
        return TV_DELETE_WORD_RIGHT;
    default:
        return TV_NONE;
    }
}

// The demo has text fields, so printable keys arrive as characters and Blood decides what they do.
static int demo_key_code(XKeyEvent *event, int again)
{
    int typed = 0;
    // An input method commit is a key press without a key.
    if (!event->keycode)
        return input_mode ? key_text(event, &typed) : TV_NONE;
    if (hex_length) {
        hex_key(event, again);
        return TV_NONE;
    }

    KeySym key = XLookupKeysym(event, 0);
    // Shift does not change a shortcut; the text lookup below applies it to characters.
    unsigned modifiers = event->state & (ControlMask | Mod1Mask | Mod4Mask);
    int shift = (event->state & ShiftMask) != 0;
    if (modifiers == ControlMask) {
        if (shift && key == XK_u && input_mode) {
            if (!preedit_length && !again) {
                hex[0] = 'u';
                hex_length = 1;
                hex_publish();
            }
            return TV_NONE;
        }
        return control_code(key, shift);
    }
    if (modifiers == Mod1Mask)
        return key == XK_Left ? TV_PREV : key == XK_Right ? TV_FORWARD : TV_NONE;
    if (modifiers)
        return TV_NONE;
    // An input method that let Escape through still has to drop what it was composing.
    if (key == XK_Escape && preedit_length) {
        compose_reset();
        publish_preedit();
        return TV_NONE;
    }

    // Unlike the keysym above, this applies Shift, Caps Lock, Num Lock and the active layout.
    int code = key_text(event, &typed);
    if (typed)
        return code;

    int selecting = shift && input_mode;
    switch (key) {
    case XK_Left:
    case XK_KP_Left:
        return selecting ? TV_SHIFT_LEFT : TV_LEFT;
    case XK_Right:
    case XK_KP_Right:
        return selecting ? TV_SHIFT_RIGHT : TV_RIGHT;
    case XK_Up:
        return TV_UP;
    case XK_Down:
        return TV_DOWN;
    case XK_Escape:
        return TV_ESCAPE;
    case XK_Return:
    case XK_KP_Enter:
        return TV_ENTER;
    case XK_Tab:
    case XK_ISO_Left_Tab:
        return shift || key == XK_ISO_Left_Tab ? TV_SHIFT_TAB : TV_TAB;
    case XK_Menu:
        return TV_MENU_KEY;
    case XK_F10:
        return shift ? TV_MENU_KEY : TV_NONE;
    case XK_BackSpace:
        return TV_BACK;
    case XK_Delete:
    case XK_KP_Delete:
        return TV_DELETE;
    case XK_Home:
    case XK_KP_Home:
        return selecting ? TV_SHIFT_HOME : TV_HOME;
    case XK_End:
    case XK_KP_End:
        return selecting ? TV_SHIFT_END : TV_END_KEY;
    default:
        return TV_NONE;
    }
}

#endif
