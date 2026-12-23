// The C surface of the player: one window per platform, one shared libmpv client.
// Window and client calls are made from the main thread only.
#ifndef TV_PLAYER_HOST_H
#define TV_PLAYER_HOST_H

#include <stddef.h>
#include <stdint.h>

// The numbers are shared with the Blood side.
enum {
    TV_NONE = 0,
    TV_SPACE = 1,
    TV_LEFT = 2,
    TV_RIGHT = 3,
    TV_CLOSE = 4,
    TV_ESCAPE = 5,
    TV_FULLSCREEN = 6,
    TV_MUTE = 7,
    TV_UP = 8,
    TV_DOWN = 9,
    TV_MOTION = 10,
    TV_PRESS = 11,
    TV_RELEASE = 12,
    TV_RESIZE = 13,
    TV_STATE = 14,
    TV_LEAVE = 15,
    TV_RESTART = 16,
    // Only the demo acts on the codes from here on.
    TV_MINI = 17,
    TV_ENTER = 18,
    TV_TAB = 19,
    TV_WHEEL_UP = 20,
    TV_WHEEL_DOWN = 21,
    // The demo's current file played to its end.
    TV_END = 22,
    TV_BACK = 23,
    // The pointer grab was lost, so no release will follow.
    TV_CANCEL = 24,
    // Ctrl+K, Ctrl+B, Ctrl+P, Alt+Left and Alt+Right.
    TV_PALETTE = 25,
    TV_SIDEBAR = 26,
    TV_SETTINGS = 27,
    TV_PREV = 28,
    TV_FORWARD = 29,
    // Text editing; TV_SELECT_ALL is Ctrl+A.
    TV_DELETE = 31,
    TV_HOME = 32,
    TV_END_KEY = 33,
    TV_SELECT_ALL = 34,
    // A printable ASCII key press in the demo is TV_TEXT plus its character.
    TV_TEXT = 1000,
};

// Shared libmpv client, in mpv_client.c.

// Creates mpv drawing into the window `wid`; returns 0, or -1 after reporting why.
// `wake` runs on mpv's threads, so it may only signal the main thread.
int32_t tv_mpv_open(int64_t wid, void (*wake)(void *));
// Safe to repeat. Call before destroying the window or whatever `wake` signals.
void tv_mpv_close(void);
// Drains queued mpv events without blocking: one event code, TV_NONE, or -1 if fatal.
int32_t tv_mpv_event(void);

int32_t tv_option(const char *key, const char *value);
// Initializes mpv and shows the window. 0 plays fixture.mp4; 1 idles until tv_load.
int32_t tv_start(int32_t demo);
// Demo only: plays offline/scene-<item>.mp4 (0 to 11) unpaused from `resume_ms` (0 to 13999), or
// stops for -1. tv_read reports no time-pos until that file has started playing.
int32_t tv_load(int32_t item, int32_t resume_ms);
// Sets user-data/blood-shell to `message`, ":" and the number of files mpv has started.
int32_t tv_publish(const char *message);
// Sets user-data/blood-nav to `status`, which never carries typed text. Returns 0 or -1.
int32_t tv_nav(const char *status);
// Sets user-data/blood-look to `status`, which holds theme names and counts only. Returns 0 or -1.
int32_t tv_look(const char *status);
int32_t tv_command(const char *cmd);
// Returns the number of bytes copied, without a terminator, or -1.
int32_t tv_read(const char *property, uint8_t *out, size_t capacity);
int32_t tv_overlay(const char *ass, int32_t w, int32_t h);

// The demo's saved preferences, in profile.c. Only GTV_BLOOD_PROFILE enables any file access.

// Reads at most 32768 bytes and holds the profile lock until tv_profile_close. Returns the byte
// count, 0 for a new profile, -1 when disabled, or -2 when unavailable, locked or unsafe.
// Removes GTV_BLOOD_PROFILE and GTV_BLOOD_SCHEME from the environment, so call tv_system_dark first.
int32_t tv_profile_read(uint8_t *out, size_t capacity);
// Returns 0 or -1.
int32_t tv_profile_write(const uint8_t *bytes, size_t length);
// Releases the lock; safe without a successful read.
void tv_profile_close(void);
// 1 for a dark desktop, also when unknown, else 0.
int32_t tv_system_dark(void);

// Implemented once by each platform host.

// Puts the window on screen; tv_start calls it once mpv is initialized.
void tv_show_window(void);

// With `demo` set, mpv draws into a video slot that tv_place positions inside the window.
int32_t tv_open(int32_t demo);
// Safe after a failed or partial tv_open, and safe to repeat.
void tv_close(void);
// Waits for the next event code; a negative timeout waits indefinitely.
int32_t tv_event(int32_t timeout_ms);
int32_t tv_x(void);
int32_t tv_y(void);
int32_t tv_width(void);
int32_t tv_height(void);
int32_t tv_is_fullscreen(void);
int32_t tv_fullscreen(int32_t active);
uint64_t tv_now_ms(void);
// 1 on Win32, 0 on X11.
int32_t tv_windows(void);
// Process CPU since the last call in tenths of a percent of one core, or -1 if unavailable.
int32_t tv_cpu_tenths(void);

// The demo's in-window layout and static drawing. Coordinates are physical pixels.

// DPI scale in percent.
int32_t tv_scale(void);
// Moves the video frame to (x, y): a header of height `header` above a w by h picture.
// A zero size hides it. Returns 0 or -1.
int32_t tv_place(int32_t x, int32_t y, int32_t w, int32_t h, int32_t header);
// Shows the menu child at (x, y) above the video and header, or hides it for a zero box. It never
// takes focus, and input on it reaches the window as before. Returns 0 or -1.
int32_t tv_popup(int32_t x, int32_t y, int32_t w, int32_t h);
// Starts a cached drawing of layer 0 (window), 1 (frame header) or 2 (menu); returns 0 or -1.
int32_t tv_paint_begin(int32_t layer, int32_t w, int32_t h);
// Colors are 0xRRGGBB.
void tv_rect(int32_t x, int32_t y, int32_t w, int32_t h, int32_t radius, int32_t rgb);
void tv_line(int32_t x1, int32_t y1, int32_t x2, int32_t y2, int32_t thickness, int32_t rgb);
// One line of UTF-8 with its top-left at (x, y), cut with an ellipsis at `max_width`.
void tv_text(int32_t x, int32_t y, int32_t max_width, int32_t size, int32_t bold, int32_t rgb,
             const char *text);
// Draws offline/cover-<index>.bgra cropped to fill the rounded box.
void tv_art(int32_t index, int32_t x, int32_t y, int32_t w, int32_t h, int32_t radius);
// Shows the drawing; the host keeps it until the next one. Returns 0 or -1.
int32_t tv_paint_end(void);

#endif
