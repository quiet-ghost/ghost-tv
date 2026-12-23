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
#include <windows.h>

#include "../player_host.h"

#define WINDOW_CLASS L"GhostTvBloodPlayer"
#define WINDOW_TITLE L"ghost-tv Blood player (Windows)"
// Clipping keeps the parent's background off the video child.
#define WINDOW_STYLE (WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN)
// Motion and resizes coalesce, so only a long stall of the Blood thread can fill this.
#define CAPACITY 1024

enum { APP_SHOW = WM_APP, APP_FULLSCREEN, APP_STOP };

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

// Set up before the window thread starts, or by it before it reports ready.
static HANDLE ui_thread;
static HANDLE wake_event;
static HWND window;

// Owned by the window thread.
static State live;
static WINDOWPLACEMENT windowed;
static int button_down;
static int pointer_inside;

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
        return TV_NONE;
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
    int over = GetCursorPos(&cursor) && WindowFromPoint(cursor) == hwnd;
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

static void end_press(void)
{
    if (!button_down)
        return;
    button_down = 0;
    push(TV_RELEASE);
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
            end_press();
            ReleaseCapture();
        }
        return 0;
    case WM_CAPTURECHANGED:
        // Another window took the pointer, so the real release will never arrive.
        end_press();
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

// 2560x1440 physical pixels where possible, otherwise 960x540 or the next 16:9 size that fits.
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
        width = 960;
        height = 540;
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
    if (!GetClientRect(window, &client)) {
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
    if (wake_event) {
        CloseHandle(wake_event);
        wake_event = NULL;
    }
}

int32_t tv_open(void)
{
    if (ui_thread || wake_event) {
        fprintf(stderr, "blood bridge: player is already open; close it before opening again\n");
        return -1;
    }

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
    if (tv_mpv_open((int64_t)(intptr_t)window, wake) != 0) {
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
