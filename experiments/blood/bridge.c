// Socket checks and descriptor passing are outside plain POSIX.
#define _DEFAULT_SOURCE
#define _POSIX_C_SOURCE 200809L

#include "player_host.h"

#include <errno.h>
#include <poll.h>
#include <stdio.h>
#include <string.h>
#include <sys/eventfd.h>
#include <time.h>
#include <unistd.h>

#include <X11/XKBlib.h>
#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/keysym.h>

// One player per process, driven from the main thread only.
static Display *display;
static Window window;
static Atom wm_protocols;
static Atom wm_delete;
static Atom net_wm_state;
static Atom net_wm_state_fullscreen;
static int wake_fd = -1;

// The demo draws its own shell around the video: `frame` holds the mini player's header and
// `slot`, which mpv fills. Neither selects input, so their input events reach `window`
// in its coordinates.
static int32_t demo_mode;
static Window frame;
static Window slot;
// The demo's menus and palette: a sibling above the frame that exists only while one is open.
static Window popup;
static int frame_mapped;
static int32_t frame_x;
static int32_t frame_y;
// Where the popup was asked to be, before the offset that animates it.
static int32_t popup_x;
static int32_t popup_y;
static int32_t popup_dy;
static int32_t popup_width;
static int32_t popup_height;
// While an exit animation holds the popup, a request to close it waits.
static int popup_held;
static int popup_closing;
static int32_t video_width;
static int32_t video_height;
static int32_t video_top;
static int button_down;

// Last known pointer and window state, so reading it never costs an X round trip.
static int32_t pointer_x;
static int32_t pointer_y;
static int32_t window_width;
static int32_t window_height;
static int32_t window_fullscreen;
// Toggle keys already down, by keycode.
static uint8_t held_keys[256];

// Rosé Pine base.
#define DEMO_BASE 0x191724

// The canvas needs to know about provider mode.
#include "provider_io.h"

#include "canvas_x11.h"
#include "input_x11.h"

static void popup_reset(void)
{
    popup = 0;
    popup_x = 0;
    popup_y = 0;
    popup_dy = 0;
    popup_width = 0;
    popup_height = 0;
    popup_held = 0;
    popup_closing = 0;
}

#define WINDOW_EVENTS                                                                              \
    (KeyPressMask | KeyReleaseMask | FocusChangeMask | PointerMotionMask | ButtonPressMask |       \
     ButtonReleaseMask | LeaveWindowMask | StructureNotifyMask | PropertyChangeMask)
// The demo also repaints damage from its cache.
#define DEMO_EVENTS (WINDOW_EVENTS | ExposureMask)

// Runs on mpv's threads, where calling back into mpv is not allowed.
static void wake(void *unused)
{
    (void)unused;
    uint64_t one = 1;
    // EAGAIN only means a wakeup is already pending.
    ssize_t written = write(wake_fd, &one, sizeof one);
    (void)written;
}

uint64_t tv_now_ms(void)
{
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (uint64_t)now.tv_sec * 1000 + (uint64_t)now.tv_nsec / 1000000;
}

void tv_close(void)
{
    // mpv draws into a child of our window, so it has to go first.
    tv_mpv_close();
    // Hanging up is what tells the helper to stop its jobs.
    provider_close();
    if (wake_fd >= 0) {
        close(wake_fd);
        wake_fd = -1;
    }
    if (display) {
        if (demo_mode) {
            tv_access_close();
            ui_scale_close();
        }
        input_close();
        canvas_close();
        // Destroying the window takes the demo's children with it.
        if (window)
            XDestroyWindow(display, window);
        XCloseDisplay(display);
        display = NULL;
        window = 0;
    }
    frame = 0;
    slot = 0;
    popup_reset();
    frame_mapped = 0;
    demo_mode = 0;
}

static void name_window(void)
{
    static char title[] = "ghost-tv Blood player";
    static char app[] = "ghost-tv-blood";

    XClassHint class_hint = {.res_name = app, .res_class = app};
    // Without the input hint a window manager may never give us the keyboard.
    XWMHints wm_hints = {.flags = InputHint, .input = True};
    // This also sets WM_CLIENT_MACHINE, which gives _NET_WM_PID its meaning.
    XSetWMProperties(display, window, NULL, NULL, NULL, 0, NULL, &wm_hints, &class_hint);
    XStoreName(display, window, title);
    XChangeProperty(display, window, XInternAtom(display, "_NET_WM_NAME", False),
                    XInternAtom(display, "UTF8_STRING", False), 8, PropModeReplace,
                    (const unsigned char *)title, (int)strlen(title));

    long pid = (long)getpid();
    XChangeProperty(display, window, XInternAtom(display, "_NET_WM_PID", False), XA_CARDINAL, 32,
                    PropModeReplace, (const unsigned char *)&pid, 1);

    wm_protocols = XInternAtom(display, "WM_PROTOCOLS", False);
    wm_delete = XInternAtom(display, "WM_DELETE_WINDOW", False);
    XSetWMProtocols(display, window, &wm_delete, 1);

    net_wm_state = XInternAtom(display, "_NET_WM_STATE", False);
    net_wm_state_fullscreen = XInternAtom(display, "_NET_WM_STATE_FULLSCREEN", False);
}

static void create_video_slot(unsigned long black)
{
    // Any starting size will do; tv_place sets the real one before the frame is shown.
    frame = XCreateSimpleWindow(display, window, 0, 0, 640, 360, 0, black, black);
    slot = XCreateSimpleWindow(display, frame, 0, 0, 640, 360, 0, black, black);
    XSelectInput(display, frame, ExposureMask);
    keep_drawn(frame);
    XMapWindow(display, slot);
}

int32_t tv_open(int32_t demo)
{
    if (display) {
        fprintf(stderr, "blood bridge: player is already open; close it before opening again\n");
        return -1;
    }

    input_reset();
    if (demo != 0)
        input_locale();
    // mpv talks to X from its own threads.
    if (!XInitThreads()) {
        fprintf(stderr, "blood bridge: Xlib thread setup failed; check the libX11 installation\n");
        return -1;
    }
    display = XOpenDisplay(NULL);
    if (!display) {
        fprintf(stderr, "blood bridge: cannot open the X display; "
                        "run under X11 or Xwayland with DISPLAY set\n");
        return -1;
    }

    pointer_x = -1;
    pointer_y = -1;
    window_width = 1280;
    window_height = 720;
    window_fullscreen = 0;
    memset(held_keys, 0, sizeof held_keys);
    demo_mode = demo != 0;
    video_width = 0;
    video_height = 0;
    video_top = 0;
    button_down = 0;
    popup_reset();

    int screen = DefaultScreen(display);
    unsigned long black = BlackPixel(display, screen);
    window = XCreateSimpleWindow(display, RootWindow(display, screen), 0, 0,
                                 (unsigned)window_width, (unsigned)window_height, 0, black,
                                 demo_mode ? DEMO_BASE : black);
    // Keys and pointer events reach this window because mpv's child does not select them.
    XSelectInput(display, window, demo_mode ? DEMO_EVENTS : WINDOW_EVENTS);
    // Otherwise a held key arrives as release and press pairs, indistinguishable from tapping.
    Bool detectable = False;
    XkbSetDetectableAutoRepeat(display, True, &detectable);
    if (!detectable)
        fprintf(stderr, "blood bridge: the X server cannot report held keys; "
                        "holding a toggle key will repeat it\n");
    name_window();
    if (demo_mode) {
        keep_drawn(window);
        create_video_slot(black);
        ime_open(DEMO_EVENTS);
        // Needs the window, and has to be settled before the first layout.
        ui_scale_start();
    }
    // mpv uses a separate connection, so the window must already exist server-side.
    XSync(display, False);
    if (demo_mode)
        tv_access_open();

    wake_fd = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
    if (wake_fd < 0) {
        fprintf(stderr, "blood bridge: eventfd failed: %s; check the open file limit\n",
                strerror(errno));
        tv_close();
        return -1;
    }

    if (tv_mpv_open((int64_t)(demo_mode ? slot : window), wake) < 0) {
        tv_close();
        return -1;
    }
    return 0;
}

void tv_show_window(void)
{
    XMapWindow(display, window);
    XSync(display, False);
}

// Direct playback's keys; the demo has its own map.
static int key_code(XKeyEvent *event)
{
    switch (XLookupKeysym(event, 0)) {
    case XK_space:
    case XK_k:
        return TV_SPACE;
    case XK_Left:
        return TV_LEFT;
    case XK_Right:
        return TV_RIGHT;
    case XK_q:
        return TV_CLOSE;
    case XK_Escape:
        return TV_ESCAPE;
    case XK_f:
        return TV_FULLSCREEN;
    case XK_m:
        return TV_MUTE;
    case XK_Up:
        return TV_UP;
    case XK_Down:
        return TV_DOWN;
    default:
        return TV_NONE;
    }
}

// Seeking, volume and editing repeat while a key is held. Characters do too, except the ones that
// toggle playback or open a panel outside a text field.
static int repeats(int code)
{
    // A held provider shortcut must not repeat requests.
    if (provider_mode && !input_mode && code > TV_TEXT && strchr("rRaA", code - TV_TEXT))
        return 0;
    // Theater is a toggle, while a text field still repeats the letter.
    if (!input_mode && code > TV_TEXT && strchr("tT", code - TV_TEXT))
        return 0;
    if (code > TV_TEXT)
        return !strchr(" qQkKiImMfFN/+=", code - TV_TEXT);
    return code == TV_LEFT || code == TV_RIGHT || code == TV_UP || code == TV_DOWN ||
           code == TV_BACK || code == TV_DELETE ||
           (code >= TV_SHIFT_LEFT && code <= TV_DELETE_WORD_RIGHT);
}

static int key_press(XKeyEvent *event)
{
    int again = 0;
    // Input method commits have no key to hold.
    if (event->keycode) {
        uint8_t *held = &held_keys[event->keycode & 0xff];
        again = *held;
        *held = 1;
    }
    int code = demo_mode ? demo_key_code(event, again) : key_code(event);
    return again && !repeats(code) ? TV_NONE : code;
}

static void move_pointer(int x, int y)
{
    pointer_x = x;
    pointer_y = y;
}

// The release will not arrive, so a demo drag has to end here.
static int lose_button(void)
{
    if (!demo_mode || !button_down)
        return TV_NONE;
    button_down = 0;
    return TV_CANCEL;
}

// Skips to the newest of a run of like events; stopping at any other type keeps releases in order.
// Damage is repaired on the way, so that it cannot split a run.
static void latest(XEvent *event)
{
    while (XEventsQueued(display, QueuedAfterReading) > 0) {
        XEvent next;
        XPeekEvent(display, &next);
        if (next.type == Expose) {
            XNextEvent(display, &next);
            canvas_expose(&next.xexpose);
            continue;
        }
        if (next.type != event->type || next.xany.window != event->xany.window)
            return;
        XNextEvent(display, event);
    }
}

static int resize_code(const XConfigureEvent *event)
{
    if (event->window != window ||
        (event->width == window_width && event->height == window_height))
        return TV_NONE;
    window_width = event->width;
    window_height = event->height;
    return TV_RESIZE;
}

// The window manager owns this property, so it reports what happened rather than what we asked.
static int fullscreen_code(void)
{
    Atom type = None;
    int format = 0;
    unsigned long count = 0;
    unsigned long left = 0;
    unsigned char *data = NULL;
    int32_t active = 0;
    if (XGetWindowProperty(display, window, net_wm_state, 0, 64, False, XA_ATOM, &type, &format,
                           &count, &left, &data) == Success &&
        type == XA_ATOM && format == 32) {
        const Atom *states = (const Atom *)data;
        for (unsigned long i = 0; i < count; i++) {
            if (states[i] == net_wm_state_fullscreen)
                active = 1;
        }
    }
    if (data)
        XFree(data);
    if (active == window_fullscreen)
        return TV_NONE;
    window_fullscreen = active;
    return TV_RESIZE;
}

// One X event can yield several codes, so they all go through the queue in order.
static int next_x_event(void)
{
    // The server that was composing has gone. Reopening reads events, so it comes first.
    if (xim_lost && window)
        ime_open(DEMO_EVENTS);
    // XPending also flushes and reads the socket, so nothing is left queued before poll.
    while (!packet_count && XPending(display)) {
        XEvent event;
        XNextEvent(display, &event);
        int code = TV_NONE;
        // An input method may keep a release, which must not leave its key looking held.
        if (event.type == KeyRelease)
            held_keys[event.xkey.keycode & 0xff] = 0;
        // Input method callbacks may have queued something while taking the event.
        if (input_filtered(&event))
            continue;
        switch (event.type) {
        case KeyPress:
            input_time = event.xkey.time;
            code = key_press(&event.xkey);
            break;
        case FocusIn:
            input_focus(1);
            break;
        case FocusOut:
            // The release may go to another window.
            memset(held_keys, 0, sizeof held_keys);
            // A keyboard grab, such as a window manager shortcut, leaves the pointer alone.
            if (event.xfocus.mode != NotifyGrab && event.xfocus.mode != NotifyUngrab &&
                event.xfocus.detail != NotifyInferior && event.xfocus.detail != NotifyPointer) {
                input_focus(0);
                code = lose_button();
            }
            break;
        case MotionNotify:
            latest(&event);
            move_pointer(event.xmotion.x, event.xmotion.y);
            code = TV_MOTION;
            if (!(event.xmotion.state & Button1Mask) && lose_button() != TV_NONE)
                code = TV_CANCEL;
            break;
        case ButtonPress:
        case ButtonRelease:
            input_time = event.xbutton.time;
            // A click moves the caret, so whatever was being composed ends first.
            if (event.type == ButtonPress &&
                (event.xbutton.button == Button1 || event.xbutton.button == Button3))
                compose_cancel();
            // The press starts an implicit grab, so a drag keeps reporting outside the window.
            if (event.xbutton.button == Button1) {
                move_pointer(event.xbutton.x, event.xbutton.y);
                button_down = event.type == ButtonPress;
                code = button_down ? TV_PRESS : TV_RELEASE;
                if (button_down && input_mode && (event.xbutton.state & ShiftMask))
                    code = TV_SHIFT_PRESS;
            } else if (demo_mode && event.type == ButtonPress && event.xbutton.button == Button3) {
                move_pointer(event.xbutton.x, event.xbutton.y);
                code = TV_CONTEXT;
            } else if (demo_mode && event.type == ButtonPress &&
                       (event.xbutton.button == Button4 || event.xbutton.button == Button5)) {
                move_pointer(event.xbutton.x, event.xbutton.y);
                code = event.xbutton.button == Button4 ? TV_WHEEL_UP : TV_WHEEL_DOWN;
            }
            break;
        case LeaveNotify:
            // Crossing into mpv's child is still inside the player.
            if (event.xcrossing.mode == NotifyNormal && event.xcrossing.detail != NotifyInferior) {
                move_pointer(event.xcrossing.x, event.xcrossing.y);
                code = TV_LEAVE;
            } else if (event.xcrossing.mode == NotifyGrab &&
                       event.xcrossing.detail != NotifyInferior) {
                // Someone else took the pointer.
                code = lose_button();
            }
            break;
        case UnmapNotify:
            if (event.xunmap.window == window)
                code = lose_button();
            break;
        case Expose:
            canvas_expose(&event.xexpose);
            break;
        case MapNotify:
            if (demo_mode && ui_scale_event(&event))
                code = TV_RESIZE;
            break;
        case ConfigureNotify:
            latest(&event);
            code = resize_code(&event.xconfigure);
            // Asked even at the same size: a move to another monitor changes only the scale.
            if (demo_mode && ui_scale_event(&event))
                code = TV_RESIZE;
            break;
        case PropertyNotify:
            if (event.xproperty.window == window && event.xproperty.atom == net_wm_state)
                code = fullscreen_code();
            break;
        case SelectionRequest:
            serve_clipboard(&event.xselectionrequest);
            break;
        case SelectionClear:
            drop_clipboard(&event.xselectionclear);
            break;
        case SelectionNotify:
            paste_reply(&event.xselection);
            break;
        case MappingNotify:
            XRefreshKeyboardMapping(&event.xmapping);
            break;
        case ClientMessage:
            if (event.xclient.message_type == wm_protocols && event.xclient.format == 32 &&
                (Atom)event.xclient.data.l[0] == wm_delete)
                code = TV_CLOSE;
            break;
        case DestroyNotify:
            if (event.xdestroywindow.window == window) {
                window = 0;
                frame = 0;
                slot = 0;
                popup_reset();
                code = TV_CLOSE;
            }
            break;
        default:
            // Monitor layout changes arrive as extension events.
            if (demo_mode && event.type >= LASTEvent && ui_scale_event(&event))
                code = TV_RESIZE;
            break;
        }
        if (code != TV_NONE)
            push_code(code);
    }
    return pop_code();
}

int32_t tv_x(void)
{
    return pointer_x;
}

int32_t tv_y(void)
{
    return pointer_y;
}

int32_t tv_width(void)
{
    return window_width;
}

int32_t tv_height(void)
{
    return window_height;
}

int32_t tv_is_fullscreen(void)
{
    return window_fullscreen;
}

int32_t tv_fullscreen(int32_t active)
{
    if (!display || !window) {
        fprintf(stderr, "blood bridge: cannot change fullscreen without an open window\n");
        return -1;
    }
    XEvent event = {0};
    event.xclient.type = ClientMessage;
    event.xclient.window = window;
    event.xclient.message_type = net_wm_state;
    event.xclient.format = 32;
    event.xclient.data.l[0] = active ? 1 : 0; // add or remove
    event.xclient.data.l[1] = (long)net_wm_state_fullscreen;
    event.xclient.data.l[3] = 1; // sent by a normal application
    if (!XSendEvent(display, DefaultRootWindow(display), False,
                    SubstructureRedirectMask | SubstructureNotifyMask, &event)) {
        fprintf(stderr, "blood bridge: fullscreen request failed; "
                        "use the window manager's fullscreen key\n");
        return -1;
    }
    XFlush(display);
    return 0;
}

int32_t tv_place(int32_t x, int32_t y, int32_t w, int32_t h, int32_t header)
{
    if (!display || !frame) {
        fprintf(stderr, "blood bridge: cannot place the video; nothing moved; "
                        "open the player with --demo first\n");
        return -1;
    }
    if (w == 0 && h == 0) {
        if (frame_mapped) {
            XUnmapWindow(display, frame);
            frame_mapped = 0;
            repair(frame_x, frame_y, video_width, video_height + video_top);
            XFlush(display);
        }
        return 0;
    }
    if (w <= 0 || h <= 0 || header < 0 || w > LARGEST_SIDE || h > LARGEST_SIDE ||
        header > LARGEST_SIDE - h) {
        fprintf(stderr,
                "blood bridge: cannot place a %dx%d video under a %d px header; "
                "the video stays where it was; pass a positive size, or 0x0 to hide it\n",
                (int)w, (int)h, (int)header);
        return -1;
    }
    int32_t was_width = video_width;
    int32_t was_height = video_height + video_top;
    // A drag only moves the frame, which leaves mpv's window and its size untouched.
    if (w != video_width || h != video_height || header != video_top) {
        XMoveResizeWindow(display, frame, x, y, (unsigned)w, (unsigned)(h + header));
        XMoveResizeWindow(display, slot, 0, header, (unsigned)w, (unsigned)h);
        video_width = w;
        video_height = h;
        video_top = header;
    } else {
        XMoveWindow(display, frame, x, y);
    }
    if (!frame_mapped) {
        XMapRaised(display, frame);
        frame_mapped = 1;
        // Raising the video must not cover an open popup.
        if (popup) {
            XRaiseWindow(display, popup);
            present_all(POPUP_LAYER);
        }
        present_all(1);
    } else {
        repair(frame_x, frame_y, was_width, was_height);
    }
    frame_x = x;
    frame_y = y;
    XFlush(display);
    return 0;
}

static void destroy_popup(void)
{
    if (popup) {
        XDestroyWindow(display, popup);
        popup = 0;
        repair(popup_x, popup_y + popup_dy, popup_width, popup_height);
        XFlush(display);
    }
    popup_closing = 0;
}

void tv_fx(int32_t dy, int32_t shade, int32_t hold)
{
    if (!demo_mode || !display || !window)
        return;
    dy = dy < -LARGEST_SIDE ? -LARGEST_SIDE : dy > LARGEST_SIDE ? LARGEST_SIDE : dy;
    popup_held = hold != 0;
    // popup_dy still says where the window is until it has been moved or repaired.
    if (popup_closing && !popup_held) {
        destroy_popup();
    } else if (popup && dy != popup_dy) {
        XMoveWindow(display, popup, popup_x, popup_y + dy);
        repair(popup_x, popup_y + popup_dy, popup_width, popup_height);
        // Part of it may just have come in from past the window's edge.
        present_all(POPUP_LAYER);
    }
    popup_dy = dy;
    set_root_shade(shade);
    XFlush(display);
}

int32_t tv_popup(int32_t x, int32_t y, int32_t w, int32_t h)
{
    if (!demo_mode || !display || !window) {
        fprintf(stderr, "blood bridge: cannot show a popup; nothing changed; "
                        "open the player with --demo first\n");
        return -1;
    }
    if (w == 0 && h == 0) {
        if (popup && popup_held)
            popup_closing = 1;
        else
            destroy_popup();
        return 0;
    }
    if (w <= 0 || h <= 0 || w > LARGEST_SIDE || h > LARGEST_SIDE || !backing[POPUP_LAYER]) {
        fprintf(stderr,
                "blood bridge: cannot show a %dx%d popup; nothing changed; "
                "paint layer %d first and pass a positive size, or 0x0 to close it\n",
                (int)w, (int)h, POPUP_LAYER);
        return -1;
    }
    int shown = popup != 0;
    int32_t was_x = popup_x;
    int32_t was_y = popup_y + popup_dy;
    int32_t was_width = popup_width;
    int32_t was_height = popup_height;
    popup_x = x;
    popup_y = y;
    popup_width = w;
    popup_height = h;
    popup_closing = 0;
    unsigned long colour = (unsigned long)backdrop[POPUP_LAYER];
    // It selects only damage, so keys and the pointer keep reaching the player window.
    if (!popup) {
        popup = XCreateSimpleWindow(display, window, x, y + popup_dy, (unsigned)w, (unsigned)h, 0,
                                    0, colour);
        XSelectInput(display, popup, ExposureMask);
        keep_drawn(popup);
    } else {
        XSetWindowBackground(display, popup, colour);
        XMoveResizeWindow(display, popup, x, y + popup_dy, (unsigned)w, (unsigned)h);
    }
    XMapRaised(display, popup);
    present_all(POPUP_LAYER);
    if (shown)
        repair(was_x, was_y, was_width, was_height);
    XFlush(display);
    return 0;
}

int32_t tv_provider_surface(void)
{
    if (!display || !demo_mode || !window || !frame || !slot)
        return -1;
    if (!frame_mapped)
        return 0;

    // Another client may have destroyed the window before its event is read.
    XSync(display, False);
    previous_error_handler = XSetErrorHandler(ignore_requestor_error);
    XWindowAttributes parent;
    XWindowAttributes outer;
    XWindowAttributes inner;
    int known = XGetWindowAttributes(display, window, &parent) &&
                XGetWindowAttributes(display, frame, &outer) &&
                XGetWindowAttributes(display, slot, &inner);
    XSetErrorHandler(previous_error_handler);
    if (!known)
        return -1;
    if (parent.map_state != IsViewable || outer.map_state != IsViewable ||
        inner.map_state != IsViewable)
        return 0;

    int height = video_height + video_top;
    if (video_width <= 0 || video_height <= 0 || outer.x != frame_x || outer.y != frame_y ||
        outer.width != video_width || outer.height != height || inner.x != 0 ||
        inner.y != video_top || inner.width != video_width || inner.height != video_height ||
        frame_x < 0 || frame_y < 0 || frame_x + video_width > parent.width ||
        frame_y + height > parent.height)
        return 2;

    // Only the picture counts; a menu over the header hides no video.
    int top = frame_y + video_top;
    if (popup && popup_x < frame_x + video_width && popup_x + popup_width > frame_x &&
        popup_y + popup_dy < top + video_height && popup_y + popup_dy + popup_height > top)
        return 3;
    return 1;
}

int32_t tv_event(int32_t timeout_ms)
{
    if (!display) {
        fprintf(stderr, "blood bridge: cannot wait for events before the player is open\n");
        return -1;
    }
    // A negative timeout waits indefinitely, as in poll().
    uint64_t deadline = tv_now_ms() + (uint64_t)(timeout_ms > 0 ? timeout_ms : 0);

    for (;;) {
        current.code = TV_NONE;
        int code = next_x_event();
        if (code == TV_NONE)
            code = tv_mpv_event();
        // Checked here too, so a zero timeout still sees the helper.
        if (code == TV_NONE)
            code = provider_event();
        if (code != TV_NONE)
            return code;

        if (paste_window && tv_now_ms() >= paste_deadline) {
            paste_fail();
            continue;
        }

        int wait = -1;
        if (timeout_ms >= 0) {
            uint64_t now = tv_now_ms();
            if (now >= deadline)
                return TV_NONE;
            wait = (int)(deadline - now);
        }
        // A silent clipboard owner must not hold the request open.
        if (paste_window) {
            uint64_t now = tv_now_ms();
            int left = now < paste_deadline ? (int)(paste_deadline - now) : 0;
            if (wait < 0 || left < wait)
                wait = left;
        }

        struct pollfd fds[] = {
            {.fd = ConnectionNumber(display), .events = POLLIN},
            {.fd = wake_fd, .events = POLLIN},
            // Ignored by poll while negative.
            {.fd = provider_fd, .events = POLLIN},
        };
        if (poll(fds, 3, wait) < 0) {
            if (errno == EINTR)
                continue;
            fprintf(stderr, "blood bridge: poll failed: %s; restart the player\n", strerror(errno));
            return -1;
        }
        if (fds[1].revents & POLLIN) {
            // Cleared before the queue is drained, so a later wakeup is not lost.
            uint64_t count;
            ssize_t got = read(wake_fd, &count, sizeof count);
            (void)got;
        }
    }
}

int32_t tv_windows(void)
{
    return 0;
}

// The Linux harness measures CPU from outside the process.
int32_t tv_cpu_tenths(void)
{
    return -1;
}
