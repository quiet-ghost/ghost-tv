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

// Last known pointer and window state, so reading it never costs an X round trip.
static int32_t pointer_x;
static int32_t pointer_y;
static int32_t window_width;
static int32_t window_height;
static int32_t window_fullscreen;
// Toggle keys already down, by keycode.
static uint8_t held_keys[256];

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
    if (wake_fd >= 0) {
        close(wake_fd);
        wake_fd = -1;
    }
    if (display) {
        if (window)
            XDestroyWindow(display, window);
        XCloseDisplay(display);
        display = NULL;
        window = 0;
    }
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

int32_t tv_open(void)
{
    if (display) {
        fprintf(stderr, "blood bridge: player is already open; close it before opening again\n");
        return -1;
    }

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

    int screen = DefaultScreen(display);
    unsigned long black = BlackPixel(display, screen);
    window = XCreateSimpleWindow(display, RootWindow(display, screen), 0, 0,
                                 (unsigned)window_width, (unsigned)window_height, 0, black, black);
    // Keys and pointer events reach this window because mpv's child does not select them.
    XSelectInput(display, window,
                 KeyPressMask | KeyReleaseMask | FocusChangeMask | PointerMotionMask |
                     ButtonPressMask | ButtonReleaseMask | LeaveWindowMask | StructureNotifyMask |
                     PropertyChangeMask);
    // Otherwise a held key arrives as release and press pairs, indistinguishable from tapping.
    Bool detectable = False;
    XkbSetDetectableAutoRepeat(display, True, &detectable);
    if (!detectable)
        fprintf(stderr, "blood bridge: the X server cannot report held keys; "
                        "holding a toggle key will repeat it\n");
    name_window();
    // mpv uses a separate connection, so the window must already exist server-side.
    XSync(display, False);

    wake_fd = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
    if (wake_fd < 0) {
        fprintf(stderr, "blood bridge: eventfd failed: %s; check the open file limit\n",
                strerror(errno));
        tv_close();
        return -1;
    }

    if (tv_mpv_open((int64_t)window, wake) < 0) {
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

// Seeking and volume repeat while a key is held; everything else fires once per press.
static int key_press(XKeyEvent *event)
{
    int code = key_code(event);
    if (code == TV_LEFT || code == TV_RIGHT || code == TV_UP || code == TV_DOWN)
        return code;
    uint8_t *held = &held_keys[event->keycode & 0xff];
    if (*held)
        return TV_NONE;
    *held = 1;
    return code;
}

static void move_pointer(int x, int y)
{
    pointer_x = x;
    pointer_y = y;
}

// Skips to the newest of a run of like events; stopping at any other type keeps releases in order.
static void latest(XEvent *event)
{
    while (XEventsQueued(display, QueuedAlready) > 0) {
        XEvent next;
        XPeekEvent(display, &next);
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

static int next_x_event(void)
{
    // XPending also flushes and reads the socket, so nothing is left queued before poll.
    while (XPending(display)) {
        XEvent event;
        XNextEvent(display, &event);
        int code = TV_NONE;
        switch (event.type) {
        case KeyPress:
            code = key_press(&event.xkey);
            break;
        case KeyRelease:
            held_keys[event.xkey.keycode & 0xff] = 0;
            break;
        case FocusOut:
            // The release may go to another window.
            memset(held_keys, 0, sizeof held_keys);
            break;
        case MotionNotify:
            latest(&event);
            move_pointer(event.xmotion.x, event.xmotion.y);
            code = TV_MOTION;
            break;
        case ButtonPress:
        case ButtonRelease:
            if (event.xbutton.button == Button1) {
                move_pointer(event.xbutton.x, event.xbutton.y);
                code = event.type == ButtonPress ? TV_PRESS : TV_RELEASE;
            }
            break;
        case LeaveNotify:
            // Crossing into mpv's child is still inside the player.
            if (event.xcrossing.mode == NotifyNormal && event.xcrossing.detail != NotifyInferior) {
                move_pointer(event.xcrossing.x, event.xcrossing.y);
                code = TV_LEAVE;
            }
            break;
        case ConfigureNotify:
            latest(&event);
            code = resize_code(&event.xconfigure);
            break;
        case PropertyNotify:
            if (event.xproperty.window == window && event.xproperty.atom == net_wm_state)
                code = fullscreen_code();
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
                code = TV_CLOSE;
            }
            break;
        }
        if (code != TV_NONE)
            return code;
    }
    return TV_NONE;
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

int32_t tv_event(int32_t timeout_ms)
{
    if (!display) {
        fprintf(stderr, "blood bridge: cannot wait for events before the player is open\n");
        return -1;
    }
    // A negative timeout waits indefinitely, as in poll().
    uint64_t deadline = tv_now_ms() + (uint64_t)(timeout_ms > 0 ? timeout_ms : 0);

    for (;;) {
        int code = next_x_event();
        if (code == TV_NONE)
            code = tv_mpv_event();
        if (code != TV_NONE)
            return code;

        int wait = -1;
        if (timeout_ms >= 0) {
            uint64_t now = tv_now_ms();
            if (now >= deadline)
                return TV_NONE;
            wait = (int)(deadline - now);
        }

        struct pollfd fds[] = {
            {.fd = ConnectionNumber(display), .events = POLLIN},
            {.fd = wake_fd, .events = POLLIN},
        };
        if (poll(fds, 2, wait) < 0) {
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
