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
#include <stdlib.h>
#include <string.h>
#include <wchar.h>
#include <windows.h>
#include <imm.h>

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

enum {
    APP_SHOW = WM_APP,
    APP_FULLSCREEN,
    APP_STOP,
    APP_PLACE,
    APP_COMMIT,
    APP_POPUP,
    APP_MODE,
    APP_COPY,
    APP_PASTE,
    APP_SPOT,
    APP_FX,
};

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
    // Owned UTF-8 of a text event, without a terminator.
    char *text;
    size_t length;
} Event;

typedef struct {
    int32_t x;
    int32_t y;
    int32_t width;
    int32_t height;
    int32_t header;
} Place;

// The motion tv_fx asks for: the menu's vertical offset, the window's scrim, and whether a closing
// menu stays up.
typedef struct {
    int32_t dy;
    int32_t shade;
    int32_t hold;
} Effects;

// Set up before the window thread starts, or by it before it reports ready.
static HANDLE ui_thread;
static HANDLE wake_event;
static HWND window;
static int demo_mode;
// Demo only: the movable video frame, and the window inside it that mpv fills.
static HWND frame;
static HWND slot;
// Demo only: drawn menus, kept above the video.
static HWND popup;

#include "accessibility.h"

// Owned by the window thread.
static State live;
static WINDOWPLACEMENT windowed;
static int button_down;
static int pointer_inside;
static int wheel;
// The menu as last requested, and the motion applied to it.
static struct {
    Place box;
    int dy;
    int hold;
    int shown;
    // Asked to close while held.
    int closing;
} menu;

// Shared, under the lock.
static SRWLOCK lock = SRWLOCK_INIT;
static Event queue[CAPACITY];
static size_t head;
static size_t count;
static const char *failure;

// Owned by the Blood thread.
static State seen;
// The event last returned, which keeps its text readable until the next wait.
static Event current;
// The text field being edited, or 0.
static int32_t input_mode;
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

// Takes ownership of `text`.
static void push_event(int code, char *text, size_t length)
{
    AcquireSRWLockExclusive(&lock);
    Event *last = count ? &queue[(head + count - 1) % CAPACITY] : NULL;
    Event event = {.code = code, .state = live, .text = text, .length = length};
    // Only the newest entry may be replaced, which keeps presses and releases in order.
    if (last && last->code == code &&
        (code == TV_MOTION || code == TV_RESIZE || code == TV_PREEDIT)) {
        free(last->text);
        *last = event;
    } else if (count < CAPACITY) {
        queue[(head + count) % CAPACITY] = event;
        count++;
    } else {
        // Dropping a release or close silently would leave the controls stuck.
        failure = "the input queue overflowed";
        free(text);
    }
    ReleaseSRWLockExclusive(&lock);
    SetEvent(wake_event);
}

static void push(int code)
{
    push_event(code, NULL, 0);
}

static char *copy_text(const char *text, size_t length)
{
    char *copy = length ? malloc(length) : NULL;
    if (copy)
        memcpy(copy, text, length);
    return copy;
}

static void push_text(int code, const char *text, size_t length)
{
    char *copy = copy_text(text, length);
    if (length && !copy)
        push(TV_INPUT_ERROR);
    else
        push_event(code, copy, length);
}

// A reply to the event being handled goes first, so later input cannot move it to another field.
static int push_reply(int code, const char *text, size_t length)
{
    char *copy = copy_text(text, length);
    if (length && !copy)
        return 0;
    AcquireSRWLockExclusive(&lock);
    int room = count < CAPACITY;
    if (room) {
        head = (head + CAPACITY - 1) % CAPACITY;
        queue[head] = (Event){.code = code, .state = seen, .text = copy, .length = length};
        count++;
    }
    ReleaseSRWLockExclusive(&lock);
    if (!room)
        free(copy);
    return room;
}

// A cancelled composition must not come back from the queue.
static void drop_preedit(void)
{
    AcquireSRWLockExclusive(&lock);
    size_t kept = 0;
    for (size_t i = 0; i < count; i++) {
        Event event = queue[(head + i) % CAPACITY];
        if (event.code == TV_PREEDIT || event.code == TV_COMPOSE_CANCEL)
            free(event.text);
        else
            queue[(head + kept++) % CAPACITY] = event;
    }
    count = kept;
    ReleaseSRWLockExclusive(&lock);
}

static void free_events(void)
{
    for (size_t i = 0; i < count; i++)
        free(queue[(head + i) % CAPACITY].text);
    head = 0;
    count = 0;
    free(current.text);
    current = (Event){0};
}

static int carries_text(int code)
{
    return code == TV_COMMIT || code == TV_PREEDIT || code == TV_PASTED;
}

static int next_window_event(void)
{
    int code = TV_NONE;
    free(current.text);
    current = (Event){0};
    AcquireSRWLockExclusive(&lock);
    const char *what = failure;
    if (what)
        code = -1;
    while (!what && code == TV_NONE && count) {
        Event event = queue[head];
        head = (head + 1) % CAPACITY;
        count--;
        // Judged on delivery: the key that opens a field is handled before the text behind it.
        if (!input_mode) {
            if (carries_text(event.code) || event.code == TV_INPUT_ERROR ||
                event.code == TV_COMPOSE_CANCEL) {
                free(event.text);
                continue;
            }
            if (event.code == TV_SHIFT_PRESS)
                event.code = TV_PRESS;
        }
        current = event;
        seen = event.state;
        code = event.code;
    }
    ReleaseSRWLockExclusive(&lock);
    if (what)
        fprintf(stderr, "blood bridge: %s; playback cannot continue, restart the player\n", what);
    return code;
}

int32_t tv_input_text(uint8_t *out, size_t capacity)
{
    if (!out || !carries_text(current.code) || current.length > capacity)
        return -1;
    if (current.length)
        memcpy(out, current.text, current.length);
    if (current.length < capacity)
        out[current.length] = 0;
    return (int32_t)current.length;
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

// Demo only: shortcuts and keys that type nothing. Characters arrive as WM_CHAR, which has already
// applied Shift and the keyboard layout.
static int demo_key_code(WPARAM key)
{
    int shift = GetKeyState(VK_SHIFT) < 0;
    if (GetKeyState(VK_CONTROL) < 0) {
        // Control with Alt is AltGr, which types characters.
        if (GetKeyState(VK_MENU) < 0)
            return TV_NONE;
        switch (key) {
        case 'K':
            return TV_PALETTE;
        case 'B':
            return TV_SIDEBAR;
        case 'P':
            return TV_SETTINGS;
        case 'A':
            return TV_SELECT_ALL;
        case 'C':
            return TV_COPY;
        case 'X':
            return TV_CUT;
        case 'V':
            return TV_PASTE;
        case VK_LEFT:
            return shift ? TV_SELECT_WORD_LEFT : TV_WORD_LEFT;
        case VK_RIGHT:
            return shift ? TV_SELECT_WORD_RIGHT : TV_WORD_RIGHT;
        case VK_BACK:
            return TV_DELETE_WORD_LEFT;
        case VK_DELETE:
            return TV_DELETE_WORD_RIGHT;
        default:
            return TV_NONE;
        }
    }
    switch (key) {
    case VK_LEFT:
        return shift ? TV_SHIFT_LEFT : TV_LEFT;
    case VK_RIGHT:
        return shift ? TV_SHIFT_RIGHT : TV_RIGHT;
    case VK_UP:
        return TV_UP;
    case VK_DOWN:
        return TV_DOWN;
    case VK_ESCAPE:
        return TV_ESCAPE;
    case VK_RETURN:
        return TV_ENTER;
    case VK_TAB:
        return shift ? TV_SHIFT_TAB : TV_TAB;
    case VK_BACK:
        return TV_BACK;
    case VK_DELETE:
        return TV_DELETE;
    case VK_HOME:
        return shift ? TV_SHIFT_HOME : TV_HOME;
    case VK_END:
        return shift ? TV_SHIFT_END : TV_END_KEY;
    case VK_APPS:
        return TV_MENU_KEY;
    case VK_F10:
        return shift ? TV_MENU_KEY : TV_NONE;
    default:
        return TV_NONE;
    }
}

// Seeking, volume and editing repeat while a key is held; other keys fire once per press.
static int key_repeats(int code)
{
    return code == TV_LEFT || code == TV_RIGHT || code == TV_UP || code == TV_DOWN ||
           code == TV_BACK || code == TV_DELETE ||
           (code >= TV_SHIFT_LEFT && code <= TV_SHIFT_RIGHT) ||
           (code >= TV_WORD_LEFT && code <= TV_DELETE_WORD_RIGHT);
}

// Characters that toggle playback or open something must not flicker while held.
static int text_repeats(WPARAM character)
{
    return !strchr(" fFiIkKmMNqQtT/+=", (int)character);
}

#include "input.h"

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
           // Behind the popup, so moving the video never covers an open menu.
           SetWindowPos(frame, popup, place->x, place->y, place->width,
                        place->height + place->header, SWP_NOACTIVATE | SWP_SHOWWINDOW);
}

static void hide_popup(void)
{
    ShowWindow(popup, SW_HIDE);
    menu.shown = 0;
    menu.closing = 0;
}

static int place_popup(const Place *place)
{
    if (place->width == 0 && place->height == 0) {
        // An exit still being animated keeps the last picture up until tv_fx releases it.
        if (menu.hold && menu.shown)
            menu.closing = 1;
        else
            hide_popup();
        return 1;
    }
    menu.box = *place;
    menu.closing = 0;
    if (!SetWindowPos(popup, HWND_TOP, place->x, place->y + menu.dy, place->width, place->height,
                      SWP_NOACTIVATE | SWP_SHOWWINDOW))
        return 0;
    menu.shown = 1;
    // Windows would otherwise keep pixels from the previous size or position.
    InvalidateRect(popup, NULL, FALSE);
    return 1;
}

static void apply_effects(const Effects *effects)
{
    int dy = bounded(effects->dy, -CANVAS_LIMIT, CANVAS_LIMIT);
    int moved = dy != menu.dy;
    menu.dy = dy;
    menu.hold = effects->hold != 0;
    // The video is a child window, which repainting the parent leaves alone.
    if (canvas_shade(effects->shade))
        InvalidateRect(window, NULL, FALSE);
    if (menu.closing && !menu.hold)
        hide_popup();
    // Moving keeps the menu's pixels, so nothing is redrawn.
    else if (moved && menu.shown &&
             !SetWindowPos(popup, NULL, menu.box.x, menu.box.y + menu.dy, 0, 0,
                           SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE))
        fprintf(stderr, "blood bridge: cannot move the demo menu; it stays where it was\n");
}

// The frame shows the mini header and the popup its menu; the slot stays black under mpv.
static LRESULT CALLBACK video_proc(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam)
{
    if (hwnd == frame || hwnd == popup) {
        if (message == WM_ERASEBKGND)
            return 1;
        if (message == WM_PAINT) {
            canvas_present(hwnd, hwnd == frame ? LAYER_HEADER : LAYER_POPUP);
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
    case WM_GETOBJECT:
        if (demo_mode && (DWORD)lparam == (DWORD)OBJID_CLIENT)
            return access_object(hwnd, wparam, lparam);
        break;
    case WM_KEYDOWN: {
        int code = demo_mode ? demo_key_code(wparam) : key_code(wparam);
        if (code == TV_NONE)
            break;
        if (key_repeats(code) || !(lparam & (1L << 30)))
            push(code);
        return 0;
    }
    case WM_KEYUP:
        // Windows would turn the release into a second context request.
        if (demo_mode && wparam == VK_APPS)
            return 0;
        break;
    case WM_CHAR:
        if (!demo_mode)
            break;
        // Control alone makes a shortcut, not typing; AltGr holds Alt as well.
        if (GetKeyState(VK_CONTROL) >= 0 || GetKeyState(VK_MENU) < 0)
            type_unit((uint32_t)wparam, (lparam & (1L << 30)) != 0);
        return 0;
    case WM_UNICHAR:
        if (!demo_mode)
            break;
        // Asks whether this window takes whole code points.
        if (wparam == UNICODE_NOCHAR)
            return TRUE;
        type_point((uint32_t)wparam, (lparam & (1L << 30)) != 0);
        return 0;
    case WM_IME_SETCONTEXT:
        // The field draws the composition itself; the candidate list stays with Windows.
        if (demo_mode)
            lparam &= ~(LPARAM)ISC_SHOWUICOMPOSITIONWINDOW;
        break;
    case WM_IME_STARTCOMPOSITION:
        if (!demo_mode)
            break;
        apply_spot();
        return 0;
    case WM_IME_COMPOSITION:
        if (!demo_mode)
            break;
        // Not passed on: the default handler would type the result a second time.
        ime_composition(lparam);
        return 0;
    case WM_IME_ENDCOMPOSITION:
        if (!demo_mode)
            break;
        ime_end();
        return 0;
    case WM_KILLFOCUS:
        abandon_composition();
        break;
    case WM_SYSKEYDOWN:
        if (demo_mode && wparam == VK_F10 && GetKeyState(VK_SHIFT) < 0) {
            if (!(lparam & (1L << 30)))
                push(TV_MENU_KEY);
            return 0;
        }
        // Otherwise only Alt+arrows are the demo's; Alt+F4 and the window menu stay with Windows.
        if (!demo_mode || !(lparam & (1L << 29)) || (wparam != VK_LEFT && wparam != VK_RIGHT))
            break;
        if (!(lparam & (1L << 30)))
            push(wparam == VK_LEFT ? TV_PREV : TV_FORWARD);
        return 0;
    case WM_SYSCOMMAND:
        // Releasing Alt after a handled arrow must not enter the menu and swallow the next key.
        if (demo_mode && (wparam & 0xFFF0) == SC_KEYMENU && lparam == 0)
            return 0;
        break;
    case WM_MOUSEMOVE:
        mouse_move(hwnd, lparam);
        return 0;
    case WM_MOUSELEAVE:
        pointer_inside = 0;
        push(TV_LEAVE);
        return 0;
    case WM_LBUTTONDOWN:
        // A commit here could change the rows under the pointer before the press lands.
        abandon_composition();
        // Capture delivers the release even when the drag ends outside the window.
        SetCapture(hwnd);
        button_down = 1;
        move_pointer(lparam);
        push(demo_mode && (wparam & MK_SHIFT) ? TV_SHIFT_PRESS : TV_PRESS);
        return 0;
    case WM_RBUTTONDOWN:
        if (!demo_mode)
            break;
        abandon_composition();
        move_pointer(lparam);
        push(TV_CONTEXT);
        return 0;
    case WM_RBUTTONUP:
        if (!demo_mode)
            break;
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
    case APP_COMMIT: {
        if (!demo_mode)
            return 0;
        const Painting *painting = (const Painting *)lparam;
        if (painting->layer == LAYER_PATCH) {
            RECT changed;
            if (!canvas_patch(painting, &changed))
                return 0;
            InvalidateRect(hwnd, &changed, FALSE);
            return 1;
        }
        int layer = painting->layer;
        canvas_keep(layer, &painting->surface);
        InvalidateRect(layer == LAYER_ROOT ? hwnd : layer == LAYER_HEADER ? frame : popup, NULL,
                       FALSE);
        return 1;
    }
    case APP_FX:
        if (demo_mode)
            apply_effects((const Effects *)lparam);
        return 0;
    case APP_POPUP:
        return demo_mode && place_popup((const Place *)lparam);
    case APP_MODE:
        apply_mode((int32_t)wparam);
        return 0;
    case APP_COPY:
        return clipboard_write((const wchar_t *)lparam);
    case APP_PASTE:
        return clipboard_read((char *)lparam);
    case APP_SPOT:
        spot = (POINT){(short)LOWORD(lparam), (short)HIWORD(lparam)};
        apply_spot();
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

// The video windows start with a real size for mpv to open into. The frame and popup stay hidden
// until first placed.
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
    if (slot)
        popup = CreateWindowExW(0, VIDEO_CLASS, NULL, VIDEO_STYLE, 0, 0, 1, 1, window, NULL,
                                instance, NULL);
    return popup != NULL;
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
    if (demo_mode) {
        // No field is being edited, so an input method must not hold back shortcut keys.
        ImmAssociateContext(window, NULL);
    }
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
    // Safe when it never opened; it has to leave before the window does.
    tv_access_close();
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
    popup = NULL;
    canvas_close();
    free_events();
    input_mode = 0;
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
    memset(&menu, 0, sizeof menu);
    free_events();
    input_mode = 0;
    high_surrogate = 0;
    composing = 0;
    cancelling = 0;
    spot = (POINT){0};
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
    if (demo_mode)
        tv_access_open();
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

// Sent, not posted: the painting lives on this stack until the window thread has taken it.
static int canvas_post(const Painting *painting)
{
    return canvas_ready() && SendMessageW(window, APP_COMMIT, 0, (LPARAM)painting) != 0;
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

int32_t tv_popup(int32_t x, int32_t y, int32_t w, int32_t h)
{
    Place place = {x, y, w, h, 0};
    int valid = (w == 0 && h == 0) || (w > 0 && h > 0);
    if (!valid || !demo_mode || !window || !SendMessageW(window, APP_POPUP, 0, (LPARAM)&place)) {
        fprintf(stderr, "blood bridge: cannot place the demo menu; restart the demo\n");
        return -1;
    }
    return 0;
}

// Sent like the paintings and menu boxes, so the window thread applies them all in call order.
void tv_fx(int32_t dy, int32_t shade, int32_t hold)
{
    Effects effects = {dy, shade, hold};
    if (demo_mode && window)
        SendMessageW(window, APP_FX, 0, (LPARAM)&effects);
}

// Device codes are copied only by the Linux host.
int32_t tv_copy_code(const uint8_t *text, size_t length)
{
    (void)text;
    (void)length;
    return -1;
}
