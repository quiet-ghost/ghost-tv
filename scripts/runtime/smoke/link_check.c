// Links against libmpv the way ghost-tv's Rust code does on Windows (#[link(name = "mpv")] on the
// MSVC target: mpv.lib, libmpv-2.dll at run time) and starts it. The Windows smoke job builds this
// with MSVC's cl.exe (.github/workflows/runtime.yml).
#include <stdio.h>

#include <mpv/client.h>

int main(void) {
    unsigned long api = mpv_client_api_version();
    mpv_handle *mpv = mpv_create();
    if (!mpv || mpv_initialize(mpv) < 0) {
        printf("link_check: libmpv %lu.%lu loaded but did not start\n", api >> 16, api & 0xffff);
        return 1;
    }
    char *version = mpv_get_property_string(mpv, "mpv-version");
    printf("link_check: MSVC-linked program runs %s (client API %lu.%lu)\n", version ? version : "?",
           api >> 16, api & 0xffff);
    mpv_free(version);
    mpv_terminate_destroy(mpv);
    return 0;
}
