#include "player_host.h"

#include <inttypes.h>
#include <locale.h>
#include <stdio.h>
#include <string.h>

#include <mpv/client.h>

// One client per process.
static mpv_handle *mpv;
static int state_changed;
static int playback_restarted;
static uint64_t overlay_writes;

static int fail_mpv(const char *what, const char *detail, int code, const char *next)
{
    fprintf(stderr, "blood bridge: %s%s%s failed: %s; %s\n", what, detail[0] ? " " : "", detail,
            mpv_error_string(code), next);
    return -1;
}

void tv_mpv_close(void)
{
    if (mpv) {
        mpv_terminate_destroy(mpv);
        mpv = NULL;
    }
}

int32_t tv_mpv_open(int64_t wid, void (*wake)(void *))
{
    if (mpv) {
        fprintf(stderr, "blood bridge: player is already open; close it before opening again\n");
        return -1;
    }

    // mpv refuses to start under a locale with a different decimal separator.
    setlocale(LC_NUMERIC, "C");
    state_changed = 0;
    playback_restarted = 0;
    overlay_writes = 0;

    mpv = mpv_create();
    if (!mpv) {
        fprintf(stderr, "blood bridge: mpv_create failed; check free memory and the libmpv install\n");
        return -1;
    }

    int status = mpv_set_option(mpv, "wid", MPV_FORMAT_INT64, &wid);
    if (status >= 0)
        // terminal=no would otherwise hide why playback failed.
        status = mpv_request_log_messages(mpv, "error");
    if (status < 0) {
        fail_mpv("attaching mpv to the window", "", status, "check the libmpv version");
        tv_mpv_close();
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

static mpv_node string_node(const char *text)
{
    // mpv only reads strings passed into it.
    return (mpv_node){.u.string = (char *)text, .format = MPV_FORMAT_STRING};
}

static mpv_node int_node(int64_t value)
{
    return (mpv_node){.u.int64 = value, .format = MPV_FORMAT_INT64};
}

// Lets a harness on the IPC socket count submissions and see whether the controls are up.
static int publish_overlay(int shown)
{
    char text[32];
    snprintf(text, sizeof text, "%s:%" PRIu64, shown ? "on" : "off", overlay_writes);
    mpv_node node = string_node(text);
    int status = mpv_set_property(mpv, "user-data/blood-overlay", MPV_FORMAT_NODE, &node);
    if (status < 0)
        return fail_mpv("publishing the overlay status", "", status, "rerun with --no-overlay");
    return 0;
}

int32_t tv_overlay(const char *ass, int32_t w, int32_t h)
{
    if (!mpv) {
        fprintf(stderr, "blood bridge: cannot draw controls before the player is open\n");
        return -1;
    }
    int shown = ass[0] != '\0';
    // Named arguments keep the ASS text from being parsed as part of a command line.
    char *keys[] = {"name", "id", "format", "data", "res_x", "res_y"};
    mpv_node values[] = {
        string_node("osd-overlay"),
        int_node(1),
        string_node(shown ? "ass-events" : "none"),
        string_node(ass),
        int_node(w),
        int_node(h),
    };
    mpv_node_list list = {.num = 6, .values = values, .keys = keys};
    mpv_node args = {.u.list = &list, .format = MPV_FORMAT_NODE_MAP};
    int status = mpv_command_node(mpv, &args, NULL);
    if (status < 0)
        return fail_mpv("drawing controls", "with osd-overlay", status,
                        "this libmpv may not support it, so rerun with --no-overlay");
    overlay_writes++;
    return publish_overlay(shown);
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

    // time-pos is left out on purpose: it changes every frame.
    static const struct {
        const char *name;
        mpv_format format;
    } observed[] = {
        {"pause", MPV_FORMAT_FLAG},
        {"mute", MPV_FORMAT_FLAG},
        {"volume", MPV_FORMAT_DOUBLE},
        {"duration", MPV_FORMAT_DOUBLE},
    };
    for (size_t i = 0; i < sizeof observed / sizeof observed[0]; i++) {
        status = mpv_observe_property(mpv, 0, observed[i].name, observed[i].format);
        if (status < 0)
            return fail_mpv("observing", observed[i].name, status, "check the libmpv version");
    }
    if (publish_overlay(0) < 0)
        return -1;
    tv_show_window();
    return tv_command("loadfile fixture.mp4");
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

int32_t tv_mpv_event(void)
{
    if (!mpv) {
        fprintf(stderr, "blood bridge: cannot wait for events before the player is open\n");
        return -1;
    }
    for (;;) {
        const mpv_event *event = mpv_wait_event(mpv, 0);
        int code = TV_NONE;
        switch (event->event_id) {
        case MPV_EVENT_NONE:
            // A burst of changes is reported once, after the queue is drained.
            // A restart is kept apart because it settles a pending seek.
            if (playback_restarted) {
                playback_restarted = 0;
                return TV_RESTART;
            }
            if (state_changed) {
                state_changed = 0;
                return TV_STATE;
            }
            return TV_NONE;
        case MPV_EVENT_PROPERTY_CHANGE:
            state_changed = 1;
            break;
        case MPV_EVENT_PLAYBACK_RESTART:
            playback_restarted = 1;
            break;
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
