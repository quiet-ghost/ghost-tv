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
    // The host delivers these in the demo only; tv_input_mode gates text input.
    // A whole UTF-8 commit (IME, non-ASCII or several characters), never a shortcut.
    TV_COMMIT = 37,
    // The whole uncommitted composition; empty cancels it.
    TV_PREEDIT = 38,
    TV_COPY = 39,
    TV_CUT = 40,
    // Ctrl+V asks for the clipboard; TV_PASTED carries the reply.
    TV_PASTE = 41,
    TV_PASTED = 42,
    // Right button down, at tv_x and tv_y; no left button events accompany it.
    TV_CONTEXT = 43,
    // The Menu key or Shift+F10.
    TV_MENU_KEY = 44,
    TV_SHIFT_TAB = 45,
    TV_SHIFT_LEFT = 46,
    TV_SHIFT_RIGHT = 47,
    TV_SHIFT_HOME = 48,
    TV_SHIFT_END = 49,
    TV_WORD_LEFT = 50,
    TV_WORD_RIGHT = 51,
    TV_SELECT_WORD_LEFT = 52,
    TV_SELECT_WORD_RIGHT = 53,
    // Ctrl+Backspace and Ctrl+Delete.
    TV_DELETE_WORD_LEFT = 54,
    TV_DELETE_WORD_RIGHT = 55,
    TV_INPUT_ERROR = 56,
    // Composition was abandoned, for example on focus loss.
    TV_COMPOSE_CANCEL = 57,
    // Shift and left button down in a text field; the release is TV_RELEASE.
    TV_SHIFT_PRESS = 58,
    // A provider datagram is waiting, or its socket closed; tv_provider_read tells which.
    TV_PROVIDER = 59,
    // The provider's current file failed; the player stays usable.
    TV_MEDIA_ERROR = 60,
    // Most bytes one text packet carries.
    TV_TEXT_CAP = 4096,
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
// Initializes mpv and shows the window. 0 plays fixture.mp4; 1 idles until tv_load; 2 is the demo
// window in provider mode, which idles until tv_provider_load and keeps mpv's log off.
int32_t tv_start(int32_t demo);
// Demo only: plays offline/scene-<item>.mp4 (0 to 11) unpaused from `resume_ms` (0 to 13999), or
// stops for -1. tv_read reports no time-pos until that file has started playing. Provider mode
// only accepts -1.
int32_t tv_load(int32_t item, int32_t resume_ms);
// Sets user-data/blood-shell to `message`, ":" and the number of files mpv has started.
int32_t tv_publish(const char *message);
// Sets user-data/blood-nav to `status`, which never carries typed text. Returns 0 or -1.
int32_t tv_nav(const char *status);
// Sets user-data/blood-look to `status`, which holds theme names and counts only. Returns 0 or -1.
int32_t tv_look(const char *status);
// Sets user-data/blood-edit to `status`, which holds editing counts only. Returns 0 or -1.
int32_t tv_interaction(const char *status);
int32_t tv_command(const char *cmd);
// Returns the number of bytes copied, without a terminator, or -1.
int32_t tv_read(const char *property, uint8_t *out, size_t capacity);
int32_t tv_overlay(const char *ass, int32_t w, int32_t h);

// Provider mode. Calls return 0, or a negative value on failure, unless noted. All but
// tv_provider_load and tv_provider_status belong to the Linux host and fail on Windows.

// Adopts the launcher's private SOCK_SEQPACKET descriptor.
int32_t tv_provider_open(int32_t fd);
// Sends one datagram without blocking.
int32_t tv_provider_send(const uint8_t *bytes, size_t length);
// Returns the length of the waiting datagram, or a negative value on failure.
int32_t tv_provider_read(uint8_t *out, size_t capacity);
// Replaces cached artwork `slot` with media/t<ticket>-<ordinal>.bgra.
int32_t tv_provider_art(int32_t slot, int32_t ticket, int32_t ordinal);
// Hands over the pipe that came with the last live reply, or -1. The caller then owns it.
int32_t tv_provider_pipe(void);
// Plays media/play-<ticket>.mp4, or for `live` 1 the MPEG-TS or MP4 stream from tv_provider_pipe.
int32_t tv_provider_load(int32_t ticket, int32_t live);
// Whether the current media has shown video: 0 none, 1 waiting for the first frame, 2 playing,
// 3 buffering, 4 no video track, 5 timed out. Deadlines advance only when this or an event is
// read, so ask about once a second while media is active. Always 0 outside provider mode.
int32_t tv_provider_video(void);
#ifndef _WIN32
// For diagnostics only: -1 unknown, 0 video hidden, 1 mapped, 2 mismatched child, 3 under a popup.
int32_t tv_provider_surface(void);
#endif
// Sets user-data/blood-provider to `status`: digits, ':' and '-' only.
int32_t tv_provider_status(const char *status);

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

// Text input and the clipboard. Typed and pasted text is never logged.

// Copies the text of the TV_COMMIT, TV_PREEDIT or TV_PASTED event last returned by tv_event.
// Returns the byte count, without a terminator, or a negative value for no room, NUL or bad UTF-8.
int32_t tv_input_text(uint8_t *out, size_t capacity);
// 0 off (the initial mode), 1 Search, 2 Palette, 3 Themes. Safe to repeat; a change of mode
// cancels pending input.
void tv_input_mode(int32_t mode);
// Clipboard calls are made only while editing and return 0, or a negative value on failure.
int32_t tv_copy(const uint8_t *text, size_t length);
// Asks for the clipboard; TV_PASTED or TV_INPUT_ERROR follows.
int32_t tv_paste(void);
// Puts a provider sign-in code, 4 to 16 of A-Z, 0-9 and '-', on the clipboard from the user's
// Copy action, outside text input. Returns 0, or -1; Windows always returns -1.
int32_t tv_copy_code(const uint8_t *text, size_t length);
// Places the input method's candidate window at (x, y) in the client area.
void tv_ime_spot(int32_t x, int32_t y);
// 1 if the system or GTV_BLOOD_REDUCED_MOTION=1 asks for reduced motion, else 0.
int32_t tv_reduced_motion(void);

// The demo's accessibility tree. The host opens it once its window exists, before mpv, and closes
// it before destroying the window.
void tv_access_open(void);
// Lines of role, focused, selected and name, separated by tabs. Holds no typed text.
void tv_access(const char *tree);
void tv_access_close(void);

// The demo's in-window layout and static drawing. Coordinates are physical pixels.

// DPI scale in percent: GTV_BLOOD_SCALE, else the desktop's setting, within 100..200.
int32_t tv_scale(void);
// Moves the video frame to (x, y): a header of height `header` above a w by h picture.
// A zero size hides it. Returns 0 or -1.
int32_t tv_place(int32_t x, int32_t y, int32_t w, int32_t h, int32_t header);
// Shows the menu child at (x, y) above the video and header, or hides it for a zero box. It never
// takes focus, and input on it reaches the window as before. Returns 0 or -1.
int32_t tv_popup(int32_t x, int32_t y, int32_t w, int32_t h);
// Animation state, applied without repainting. `dy` offsets the menu child from where tv_popup put
// it. `shade` darkens the cached layer 0, 0 to 1000 where 1000 is 55% black; video is untouched,
// and later paints and patches stay under it. While `hold` is 1, hiding the child waits until a
// call with 0.
void tv_fx(int32_t dy, int32_t shade, int32_t hold);
// Starts a cached drawing of layer 0 (window), 1 (frame header) or 2 (menu); returns 0 or -1.
int32_t tv_paint_begin(int32_t layer, int32_t w, int32_t h);
// Colors are 0xRRGGBB.
void tv_rect(int32_t x, int32_t y, int32_t w, int32_t h, int32_t radius, int32_t rgb);
void tv_line(int32_t x1, int32_t y1, int32_t x2, int32_t y2, int32_t thickness, int32_t rgb);
// One line of UTF-8 with its top-left at (x, y), cut with an ellipsis at `max_width`. `weight` is 0
// for regular (400), 1 for semibold (600), or a numeric weight clamped to 100..900.
void tv_text(int32_t x, int32_t y, int32_t max_width, int32_t size, int32_t weight, int32_t rgb,
             const char *text);
// Text measurement, only during a paint; both return -1 when invalid and shape no more than
// tv_text draws. The width in pixels of `text` on one line, uncut.
int32_t tv_text_width(int32_t size, int32_t weight, const char *text);
// The bytes of `text` on the first line when word-wrapped to `width`, breaking between graphemes
// inside a word too long for it: the full length if all fits, 0 if not even one grapheme does.
// Spaces or a newline that end the line are counted but take no room; trim them before drawing.
int32_t tv_text_fit(int32_t width, int32_t size, int32_t weight, const char *text);
// An editable line with its top-left at (x, y) in popup coordinates, scrolled to show the caret.
// `text` includes any composition; `caret`, `anchor`, `pre_start` and `pre_end` are byte offsets,
// and equal pre offsets mean no composition. `client_x` and `client_y` are the field's origin in
// the window, for tv_ime_spot.
void tv_field(int32_t x, int32_t y, int32_t width, int32_t size, int32_t ink, int32_t accent,
              int32_t selection, const char *text, int32_t caret, int32_t anchor, int32_t pre_start,
              int32_t pre_end, int32_t client_x, int32_t client_y);
// The byte offset nearest `client_x` in the field as last painted, or a negative value on failure.
int32_t tv_field_hit(int32_t client_x);
// Draws offline/cover-<index>.bgra cropped to fill the rounded box.
void tv_art(int32_t index, int32_t x, int32_t y, int32_t w, int32_t h, int32_t radius);
// Darkens what has been drawn on layer 0, behind a panel. Never touches video.
void tv_dim(void);
// Starts a drawing in local coordinates that tv_paint_end copies over the box at (x, y) of the
// cached layer 0, clipped to it. It must cover its whole box. Returns 0 or -1.
int32_t tv_patch(int32_t x, int32_t y, int32_t w, int32_t h);
// Shows the drawing; the host keeps it until the next one. Returns 0 or -1.
int32_t tv_paint_end(void);

#endif
