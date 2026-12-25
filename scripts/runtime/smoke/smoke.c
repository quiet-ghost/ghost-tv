// Smoke test of an LGPL runtime package (docs/runtime-builds.md). Prints libmpv's and
// FFmpeg's versions, licences and build configuration, fails if any of them is GPL or non-free,
// checks the hardware decoders ghost-tv relies on are built in, and decodes a clip headless
// (vo=null, ao=null): once in software, once with hwdec=auto-safe (which falls back to software on
// a machine without a GPU, as CI runners are). On Windows it also renders the clip through libmpv's
// Direct3D 11 render API, on the GPU or else WARP, and reads the pictures back.
//
//   smoke <clip> <hwdevice,...> <min-frames>
//
// <hwdevice,...>: FFmpeg hardware device types that must exist (Linux: vaapi,cuda,drm; Windows:
// d3d11va,dxva2,cuda). <min-frames>: frames the clip must decode to. Exit status 0 when every
// check passed, 1 otherwise; each failed check prints a "FAIL:" line.
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavfilter/avfilter.h>
#include <libavformat/avformat.h>
#include <libavutil/avutil.h>
#include <libavutil/hwcontext.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>
#include <mpv/client.h>
#ifdef _WIN32
#define COBJMACROS
#include <windows.h>
#include <d3d11.h>
#include <mpv/render.h>
#include <mpv/render_d3d11.h>
#endif

static int failures;

static void fail(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    fputs("FAIL: ", stdout);
    vprintf(fmt, ap);
    va_end(ap);
    putchar('\n');
    failures++;
}

static void check_lgpl(const char *lib, const char *license, const char *configuration) {
    printf("%-14s %s\n", lib, license);
    if (!strstr(license, "LGPL"))
        fail("%s's licence is \"%s\", expected LGPL", lib, license);
    if (strstr(configuration, "--enable-gpl") || strstr(configuration, "--enable-nonfree") ||
        strstr(configuration, "--enable-version3"))
        fail("%s was configured with --enable-gpl, --enable-nonfree or --enable-version3", lib);
}

static void check_ffmpeg(const char *required) {
    printf("FFmpeg %s\nconfiguration: %s\n", av_version_info(), avutil_configuration());
    check_lgpl("libavutil", avutil_license(), avutil_configuration());
    check_lgpl("libavcodec", avcodec_license(), avcodec_configuration());
    check_lgpl("libavformat", avformat_license(), avformat_configuration());
    check_lgpl("libavfilter", avfilter_license(), avfilter_configuration());
    check_lgpl("libswscale", swscale_license(), swscale_configuration());
    check_lgpl("libswresample", swresample_license(), swresample_configuration());

    printf("hardware device types:");
    for (enum AVHWDeviceType t = av_hwdevice_iterate_types(AV_HWDEVICE_TYPE_NONE);
         t != AV_HWDEVICE_TYPE_NONE; t = av_hwdevice_iterate_types(t))
        printf(" %s", av_hwdevice_get_type_name(t));
    putchar('\n');
    char list[256];
    snprintf(list, sizeof list, "%s", required);
    for (char *name = strtok(list, ","); name; name = strtok(NULL, ","))
        if (av_hwdevice_find_type_by_name(name) == AV_HWDEVICE_TYPE_NONE)
            fail("FFmpeg has no %s hardware device", name);

    const char *codecs[] = {"h264", "hevc", "vp9", "av1"};
    for (size_t i = 0; i < sizeof codecs / sizeof *codecs; i++) {
        const AVCodec *codec = avcodec_find_decoder_by_name(codecs[i]);
        if (!codec) {
            fail("FFmpeg has no %s decoder", codecs[i]);
            continue;
        }
        printf("  %-5s hwaccels:", codecs[i]);
        const AVCodecHWConfig *cfg;
        for (int j = 0; (cfg = avcodec_get_hw_config(codec, j)); j++)
            if (cfg->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX)
                printf(" %s", av_hwdevice_get_type_name(cfg->device_type));
        putchar('\n');
    }
    if (!avcodec_find_decoder_by_name("libdav1d"))
        fail("FFmpeg has no libdav1d (AV1) decoder");
}

static char *property(mpv_handle *mpv, const char *name) {
    char *value = mpv_get_property_string(mpv, name);
    return value ? value : NULL;
}

static void print_property(mpv_handle *mpv, const char *name) {
    char *value = property(mpv, name);
    printf("%s: %s\n", name, value ? value : "(unavailable)");
    mpv_free(value);
}

static mpv_handle *start_mpv(const char *hwdec) {
    mpv_handle *mpv = mpv_create();
    if (!mpv) {
        fail("mpv_create failed");
        return NULL;
    }
    const char *options[][2] = {
        {"config", "no"}, {"terminal", "yes"}, {"msg-level", "all=warn"}, {"vo", "null"},
        {"ao", "null"}, {"untimed", "yes"}, {"keep-open", "yes"}, {"hwdec", hwdec},
    };
    for (size_t i = 0; i < sizeof options / sizeof *options; i++) {
        int rc = mpv_set_option_string(mpv, options[i][0], options[i][1]);
        if (rc < 0)
            fail("mpv option %s=%s: %s", options[i][0], options[i][1], mpv_error_string(rc));
    }
    int rc = mpv_initialize(mpv);
    if (rc < 0) {
        fail("mpv_initialize: %s", mpv_error_string(rc));
        mpv_terminate_destroy(mpv);
        return NULL;
    }
    return mpv;
}

// Plays <clip> to its end and checks at least <min_frames> frames were decoded.
static void play(const char *clip, const char *hwdec, int64_t min_frames) {
    printf("-- play %s with hwdec=%s\n", clip, hwdec);
    mpv_handle *mpv = start_mpv(hwdec);
    if (!mpv)
        return;
    mpv_observe_property(mpv, 0, "eof-reached", MPV_FORMAT_FLAG);
    const char *cmd[] = {"loadfile", clip, NULL};
    int rc = mpv_command(mpv, cmd);
    if (rc < 0)
        fail("loadfile %s: %s", clip, mpv_error_string(rc));
    for (int done = rc < 0; !done;) {
        mpv_event *ev = mpv_wait_event(mpv, 30);
        switch (ev->event_id) {
        case MPV_EVENT_NONE:
            fail("no event from mpv for 30 s while playing %s", clip);
            done = 1;
            break;
        case MPV_EVENT_END_FILE: {
            mpv_event_end_file *end = ev->data;
            if (end->reason == MPV_END_FILE_REASON_ERROR)
                fail("mpv could not play %s: %s", clip, mpv_error_string(end->error));
            done = 1;
            break;
        }
        case MPV_EVENT_PROPERTY_CHANGE: {
            mpv_event_property *p = ev->data;
            done = p->format == MPV_FORMAT_FLAG && *(int *)p->data;
            break;
        }
        case MPV_EVENT_SHUTDOWN:
            done = 1;
            break;
        default:
            break;
        }
    }
    print_property(mpv, "video-codec");
    print_property(mpv, "audio-codec-name");
    print_property(mpv, "video-params/pixelformat");
    print_property(mpv, "hwdec-current");
    int64_t frames = -1;
    mpv_get_property(mpv, "estimated-frame-number", MPV_FORMAT_INT64, &frames);
    printf("frames decoded: %lld\n", (long long)frames);
    if (frames < min_frames)
        fail("decoded %lld frames of %s with hwdec=%s, expected at least %lld", (long long)frames,
             clip, hwdec, (long long)min_frames);
    mpv_terminate_destroy(mpv);
}

#ifdef _WIN32
#define D3D11_WIDTH 640
#define D3D11_HEIGHT 360
#define D3D11_FRAMES 10

static void on_update(void *event) { SetEvent(event); }

// Ends the process if libmpv or the driver never returns, which the render loop's limit can't.
static DWORD WINAPI watchdog(void *done) {
    if (WaitForSingleObject(done, 60000) == WAIT_TIMEOUT) {
        puts("FAIL: the Direct3D 11 renderer hung");
        ExitProcess(1);
    }
    return 0;
}

static ID3D11Device *d3d11_device(ID3D11DeviceContext **context) {
    const D3D_DRIVER_TYPE types[] = {D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
    const char *names[] = {"hardware", "WARP"};
    HRESULT hr = E_FAIL;
    for (int i = 0; i < 2; i++) {
        ID3D11Device *device = NULL;
        hr = D3D11CreateDevice(NULL, types[i], NULL, D3D11_CREATE_DEVICE_BGRA_SUPPORT, NULL, 0,
                               D3D11_SDK_VERSION, &device, NULL, context);
        if (SUCCEEDED(hr)) {
            printf("Direct3D 11 device: %s\n", names[i]);
            return device;
        }
    }
    fail("no Direct3D 11 device, hardware or WARP (0x%08lx)", (unsigned long)hr);
    return NULL;
}

// Copies `target` back through `staging`. 1 when the picture isn't black, with its digest in
// `*digest`; 0 when it is; -1 when it can't be read.
static int read_picture(ID3D11DeviceContext *context, ID3D11Texture2D *target,
                        ID3D11Texture2D *staging, uint64_t *digest) {
    ID3D11DeviceContext_CopyResource(context, (ID3D11Resource *)staging, (ID3D11Resource *)target);
    D3D11_MAPPED_SUBRESOURCE map;
    if (FAILED(ID3D11DeviceContext_Map(context, (ID3D11Resource *)staging, 0, D3D11_MAP_READ, 0, &map)))
        return -1;
    uint64_t hash = 14695981039346656037u;
    size_t lit = 0;
    for (size_t y = 0; y < D3D11_HEIGHT; y++) {
        const uint8_t *pixel = (const uint8_t *)map.pData + y * map.RowPitch;
        for (size_t x = 0; x < D3D11_WIDTH; x++, pixel += 4) {
            lit += pixel[0] > 32 || pixel[1] > 32 || pixel[2] > 32;
            for (int c = 0; c < 3; c++)
                hash = (hash ^ pixel[c]) * 1099511628211u;
        }
    }
    ID3D11DeviceContext_Unmap(context, (ID3D11Resource *)staging, 0);
    *digest = hash;
    return lit > D3D11_WIDTH * D3D11_HEIGHT / 10;
}

// Renders on this thread until enough pictures have arrived and differ. With advanced control on,
// only render functions and asynchronous client functions may be called here (render.h).
static void render_frames(mpv_render_context *render, HANDLE update, ID3D11DeviceContext *context,
                          ID3D11Texture2D *target, ID3D11Texture2D *staging) {
    int pictures = 0, changed = 0;
    uint64_t first = 0;
    ULONGLONG deadline = GetTickCount64() + 30000;
    while ((pictures < D3D11_FRAMES || !changed) && GetTickCount64() < deadline) {
        WaitForSingleObject(update, 100);
        if (!(mpv_render_context_update(render) & MPV_RENDER_UPDATE_FRAME))
            continue;
        mpv_d3d11_fbo fbo = {.tex = target};
        mpv_render_param frame[] = {{MPV_RENDER_PARAM_D3D11_FBO, &fbo}, {0}};
        int rc = mpv_render_context_render(render, frame);
        if (rc < 0) {
            fail("mpv_render_context_render (Direct3D 11): %s", mpv_error_string(rc));
            return;
        }
        uint64_t digest = 0;
        int lit = read_picture(context, target, staging, &digest);
        if (lit < 0) {
            fail("could not read the Direct3D 11 picture back");
            return;
        }
        if (!lit)
            continue;
        if (!pictures++)
            first = digest;
        else if (digest != first)
            changed = 1;
    }
    printf("Direct3D 11 pictures rendered: %d\n", pictures);
    if (pictures < D3D11_FRAMES)
        fail("Direct3D 11 drew %d pictures that aren't black in 30 s, expected %d", pictures, D3D11_FRAMES);
    else if (!changed)
        fail("the Direct3D 11 picture never changed");
}

// The shipped libmpv's Direct3D 11 renderer, set up as mpv-surface uses it.
static void render_d3d11(const char *clip) {
    printf("-- play %s through the Direct3D 11 render API\n", clip);
    HANDLE update = CreateEventW(NULL, FALSE, FALSE, NULL);
    HANDLE done = CreateEventW(NULL, TRUE, FALSE, NULL);
    HANDLE guard = CreateThread(NULL, 0, watchdog, done, 0, NULL);
    ID3D11DeviceContext *context = NULL;
    ID3D11Texture2D *target = NULL, *staging = NULL;
    mpv_handle *mpv = NULL;
    mpv_render_context *render = NULL;

    ID3D11Device *device = d3d11_device(&context);
    if (!device)
        goto end;
    D3D11_TEXTURE2D_DESC desc = {
        .Width = D3D11_WIDTH, .Height = D3D11_HEIGHT, .MipLevels = 1, .ArraySize = 1,
        .Format = DXGI_FORMAT_B8G8R8A8_UNORM, .SampleDesc.Count = 1,
        .Usage = D3D11_USAGE_DEFAULT, .BindFlags = D3D11_BIND_RENDER_TARGET,
    };
    HRESULT hr = ID3D11Device_CreateTexture2D(device, &desc, NULL, &target);
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    if (SUCCEEDED(hr))
        hr = ID3D11Device_CreateTexture2D(device, &desc, NULL, &staging);
    if (FAILED(hr)) {
        fail("could not create the Direct3D 11 textures (0x%08lx)", (unsigned long)hr);
        goto end;
    }

    mpv = mpv_create();
    if (!mpv) {
        fail("mpv_create failed");
        goto end;
    }
    // The clip loops so that a slow first frame (shaders being compiled on WARP) can't outlast it.
    const char *options[][2] = {
        {"config", "no"}, {"terminal", "yes"}, {"msg-level", "all=warn"}, {"vo", "libmpv"},
        {"ao", "null"}, {"hwdec", "no"}, {"loop-file", "inf"},
    };
    for (size_t i = 0; i < sizeof options / sizeof *options; i++) {
        int rc = mpv_set_option_string(mpv, options[i][0], options[i][1]);
        if (rc < 0)
            fail("mpv option %s=%s: %s", options[i][0], options[i][1], mpv_error_string(rc));
    }
    int rc = mpv_initialize(mpv);
    if (rc < 0) {
        fail("mpv_initialize: %s", mpv_error_string(rc));
        goto end;
    }
    mpv_d3d11_init_params init = {.device = device};
    int advanced = 1;
    mpv_render_param params[] = {
        {MPV_RENDER_PARAM_API_TYPE, (void *)MPV_RENDER_API_TYPE_D3D11},
        {MPV_RENDER_PARAM_D3D11_INIT_PARAMS, &init},
        {MPV_RENDER_PARAM_ADVANCED_CONTROL, &advanced},
        {0},
    };
    rc = mpv_render_context_create(&render, mpv, params);
    if (rc < 0) {
        fail("mpv_render_context_create (Direct3D 11): %s", mpv_error_string(rc));
        goto end;
    }
    mpv_render_context_set_update_callback(render, on_update, update);
    const char *cmd[] = {"loadfile", clip, NULL};
    rc = mpv_command_async(mpv, 0, cmd);
    if (rc < 0) {
        fail("loadfile %s: %s", clip, mpv_error_string(rc));
        goto end;
    }
    render_frames(render, update, context, target, staging);
    hr = ID3D11Device_GetDeviceRemovedReason(device);
    if (FAILED(hr))
        fail("the Direct3D 11 device was removed (0x%08lx)", (unsigned long)hr);

end:
    // The render context goes before the handle.
    mpv_render_context_free(render);
    if (mpv)
        mpv_terminate_destroy(mpv);
    if (staging)
        ID3D11Texture2D_Release(staging);
    if (target)
        ID3D11Texture2D_Release(target);
    if (context)
        ID3D11DeviceContext_Release(context);
    if (device)
        ID3D11Device_Release(device);
    SetEvent(done);
    WaitForSingleObject(guard, INFINITE);
    CloseHandle(guard);
    CloseHandle(done);
    CloseHandle(update);
}
#endif

int main(int argc, char **argv) {
    if (argc != 4) {
        fprintf(stderr, "usage: %s <clip> <hwdevice,...> <min-frames>\n", argv[0]);
        return 2;
    }
    setvbuf(stdout, NULL, _IONBF, 0);
    unsigned long api = mpv_client_api_version();
    printf("mpv_client_api_version: %lu.%lu\n", api >> 16, api & 0xffff);
    if (api >> 16 != 2)
        fail("libmpv client API %lu.x, ghost-tv's bindings are for 2.x", api >> 16);

    mpv_handle *mpv = start_mpv("no");
    if (mpv) {
        print_property(mpv, "mpv-version");
        print_property(mpv, "ffmpeg-version");
        print_property(mpv, "libass-version");
        char *config = property(mpv, "mpv-configuration");
        printf("mpv-configuration: %s\n", config ? config : "(unavailable)");
        if (!config || !strstr(config, "-Dgpl=false"))
            fail("libmpv was not built with -Dgpl=false");
        mpv_free(config);
        char *ffmpeg = property(mpv, "ffmpeg-version");
        if (!ffmpeg || strcmp(ffmpeg, av_version_info()) != 0)
            fail("libmpv runs FFmpeg %s, but this program loaded %s: two FFmpeg builds are in use",
                 ffmpeg ? ffmpeg : "(unknown)", av_version_info());
        mpv_free(ffmpeg);
        mpv_terminate_destroy(mpv);
    }

    check_ffmpeg(argv[2]);
    int64_t min_frames = strtoll(argv[3], NULL, 10);
    play(argv[1], "no", min_frames);
    play(argv[1], "auto-safe", min_frames);
#ifdef _WIN32
    render_d3d11(argv[1]);
#endif

    printf(failures ? "smoke: %d check(s) failed\n" : "smoke: all checks passed\n", failures);
    return failures ? 1 : 0;
}
