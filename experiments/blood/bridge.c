#define _POSIX_C_SOURCE 200809L

#include <errno.h>
#include <locale.h>
#include <poll.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/eventfd.h>
#include <time.h>
#include <unistd.h>

#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/keysym.h>
#include <mpv/client.h>

enum { TV_NONE, TV_SPACE, TV_LEFT, TV_RIGHT, TV_CLOSE };

// One player per process, driven from the main thread only.
static Display *display;
static Window window;
static Atom wm_protocols;
static Atom wm_delete;
static mpv_handle *mpv;
static int wake_fd = -1;

// Runs on mpv's threads, where calling back into mpv is not allowed.
static void wake(void *unused)
{
    (void)unused;
    uint64_t one = 1;
    // EAGAIN only means a wakeup is already pending.
    ssize_t written = write(wake_fd, &one, sizeof one);
    (void)written;
}

static int fail_mpv(const char *what, const char *detail, int code, const char *next)
{
    fprintf(stderr, "blood bridge: %s%s%s failed: %s; %s\n", what, detail[0] ? " " : "", detail,
            mpv_error_string(code), next);
    return -1;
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
    if (mpv) {
        mpv_terminate_destroy(mpv);
        mpv = NULL;
    }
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
}

int32_t tv_open(void)
{
    if (display || mpv) {
        fprintf(stderr, "blood bridge: player is already open; close it before opening again\n");
        return -1;
    }

    // mpv refuses to start under a locale with a different decimal separator.
    setlocale(LC_NUMERIC, "C");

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

    int screen = DefaultScreen(display);
    unsigned long black = BlackPixel(display, screen);
    window = XCreateSimpleWindow(display, RootWindow(display, screen), 0, 0, 1280, 720, 0, black,
                                 black);
    // Keys reach this window because mpv's child does not select them.
    XSelectInput(display, window, KeyPressMask | StructureNotifyMask);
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

    mpv = mpv_create();
    if (!mpv) {
        fprintf(stderr, "blood bridge: mpv_create failed; check free memory and the libmpv install\n");
        tv_close();
        return -1;
    }

    int64_t wid = (int64_t)window;
    int status = mpv_set_option(mpv, "wid", MPV_FORMAT_INT64, &wid);
    if (status >= 0)
        // terminal=no would otherwise hide why playback failed.
        status = mpv_request_log_messages(mpv, "error");
    if (status < 0) {
        fail_mpv("attaching mpv to the window", "", status, "check the libmpv version");
        tv_close();
        return -1;
    }
    mpv_set_wakeup_callback(mpv, wake, NULL);
    return 0;
}

int32_t tv_option(const char *key, const char *value)
{
    if (!mpv) {
        fprintf(stderr, "blood bridge: cannot set option %s before the player is open\n", key);
        return -1;
    }
    int status = mpv_set_option_string(mpv, key, value);
    if (status < 0)
        return fail_mpv("setting option", key, status, "check its value and the libmpv version");
    return 0;
}

int32_t tv_command(const char *cmd)
{
    if (!mpv) {
        fprintf(stderr, "blood bridge: cannot run \"%s\" before the player is open\n", cmd);
        return -1;
    }
    int status = mpv_command_string(mpv, cmd);
    if (status < 0)
        return fail_mpv("command", cmd, status, "playback state is unchanged");
    return 0;
}

int32_t tv_start(void)
{
    if (!mpv) {
        fprintf(stderr, "blood bridge: cannot start before the player is open\n");
        return -1;
    }
    int status = mpv_initialize(mpv);
    if (status < 0)
        return fail_mpv("mpv_initialize", "", status, "check the options and GPU driver");
    XMapWindow(display, window);
    XSync(display, False);
    return tv_command("loadfile fixture.mp4");
}

static int key_code(XKeyEvent *event)
{
    switch (XLookupKeysym(event, 0)) {
    case XK_space:
        return TV_SPACE;
    case XK_Left:
        return TV_LEFT;
    case XK_Right:
        return TV_RIGHT;
    case XK_q:
    case XK_Escape:
        return TV_CLOSE;
    default:
        return TV_NONE;
    }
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
            code = key_code(&event.xkey);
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

static int message_code(const mpv_event_client_message *message)
{
    if (message->num_args != 2 || strcmp(message->args[0], "blood-key") != 0)
        return TV_NONE;
    const char *key = message->args[1];
    if (strcmp(key, "space") == 0)
        return TV_SPACE;
    if (strcmp(key, "left") == 0)
        return TV_LEFT;
    if (strcmp(key, "right") == 0)
        return TV_RIGHT;
    if (strcmp(key, "quit") == 0)
        return TV_CLOSE;
    return TV_NONE;
}

// Returns an event code, TV_NONE once the queue is empty, or -1 on a playback error.
static int next_mpv_event(void)
{
    for (;;) {
        const mpv_event *event = mpv_wait_event(mpv, 0);
        int code = TV_NONE;
        switch (event->event_id) {
        case MPV_EVENT_NONE:
            return TV_NONE;
        case MPV_EVENT_SHUTDOWN:
            return TV_CLOSE;
        case MPV_EVENT_LOG_MESSAGE: {
            const mpv_event_log_message *log = event->data;
            fprintf(stderr, "mpv %s: %s", log->prefix, log->text);
            break;
        }
        case MPV_EVENT_END_FILE: {
            const mpv_event_end_file *end = event->data;
            if (end->reason == MPV_END_FILE_REASON_ERROR)
                return fail_mpv("playing", "fixture.mp4", end->error,
                                "check the file and the video and audio drivers");
            if (end->reason != MPV_END_FILE_REASON_REDIRECT)
                return TV_CLOSE;
            break;
        }
        case MPV_EVENT_CLIENT_MESSAGE:
            code = message_code(event->data);
            break;
        default:
            break;
        }
        if (code != TV_NONE)
            return code;
    }
}

int32_t tv_event(int32_t timeout_ms)
{
    if (!display || !mpv) {
        fprintf(stderr, "blood bridge: cannot wait for events before the player is open\n");
        return -1;
    }
    // A negative timeout waits indefinitely, as in poll().
    uint64_t deadline = tv_now_ms() + (uint64_t)(timeout_ms > 0 ? timeout_ms : 0);

    for (;;) {
        int code = next_x_event();
        if (code == TV_NONE)
            code = next_mpv_event();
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

int32_t tv_read(const char *property, uint8_t *out, size_t capacity)
{
    if (!mpv)
        return -1;
    char *value = mpv_get_property_string(mpv, property);
    if (!value)
        return -1;
    size_t length = strlen(value);
    int32_t result = -1;
    if (length <= capacity && length <= INT32_MAX) {
        memcpy(out, value, length);
        result = (int32_t)length;
    } else {
        fprintf(stderr, "blood bridge: %s needs %zu bytes but has %zu; enlarge the read buffer\n",
                property, length, capacity);
    }
    mpv_free(value);
    return result;
}
