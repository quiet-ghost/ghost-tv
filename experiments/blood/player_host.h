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
int32_t tv_start(void);
int32_t tv_command(const char *cmd);
// Returns the number of bytes copied, without a terminator, or -1.
int32_t tv_read(const char *property, uint8_t *out, size_t capacity);
int32_t tv_overlay(const char *ass, int32_t w, int32_t h);

// Implemented once by each platform host.

// Puts the window on screen; tv_start calls it just before loading the file.
void tv_show_window(void);

int32_t tv_open(void);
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

#endif
