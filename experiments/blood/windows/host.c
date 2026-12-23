// The Win32 side of the Blood player. A dedicated thread owns the window, so it keeps pumping while
// libmpv creates or destroys its child; input reaches the Blood thread through a queue.
#ifndef UNICODE
#define UNICODE
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
// Per-monitor DPI calls need the Windows 10 declarations.
#ifndef WINVER
#define WINVER 0x0A00
#endif
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#endif

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <windows.h>

#include "../player_host.h"
#include "canvas.h"

#define WINDOW_CLASS L"GhostTvBloodPlayer"
#define WINDOW_TITLE L"ghost-tv Blood player (Windows)"
// Clipping keeps the parent's background off the video child.
#define WINDOW_STYLE (WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN)
#define VIDEO_CLASS L"GhostTvBloodVideo"
// Mouse input over a disabled child goes to the main window, so all hit testing stays there.
#define VIDEO_STYLE (WS_CHILD | WS_DISABLED | WS_CLIPCHILDREN | WS_CLIPSIBLINGS)
// Motion and resizes coalesce, so only a long stall of the Blood thread can fill this.
#define CAPACITY 1024

enum { APP_SHOW = WM_APP, APP_FULLSCREEN, APP_STOP, APP_PLACE, APP_COMMIT };

typedef struct {
    int32_t x;
    int32_t y;
    int32_t width;
    int32_t height;
    int32_t fullscreen;
} State;

// Each event carries the state it happened in, so later input cannot move an earlier press.
typedef struct {
    int code;
    State state;
} Event;

typedef struct {
    int32_t x;
    int32_t y;
    int32_t width;
    int32_t height;
    int32_t header;
} Place;

// Set up before the window thread starts, or by it before it reports ready.
static HANDLE ui_thread;
static HANDLE wake_event;
static HWND window;
static int demo_mode;
// Demo only: the movable video frame, and the window inside it that mpv fills.
static HWND frame;
static HWND slot;

// Owned by the window thread.
static State live;
static WINDOWPLACEMENT windowed;
static int button_down;
static int pointer_inside;
static int wheel;

// Shared, under the lock.
static SRWLOCK lock = SRWLOCK_INIT;
static Event queue[CAPACITY];
static size_t head;
static size_t count;
static const char *failure;

// Owned by the Blood thread.
static State seen;
static uint64_t cpu_before;
static uint64_t wall_before;

int32_t tv_windows(void)
{
    return 1;
}

static uint64_t ticks(void)
{
    LARGE_INTEGER now;
    QueryPerformanceCounter(&now);
    return (uint64_t)now.QuadPart;
}

static uint64_t ticks_per_second(void)
{
    LARGE_INTEGER frequency;
    QueryPerformanceFrequency(&frequency);
    return (uint64_t)frequency.QuadPart;
}

uint64_t tv_now_ms(void)
{
    uint64_t now = ticks();
    uint64_t second = ticks_per_second();
    // Split so that a long uptime cannot overflow the multiplication.
    return now / second * 1000 + now % second * 1000 / second;
}

// Kernel and user time of the whole process, in 100 ns units.
static int process_time(uint64_t *total)
{
    FILETIME created, exited, kernel, user;
    if (!GetProcessTimes(GetCurrentProcess(), &created, &exited, &kernel, &user))
        return 0;
    ULARGE_INTEGER k = {.LowPart = kernel.dwLowDateTime, .HighPart = kernel.dwHighDateTime};
    ULARGE_INTEGER u = {.LowPart = user.dwLowDateTime, .HighPart = user.dwHighDateTime};
    *total = k.QuadPart + u.QuadPart;
    return 1;
}

// Tenths of a percent of one core since the previous call.
int32_t tv_cpu_tenths(void)
{
    uint64_t cpu = 0;
    if (!process_time(&cpu)) {
        wall_before = 0;
        return -1;
    }
    uint64_t now = ticks();
    int32_t result = -1;
    if (wall_before != 0 && now > wall_before) {
        double cpu_seconds = (double)(cpu - cpu_before) / 1e7;
        double wall_seconds = (double)(now - wall_before) / (double)ticks_per_second();
        result = (int32_t)(cpu_seconds / wall_seconds * 1000.0 + 0.5);
    }
    cpu_before = cpu;
    wall_before = now;
    return result;
}

static void fail_window(const char *what)
{
    AcquireSRWLockExclusive(&lock);
    failure = what;
    ReleaseSRWLockExclusive(&lock);
    SetEvent(wake_event);
}

static void push(int code)
{
    AcquireSRWLockExclusive(&lock);
    Event *last = count ? &queue[(head + count - 1) % CAPACITY] : NULL;
    // Only the newest entry may be replaced, which keeps presses and releases in order.
    if (last && last->code == code && (code == TV_MOTION || code == TV_RESIZE)) {
        last->state = live;
    } else if (count < CAPACITY) {
        queue[(head + count) % CAPACITY] = (Event){.code = code, .state = live};
        count++;
    } else {
        // Dropping a release or close silently would leave the controls stuck.
        failure = "the input queue overflowed";
    }
    ReleaseSRWLockExclusive(&lock);
    SetEvent(wake_event);
}

static int next_window_event(void)
{
    int code = TV_NONE;
    AcquireSRWLockExclusive(&lock);
    const char *what = failure;
    if (what) {
        code = -1;
    } else if (count) {
        code = queue[head].code;
        seen = queue[head].state;
        head = (head + 1) % CAPACITY;
        count--;
    }
    ReleaseSRWLockExclusive(&lock);
    if (what)
        fprintf(stderr, "blood bridge: %s; playback cannot continue, restart the player\n", what);
    return code;
}

static void cover_monitor(void)
{
    MONITORINFO monitor = {.cbSize = sizeof monitor};
    if (!GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &monitor)) {
        fprintf(stderr, "blood bridge: cannot read the monitor size; press F to restore\n");
        return;
    }
    RECT area = monitor.rcMonitor;
    SetWindowPos(window, HWND_TOP, area.left, area.top, area.right - area.left,
                 area.bottom - area.top, SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED);
}

static void set_fullscreen(int active)
{
    if (active == live.fullscreen)
        return;
    LONG_PTR style = GetWindowLongPtrW(window, GWL_STYLE);
    if (active) {
        windowed.length = sizeof windowed;
        if (!GetWindowPlacement(window, &windowed)) {
            fprintf(stderr, "blood bridge: cannot save the window position; staying windowed\n");
            return;
        }
        // Set first: the resize messages below have to report the new state.
        live.fullscreen = 1;
        SetWindowLongPtrW(window, GWL_STYLE, style & ~(LONG_PTR)WS_OVERLAPPEDWINDOW);
        cover_monitor();
    } else {
        live.fullscreen = 0;
        SetWindowLongPtrW(window, GWL_STYLE, style | WS_OVERLAPPEDWINDOW);
        SetWindowPlacement(window, &windowed);
        SetWindowPos(window, NULL, 0, 0, 0, 0,
                     SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE |
                         SWP_FRAMECHANGED);
    }
    push(TV_RESIZE);
}

static int demo_key_code(WPARAM key)
{
    switch (key) {
    case 'I':
        return TV_MINI;
    case VK_RETURN:
        return TV_ENTER;
    case VK_TAB:
        return TV_TAB;
    case VK_BACK:
        return TV_BACK;
    default:
        return TV_NONE;
    }
}

static int key_code(WPARAM key)
{
    switch (key) {
    case VK_SPACE:
    case 'K':
        return TV_SPACE;
    case VK_LEFT:
        return TV_LEFT;
    case VK_RIGHT:
        return TV_RIGHT;
    case 'Q':
        return TV_CLOSE;
    case VK_ESCAPE:
        return TV_ESCAPE;
    case 'F':
        return TV_FULLSCREEN;
    case 'M':
        return TV_MUTE;
    case VK_UP:
        return TV_UP;
    case VK_DOWN:
        return TV_DOWN;
    default:
        return demo_mode ? demo_key_code(key) : TV_NONE;
    }
}

static void move_pointer(LPARAM position)
{
    // Signed: a captured pointer can be left of or above the window.
    live.x = (short)LOWORD(position);
    live.y = (short)HIWORD(position);
}

static void mouse_move(HWND hwnd, LPARAM position)
{
    POINT cursor;
    // Posted messages can arrive while the real cursor is elsewhere.
    HWND under = GetCursorPos(&cursor) ? WindowFromPoint(cursor) : NULL;
    // The demo's video windows are part of the client area.
    int over = under == hwnd || (demo_mode && under && IsChild(hwnd, under));
    // Windows repeats moves under a still cursor, which would keep the controls up.
    if (over && pointer_inside && (short)LOWORD(position) == live.x &&
        (short)HIWORD(position) == live.y)
        return;
    // Tracking while the cursor is elsewhere would report a leave at once.
    if (over) {
        TRACKMOUSEEVENT track = {.cbSize = sizeof track, .dwFlags = TME_LEAVE, .hwndTrack = hwnd};
        TrackMouseEvent(&track);
    }
    pointer_inside = 1;
    move_pointer(position);
    push(TV_MOTION);
}

static void end_press(int code)
{
    if (!button_down)
        return;
    button_down = 0;
    push(code);
}

static void turn_wheel(int delta)
{
    // Precise touchpads send fractions of a notch.
    wheel += delta;
    for (; wheel >= WHEEL_DELTA; wheel -= WHEEL_DELTA)
        push(TV_WHEEL_UP);
    for (; wheel <= -WHEEL_DELTA; wheel += WHEEL_DELTA)
        push(TV_WHEEL_DOWN);
}

static int place_video(const Place *place)
{
    if (place->width == 0 && place->height == 0) {
        ShowWindow(frame, SW_HIDE);
        return 1;
    }
    // The slot keeps its place inside the frame during a drag, so only the frame moves.
    return SetWindowPos(slot, NULL, 0, place->header, place->width, place->height,
                        SWP_NOZORDER | SWP_NOACTIVATE) &&
           SetWindowPos(frame, HWND_TOP, place->x, place->y, place->width,
                        place->height + place->header, SWP_NOACTIVATE | SWP_SHOWWINDOW);
}

// The frame shows the mini header; the slot stays black until mpv covers it.
static LRESULT CALLBACK video_proc(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam)
{
    if (hwnd == frame) {
        if (message == WM_ERASEBKGND)
            return 1;
        if (message == WM_PAINT) {
            canvas_present(hwnd, LAYER_HEADER);
            return 0;
        }
    }
    return DefWindowProcW(hwnd, message, wparam, lparam);
}

static LRESULT CALLBACK window_proc(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam)
{
    switch (message) {
    case WM_NCCREATE:
        window = hwnd;
        break;
    case WM_KEYDOWN: {
        int code = key_code(wparam);
        if (code == TV_NONE)
            break;
        // Seeking and volume repeat while a key is held; everything else fires once per press.
        int repeats = code == TV_LEFT || code == TV_RIGHT || code == TV_UP || code == TV_DOWN;
        if (repeats || !(lparam & (1L << 30)))
            push(code);
        return 0;
    }
    case WM_MOUSEMOVE:
        mouse_move(hwnd, lparam);
        return 0;
    case WM_MOUSELEAVE:
        pointer_inside = 0;
        push(TV_LEAVE);
        return 0;
    case WM_LBUTTONDOWN:
        // Capture delivers the release even when the drag ends outside the window.
        SetCapture(hwnd);
        button_down = 1;
        move_pointer(lparam);
        push(TV_PRESS);
        return 0;
    case WM_LBUTTONUP:
        if (button_down) {
            move_pointer(lparam);
            // Ends the press first, so the capture change this causes is ignored.
            end_press(TV_RELEASE);
            ReleaseCapture();
        }
        return 0;
    case WM_CAPTURECHANGED:
        // Another window took the pointer, so the real release will never arrive.
        end_press(demo_mode ? TV_CANCEL : TV_RELEASE);
        return 0;
    case WM_MOUSEWHEEL: {
        // Unlike other mouse messages, this one carries screen coordinates.
        POINT point = {(short)LOWORD(lparam), (short)HIWORD(lparam)};
        if (!demo_mode || !ScreenToClient(hwnd, &point))
            break;
        live.x = point.x;
        live.y = point.y;
        turn_wheel(GET_WHEEL_DELTA_WPARAM(wparam));
        return 0;
    }
    case WM_ERASEBKGND:
        if (!demo_mode)
            break;
        // Painting covers the whole area, and erasing first would flicker.
        return 1;
    case WM_PAINT:
        if (!demo_mode)
            break;
        canvas_present(hwnd, LAYER_ROOT);
        return 0;
    case WM_SIZE:
        // A minimized window reports zero; keep the size it will come back to.
        if (wparam != SIZE_MINIMIZED && LOWORD(lparam) > 0 && HIWORD(lparam) > 0 &&
            (LOWORD(lparam) != live.width || HIWORD(lparam) != live.height)) {
            live.width = LOWORD(lparam);
            live.height = HIWORD(lparam);
            push(TV_RESIZE);
        }
        return 0;
    case WM_DPICHANGED:
        if (live.fullscreen) {
            cover_monitor();
        } else {
            const RECT *area = (const RECT *)lparam;
            SetWindowPos(hwnd, NULL, area->left, area->top, area->right - area->left,
                         area->bottom - area->top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        // The demo lays out by scale, which can change without the size changing.
        if (demo_mode)
            push(TV_RESIZE);
        return 0;
    case WM_DISPLAYCHANGE:
        if (live.fullscreen)
            cover_monitor();
        break;
    case WM_CLOSE:
        // The window stays until mpv has removed its child.
        push(TV_CLOSE);
        return 0;
    case WM_DESTROY:
        push(TV_CLOSE);
        PostQuitMessage(0);
        return 0;
    case APP_SHOW:
        // Unlike SW_SHOWNORMAL, this is not overridden by how the process was launched.
        ShowWindow(hwnd, SW_SHOW);
        return 0;
    case APP_FULLSCREEN:
        set_fullscreen(wparam != 0);
        return 0;
    case APP_STOP:
        DestroyWindow(hwnd);
        return 0;
    case APP_PLACE:
        return demo_mode && place_video((const Place *)lparam);
    case APP_COMMIT:
        if (!demo_mode)
            return 0;
        canvas_keep((int)wparam, (const Surface *)lparam);
        InvalidateRect(wparam == LAYER_ROOT ? hwnd : frame, NULL, FALSE);
        return 1;
    default:
        break;
    }
    return DefWindowProcW(hwnd, message, wparam, lparam);
}

// The outer rectangle for a client size, and whether it fits in the work area.
static int fits(int width, int height, UINT dpi, const RECT *work, RECT *outer)
{
    *outer = (RECT){0, 0, width, height};
    return AdjustWindowRectExForDpi(outer, WINDOW_STYLE, FALSE, 0, dpi) &&
           outer->right - outer->left <= work->right - work->left &&
           outer->bottom - outer->top <= work->bottom - work->top;
}

static int scale_percent(UINT dpi)
{
    return bounded((int)(dpi * 100 / 96), 100, 200);
}

// 2560x1440 physical pixels where possible, otherwise 960x540 or the next 16:9 size that fits.
// The demo lays out by DPI, so its fallback grows with it.
static void place_window(void)
{
    MONITORINFO monitor = {.cbSize = sizeof monitor};
    if (!GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY), &monitor)) {
        fprintf(stderr, "blood bridge: cannot read the work area; keeping the default size\n");
        return;
    }
    RECT work = monitor.rcWork;
    UINT dpi = GetDpiForWindow(window);
    int width = 2560;
    int height = 1440;
    RECT outer;
    if (!fits(width, height, dpi, &work, &outer)) {
        // Sixtieths of 960x540 keep the size exactly 16:9.
        int units = demo_mode ? 60 * scale_percent(dpi) / 100 : 60;
        width = 16 * units;
        height = 9 * units;
        while (!fits(width, height, dpi, &work, &outer) && width > 160) {
            width -= 16;
            height -= 9;
        }
    }
    int outer_width = outer.right - outer.left;
    int outer_height = outer.bottom - outer.top;
    SetWindowPos(window, NULL, work.left + (work.right - work.left - outer_width) / 2,
                 work.top + (work.bottom - work.top - outer_height) / 2, outer_width, outer_height,
                 SWP_NOZORDER | SWP_NOACTIVATE);
}

// Both start with a real size for mpv to open into, and stay hidden until the first tv_place.
static int create_video(HINSTANCE instance)
{
    WNDCLASSEXW video_class = {
        .cbSize = sizeof video_class,
        .lpfnWndProc = video_proc,
        .hInstance = instance,
        .hbrBackground = (HBRUSH)GetStockObject(BLACK_BRUSH),
        .lpszClassName = VIDEO_CLASS,
    };
    if (!RegisterClassExW(&video_class) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS)
        return 0;
    frame = CreateWindowExW(0, VIDEO_CLASS, NULL, VIDEO_STYLE, 0, 0, 640, 360, window, NULL,
                            instance, NULL);
    if (frame)
        slot = CreateWindowExW(0, VIDEO_CLASS, NULL, VIDEO_STYLE | WS_VISIBLE, 0, 0, 640, 360,
                               frame, NULL, instance, NULL);
    return slot != NULL;
}

static int create_window(void)
{
    // Access denied means the awareness was already fixed, for example by a manifest.
    if (!SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) &&
        GetLastError() != ERROR_ACCESS_DENIED)
        fprintf(stderr, "blood bridge: per-monitor DPI is unavailable; sizes may be scaled\n");

    HINSTANCE instance = GetModuleHandleW(NULL);
    WNDCLASSEXW window_class = {
        .cbSize = sizeof window_class,
        .lpfnWndProc = window_proc,
        .hInstance = instance,
        .hCursor = LoadCursorW(NULL, IDC_ARROW),
        .hbrBackground = (HBRUSH)GetStockObject(BLACK_BRUSH),
        .lpszClassName = WINDOW_CLASS,
    };
    if (!RegisterClassExW(&window_class) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS)
        return 0;

    // Start on the primary monitor's origin; the final size depends on that monitor's DPI.
    if (!CreateWindowExW(0, WINDOW_CLASS, WINDOW_TITLE, WINDOW_STYLE, 0, 0, 640, 480, NULL, NULL,
                         instance, NULL))
        return 0;
    place_window();

    RECT client;
    if ((demo_mode && !create_video(instance)) || !GetClientRect(window, &client)) {
        DestroyWindow(window);
        return 0;
    }
    live.width = client.right;
    live.height = client.bottom;
    push(TV_RESIZE);
    fprintf(stderr, "blood bridge: window client is %dx%d physical pixels%s\n", (int)live.width,
            (int)live.height,
            live.width == 2560 && live.height == 1440 ? "" : "; 2560x1440 was not met");
    return 1;
}

static DWORD WINAPI run_window(LPVOID ready)
{
    int created = create_window();
    if (!created) {
        fprintf(stderr, "blood bridge: window creation failed with Windows error %lu\n",
                GetLastError());
        window = NULL;
    }
    // The Blood thread is still waiting, so this cannot race its getters.
    seen = live;
    SetEvent((HANDLE)ready);
    if (!created)
        return 1;

    MSG message;
    BOOL result;
    while ((result = GetMessageW(&message, NULL, 0, 0)) > 0) {
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    if (result < 0)
        fail_window("the window message loop failed");
    return 0;
}

// Runs on mpv's threads, where calling back into mpv is not allowed.
static void wake(void *unused)
{
    (void)unused;
    SetEvent(wake_event);
}

void tv_close(void)
{
    // mpv draws into a child of the window, and the window thread must pump while that goes away.
    tv_mpv_close();
    if (ui_thread) {
        if (window)
            PostMessageW(window, APP_STOP, 0, 0);
        WaitForSingleObject(ui_thread, INFINITE);
        CloseHandle(ui_thread);
        ui_thread = NULL;
    }
    window = NULL;
    frame = NULL;
    slot = NULL;
    canvas_close();
    if (wake_event) {
        CloseHandle(wake_event);
        wake_event = NULL;
    }
}

int32_t tv_open(int32_t demo)
{
    if (ui_thread || wake_event) {
        fprintf(stderr, "blood bridge: player is already open; close it before opening again\n");
        return -1;
    }

    demo_mode = demo != 0;
    wheel = 0;
    live = (State){.x = -1, .y = -1};
    button_down = 0;
    pointer_inside = 0;
    head = 0;
    count = 0;
    failure = NULL;
    wall_before = 0;
    // Takes the baseline for the first report.
    tv_cpu_tenths();

    wake_event = CreateEventW(NULL, FALSE, FALSE, NULL);
    HANDLE ready = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (wake_event && ready)
        ui_thread = CreateThread(NULL, 0, run_window, ready, 0, NULL);
    if (ui_thread)
        WaitForSingleObject(ready, INFINITE);
    else
        fprintf(stderr, "blood bridge: cannot start the window thread, Windows error %lu; "
                        "check free memory\n",
                GetLastError());
    if (ready)
        CloseHandle(ready);
    if (!ui_thread || !window) {
        tv_close();
        return -1;
    }
    HWND target = demo_mode ? slot : window;
    if (tv_mpv_open((int64_t)(intptr_t)target, wake) != 0) {
        tv_close();
        return -1;
    }
    return 0;
}

void tv_show_window(void)
{
    if (!window || !PostMessageW(window, APP_SHOW, 0, 0))
        fprintf(stderr, "blood bridge: cannot show the window; restart the player\n");
}

int32_t tv_event(int32_t timeout_ms)
{
    if (!ui_thread || !window) {
        fprintf(stderr, "blood bridge: cannot wait for events before the player is open\n");
        return -1;
    }
    // A negative timeout waits indefinitely.
    uint64_t deadline = tv_now_ms() + (uint64_t)(timeout_ms > 0 ? timeout_ms : 0);

    for (;;) {
        int code = next_window_event();
        if (code == TV_NONE)
            code = tv_mpv_event();
        if (code != TV_NONE)
            return code;

        DWORD wait = INFINITE;
        if (timeout_ms >= 0) {
            uint64_t now = tv_now_ms();
            if (now >= deadline)
                return TV_NONE;
            wait = (DWORD)(deadline - now);
        }
        if (WaitForSingleObject(wake_event, wait) == WAIT_FAILED) {
            fprintf(stderr, "blood bridge: waiting failed, Windows error %lu; restart the player\n",
                    GetLastError());
            return -1;
        }
    }
}

int32_t tv_x(void)
{
    return seen.x;
}

int32_t tv_y(void)
{
    return seen.y;
}

int32_t tv_width(void)
{
    return seen.width;
}

int32_t tv_height(void)
{
    return seen.height;
}

int32_t tv_is_fullscreen(void)
{
    return seen.fullscreen;
}

int32_t tv_fullscreen(int32_t active)
{
    if (!window || !PostMessageW(window, APP_FULLSCREEN, active != 0, 0)) {
        fprintf(stderr, "blood bridge: fullscreen request failed; maximize the window instead\n");
        return -1;
    }
    return 0;
}

static int canvas_ready(void)
{
    return demo_mode && window;
}

// Sent, not posted: the surface lives on this stack until the window thread has taken it.
static int canvas_post(int layer, const Surface *surface)
{
    return canvas_ready() && SendMessageW(window, APP_COMMIT, (WPARAM)layer, (LPARAM)surface) != 0;
}

int32_t tv_scale(void)
{
    return window ? scale_percent(GetDpiForWindow(window)) : 100;
}

int32_t tv_place(int32_t x, int32_t y, int32_t w, int32_t h, int32_t header)
{
    Place place = {x, y, w, h, header};
    int valid = header >= 0 && ((w == 0 && h == 0) || (w > 0 && h > 0));
    if (!valid || !demo_mode || !window || !SendMessageW(window, APP_PLACE, 0, (LPARAM)&place)) {
        fprintf(stderr, "blood bridge: cannot place the demo video; restart the demo\n");
        return -1;
    }
    return 0;
}
