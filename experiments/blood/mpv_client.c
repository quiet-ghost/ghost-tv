#ifndef _WIN32
// lstat is not part of strict C17.
#define _POSIX_C_SOURCE 200809L
#endif

#include "player_host.h"

#include <inttypes.h>
#include <locale.h>
#include <stdio.h>
#include <string.h>
#ifndef _WIN32
#include <sys/stat.h>
#include <unistd.h>
#endif

#include <mpv/client.h>

// One client per process.
static mpv_handle *mpv;
static int state_changed;
static int playback_restarted;
static uint64_t overlay_writes;

// Resume points stop short of the end of the 15 second clips.
enum { DEMO_ITEMS = 12, DEMO_RESUME_LIMIT_MS = 14000 };
static int demo_mode;
// Provider mode is the demo shell playing remote media, whose details must stay out of logs.
static int provider_mode;
enum { PROVIDER_FILE_LIMIT = 96 * 1024 * 1024, PROVIDER_TICKET_MAX = 99999999 };
// The playlist entry the demo is playing, or 0 when it asked for none.
static int64_t demo_entry;
static char demo_path[32];
// Until the chosen file restarts playback, time-pos may still describe the one before it.
static enum { ENTRY_NONE, ENTRY_ASKED, ENTRY_STARTED, ENTRY_PLAYING } demo_stage;
static int demo_resumed;
static char shell_state[128];
static uint64_t file_starts;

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
    demo_mode = 0;
    provider_mode = 0;
    demo_entry = 0;
    demo_stage = ENTRY_NONE;
    demo_resumed = 0;
    shell_state[0] = '\0';
    file_starts = 0;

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

static int publish_shell(void)
{
    char text[sizeof shell_state + 24];
    snprintf(text, sizeof text, "%s:%" PRIu64, shell_state, file_starts);
    mpv_node node = string_node(text);
    int status = mpv_set_property(mpv, "user-data/blood-shell", MPV_FORMAT_NODE, &node);
    if (status < 0)
        return fail_mpv("publishing the demo status", "", status,
                        "playback continues; check the libmpv version");
    return 0;
}

int32_t tv_publish(const char *message)
{
    if (!mpv) {
        fprintf(stderr, "blood bridge: cannot publish the demo status before the player is open\n");
        return -1;
    }
    size_t length = strlen(message);
    if (length >= sizeof shell_state) {
        fprintf(stderr, "blood bridge: demo status is %zu bytes, limit %zu; the old one stays\n",
                length, sizeof shell_state - 1);
        return -1;
    }
    memcpy(shell_state, message, length + 1);
    return publish_shell();
}

int32_t tv_nav(const char *status)
{
    if (!mpv) {
        fprintf(stderr, "blood bridge: cannot publish the navigation status before the player is open\n");
        return -1;
    }
    mpv_node node = string_node(status);
    int result = mpv_set_property(mpv, "user-data/blood-nav", MPV_FORMAT_NODE, &node);
    if (result < 0)
        return fail_mpv("publishing the navigation status", "", result,
                        "playback continues; check the libmpv version");
    return 0;
}

int32_t tv_look(const char *status)
{
    if (!mpv) {
        fprintf(stderr, "blood bridge: cannot publish the look status before the player is open\n");
        return -1;
    }
    mpv_node node = string_node(status);
    int result = mpv_set_property(mpv, "user-data/blood-look", MPV_FORMAT_NODE, &node);
    if (result < 0)
        return fail_mpv("publishing the look status", "", result,
                        "playback continues; check the libmpv version");
    return 0;
}

int32_t tv_interaction(const char *status)
{
    if (!mpv) {
        fprintf(stderr, "blood bridge: cannot publish the editing status before the player is open\n");
        return -1;
    }
    mpv_node node = string_node(status);
    int result = mpv_set_property(mpv, "user-data/blood-edit", MPV_FORMAT_NODE, &node);
    if (result < 0)
        return fail_mpv("publishing the editing status", "", result,
                        "playback continues; check the libmpv version");
    return 0;
}

static int64_t loaded_entry(const mpv_node *result)
{
    if (result->format != MPV_FORMAT_NODE_MAP)
        return 0;
    const mpv_node_list *map = result->u.list;
    for (int i = 0; i < map->num; i++) {
        if (strcmp(map->keys[i], "playlist_entry_id") == 0 &&
            map->values[i].format == MPV_FORMAT_INT64)
            return map->values[i].u.int64;
    }
    return 0;
}

int32_t tv_provider_status(const char *status)
{
    if (!mpv) {
        fprintf(stderr, "blood bridge: cannot publish the provider status before the player is open\n");
        return -1;
    }
    size_t length = strlen(status);
    // Numbers only, so no title, account name or sign-in code can reach the IPC socket.
    if (length == 0 || length >= 96 || strspn(status, "0123456789:-") != length) {
        fprintf(stderr, "blood bridge: the provider status is not numeric; the old one stays\n");
        return -1;
    }
    mpv_node node = string_node(status);
    int result = mpv_set_property(mpv, "user-data/blood-provider", MPV_FORMAT_NODE, &node);
    if (result < 0)
        return fail_mpv("publishing the provider status", "", result,
                        "playback continues; check the libmpv version");
    return 0;
}

// Replaces the file and follows its playlist entry; `options` may be NULL. Returns 0, -1 if mpv
// refused the file, or -2 if it took the file but cannot be relied on to play it.
static int load_entry(const char *path, mpv_node_list *options, int resumed)
{
    // Named arguments work whether or not loadfile takes an index before its per-file options.
    char *keys[] = {"name", "url", "flags", "options"};
    mpv_node values[4] = {
        string_node("loadfile"),
        string_node(path),
        string_node("replace"),
    };
    if (options)
        values[3] = (mpv_node){.u.list = options, .format = MPV_FORMAT_NODE_MAP};
    mpv_node_list list = {.num = options ? 4 : 3, .values = values, .keys = keys};
    mpv_node args = {.u.list = &list, .format = MPV_FORMAT_NODE_MAP};
    mpv_node result;
    int status = mpv_command_node(mpv, &args, &result);
    if (status < 0) {
        fail_mpv("loading", path, status, "playback state is unchanged");
        return -1;
    }
    demo_entry = loaded_entry(&result);
    mpv_free_node_contents(&result);
    demo_stage = ENTRY_ASKED;
    demo_resumed = resumed;
    snprintf(demo_path, sizeof demo_path, "%s", path);
    if (demo_entry == 0) {
        fprintf(stderr, "blood bridge: mpv did not identify %s, so its end would be missed; "
                        "check the libmpv version\n",
                path);
        return -2;
    }
    // Pause outlives a file, so a new choice would otherwise start frozen.
    int paused = 0;
    status = mpv_set_property(mpv, "pause", MPV_FORMAT_FLAG, &paused);
    if (status < 0) {
        fail_mpv("unpausing", path, status, "press space to play it");
        return -2;
    }
    return 0;
}

// The helper publishes a whole regular file; anything else is not opened.
static int ready_file(const char *path)
{
#ifdef _WIN32
    (void)path;
    return 0;
#else
    struct stat info;
    return lstat(path, &info) == 0 && S_ISREG(info.st_mode) && info.st_size > 0 &&
           info.st_size <= PROVIDER_FILE_LIMIT;
#endif
}

// A pipe mpv did not accept is still ours to close.
static void drop_pipe(int fd)
{
#ifdef _WIN32
    (void)fd;
#else
    if (fd >= 0)
        close(fd);
#endif
}

int32_t tv_provider_load(int32_t ticket, int32_t live)
{
    if (!mpv || !provider_mode) {
        fprintf(stderr, "blood bridge: provider media can only play in a started provider mode\n");
        return -1;
    }
    if (ticket < 1 || ticket > PROVIDER_TICKET_MAX || (live != 0 && live != 1)) {
        fprintf(stderr, "blood bridge: invalid provider media request; choose the video again\n");
        return -1;
    }

    // The path is built here, so no helper can name another file or protocol.
    char path[sizeof demo_path];
    int pipe_fd = -1;
    if (live) {
        pipe_fd = tv_provider_pipe();
        if (pipe_fd < 0) {
            fprintf(stderr, "blood bridge: no live stream arrived; choose it again\n");
            return -1;
        }
        snprintf(path, sizeof path, "fdclose://%d", pipe_fd);
    } else {
        snprintf(path, sizeof path, "media/play-%d.mp4", (int)ticket);
        if (!ready_file(path)) {
            fprintf(stderr, "blood bridge: the video file is not ready; choose it again\n");
            return -1;
        }
    }

    // Naming the container stops the content from selecting a playlist or another demuxer.
    char *file_keys[] = {"demuxer-lavf-format"};
    mpv_node file_values[] = {string_node("mov")};
    // A pipe seeks only within what mpv has kept, so that buffer is bounded.
    char *live_keys[] = {"demuxer-lavf-format", "cache",
                         "force-seekable",      "hr-seek",
                         "demuxer-max-bytes",   "demuxer-max-back-bytes"};
    mpv_node live_values[] = {string_node("mpegts"), string_node("yes"),
                              string_node("yes"),    string_node("yes"),
                              string_node("96MiB"),  string_node("32MiB")};
    mpv_node_list options = {.num = live ? 6 : 1,
                             .values = live ? live_values : file_values,
                             .keys = live ? live_keys : file_keys};
    int loaded = load_entry(path, &options, 0);
    if (loaded == -1)
        drop_pipe(pipe_fd);
    else if (loaded < 0) {
        tv_command("stop");
        demo_entry = 0;
        demo_stage = ENTRY_NONE;
    }
    return loaded < 0 ? -1 : 0;
}

int32_t tv_load(int32_t item, int32_t resume_ms)
{
    if (!mpv || !demo_mode) {
        fprintf(stderr, "blood bridge: files can only be chosen in a started demo\n");
        return -1;
    }
    if (item < -1 || item >= DEMO_ITEMS) {
        fprintf(stderr, "blood bridge: no demo item %d; choose 0 to %d, or -1 to stop\n", (int)item,
                DEMO_ITEMS - 1);
        return -1;
    }
    if (item == -1) {
        if (tv_command("stop") < 0)
            return -1;
        demo_entry = 0;
        demo_stage = ENTRY_NONE;
        return 0;
    }
    if (provider_mode) {
        fprintf(stderr, "blood bridge: demo files cannot play in provider mode\n");
        return -1;
    }
    if (resume_ms < 0 || resume_ms >= DEMO_RESUME_LIMIT_MS) {
        fprintf(stderr, "blood bridge: cannot resume at %d ms; choose 0 to %d\n", (int)resume_ms,
                DEMO_RESUME_LIMIT_MS - 1);
        return -1;
    }

    char path[sizeof demo_path];
    snprintf(path, sizeof path, "offline/scene-%d.mp4", (int)item);
    char start[16];
    snprintf(start, sizeof start, "%d.%03d", (int)(resume_ms / 1000), (int)(resume_ms % 1000));
    char *option_keys[] = {"start"};
    mpv_node option_values[] = {string_node(start)};
    mpv_node_list options = {.num = 1, .values = option_values, .keys = option_keys};
    return load_entry(path, resume_ms > 0 ? &options : NULL, resume_ms > 0) < 0 ? -1 : 0;
}

// The media comes from a remote service: nothing in it may name another source, and mpv's log,
// which quotes paths and metadata, stays off.
static int harden_provider(void)
{
    static const struct {
        const char *key;
        const char *value;
    } options[] = {
        {"config", "no"},
        {"terminal", "no"},
        {"load-scripts", "no"},
        {"ytdl", "no"},
        {"access-references", "no"},
        {"load-unsafe-playlists", "no"},
        {"ordered-chapters", "no"},
        {"autoload-files", "no"},
        {"audio-file-auto", "no"},
        {"sub-auto", "no"},
        {"cover-art-auto", "no"},
        {"resume-playback", "no"},
        {"cache-on-disk", "no"},
        {"demuxer", "lavf"},
    };
    for (size_t i = 0; i < sizeof options / sizeof options[0]; i++)
        if (tv_option(options[i].key, options[i].value) < 0)
            return -1;
    int status = mpv_request_log_messages(mpv, "no");
    if (status < 0)
        return fail_mpv("silencing the mpv log", "", status, "check the libmpv version");
    return 0;
}

int32_t tv_start(int32_t demo)
{
    if (!mpv) {
        fprintf(stderr, "blood bridge: cannot start before the player is open\n");
        return -1;
    }
    demo_mode = demo != 0;
    provider_mode = demo == 2;
    if (provider_mode && harden_provider() < 0)
        return -1;
    // A forced window keeps one video child alive while nothing is playing.
    if (demo_mode && (tv_option("idle", "yes") < 0 || tv_option("force-window", "yes") < 0))
        return -1;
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
    return demo_mode ? 0 : tv_command("loadfile fixture.mp4");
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
            if (demo_stage == ENTRY_STARTED) {
                demo_stage = ENTRY_PLAYING;
                if (demo_resumed) {
                    demo_resumed = 0;
                    // Repeating the file would otherwise return to the resume point, not the start.
                    int status = mpv_set_property_string(mpv, "file-local-options/start", "none");
                    if (status < 0)
                        fail_mpv("clearing the resume point", "", status,
                                 "repeat may restart partway; choose the video again");
                }
            }
            break;
        case MPV_EVENT_SHUTDOWN:
            return TV_CLOSE;
        case MPV_EVENT_LOG_MESSAGE: {
            const mpv_event_log_message *log = event->data;
            if (!provider_mode)
                fprintf(stderr, "mpv %s: %s", log->prefix, log->text);
            break;
        }
        case MPV_EVENT_START_FILE: {
            const mpv_event_start_file *start = event->data;
            if (demo_stage == ENTRY_ASKED && start->playlist_entry_id == demo_entry)
                demo_stage = ENTRY_STARTED;
            file_starts++;
            if (shell_state[0] != '\0')
                publish_shell();
            break;
        }
        case MPV_EVENT_END_FILE: {
            const mpv_event_end_file *end = event->data;
            // A replaced or stopped file reports late and must not end the current choice.
            if (demo_mode && end->playlist_entry_id != demo_entry)
                break;
            if (end->reason == MPV_END_FILE_REASON_ERROR && provider_mode) {
                demo_entry = 0;
                demo_stage = ENTRY_NONE;
                // mpv's error text names the failure, never the source.
                fprintf(stderr, "blood bridge: provider playback failed: %s; choose it again\n",
                        mpv_error_string(end->error));
                code = TV_MEDIA_ERROR;
                break;
            }
            if (end->reason == MPV_END_FILE_REASON_ERROR)
                return fail_mpv("playing", demo_mode ? demo_path : "fixture.mp4", end->error,
                                "check the file and the video and audio drivers");
            if (!demo_mode) {
                if (end->reason != MPV_END_FILE_REASON_REDIRECT)
                    return TV_CLOSE;
            } else if (end->reason == MPV_END_FILE_REASON_EOF) {
                demo_entry = 0;
                demo_stage = ENTRY_NONE;
                code = TV_END;
            } else if (end->reason == MPV_END_FILE_REASON_QUIT) {
                return TV_CLOSE;
            }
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
    // A position from the previous file would be saved against the new one.
    if (demo_mode && demo_stage != ENTRY_PLAYING && strcmp(property, "time-pos") == 0)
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

#ifdef _WIN32
// The provider socket exists only on Linux, and the Windows player refuses the provider flag.
int32_t tv_provider_open(int32_t fd)
{
    (void)fd;
    fprintf(stderr, "blood bridge: provider mode needs Linux; run the demo instead\n");
    return -1;
}

int32_t tv_provider_send(const uint8_t *bytes, size_t length)
{
    (void)bytes;
    (void)length;
    return -1;
}

int32_t tv_provider_read(uint8_t *out, size_t capacity)
{
    (void)out;
    (void)capacity;
    return -1;
}

int32_t tv_provider_art(int32_t slot, int32_t ticket, int32_t ordinal)
{
    (void)slot;
    (void)ticket;
    (void)ordinal;
    return -1;
}

int32_t tv_provider_pipe(void)
{
    return -1;
}
#endif
