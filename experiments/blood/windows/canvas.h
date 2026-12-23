// Static drawing for the demo, included by host.c only. The Blood thread paints a bitmap once and
// the window thread keeps it for repaints. Shapes are blended by hand: GDI does not antialias them.
#include <math.h>
#include <stdlib.h>

#define ART_COUNT 12
#define ART_WIDTH 448
#define ART_HEIGHT 252
#define ART_BYTES ((size_t)ART_WIDTH * ART_HEIGHT * 4)
// Also shows wherever a resize has outgrown the last painting.
#define BACKDROP 0x191724
#define CANVAS_LIMIT 16384
// Avatars stay narrower than this, so they never evict a cached thumbnail.
#define CACHE_MIN_WIDTH 96
// Bounds the memory one cached cover can take.
#define CACHE_MAX_SIDE 2048

enum { LAYER_ROOT, LAYER_HEADER, LAYER_POPUP, LAYERS };

typedef struct {
    HBITMAP bitmap;
    int width;
    int height;
} Surface;

// Owned by the Blood thread.
static struct {
    HDC dc;
    Surface surface;
    uint32_t *pixels;
    HGDIOBJ previous;
    int layer;
    int failed;
} canvas;
static uint32_t *art[ART_COUNT];
// Each cover as last resampled, so hover and focus repaints only copy it.
static struct {
    uint32_t *pixels;
    int width;
    int height;
} scaled[ART_COUNT];

// Owned by the window thread.
static Surface layers[LAYERS];

// Supplied by the host: whether the demo window is open, and the handoff to its thread.
static int canvas_ready(void);
static int canvas_post(int layer, const Surface *surface);

static int bounded(int value, int low, int high)
{
    return value < low ? low : value > high ? high : value;
}

static float unit(float value)
{
    return value < 0 ? 0 : value > 1 ? 1 : value;
}

// Pixels and colours are both 0xRRGGBB.
static uint32_t mix(uint32_t under, uint32_t over, float amount)
{
    uint32_t result = 0;
    for (int shift = 0; shift < 24; shift += 8) {
        float from = (float)((under >> shift) & 0xff);
        float to = (float)((over >> shift) & 0xff);
        result |= (uint32_t)(from + (to - from) * amount + 0.5f) << shift;
    }
    return result;
}

static void blend(int x, int y, uint32_t color, float amount)
{
    uint32_t *pixel = canvas.pixels + (size_t)y * canvas.surface.width + x;
    *pixel = amount >= 1 ? color : mix(*pixel, color, amount);
}

// The part of a box that is on the canvas.
static RECT on_canvas(int x, int y, int w, int h)
{
    return (RECT){
        bounded(x, 0, canvas.surface.width),
        bounded(y, 0, canvas.surface.height),
        bounded(x + w, 0, canvas.surface.width),
        bounded(y + h, 0, canvas.surface.height),
    };
}

// How much of the pixel at (px, py) lies inside a box with rounded corners.
static float coverage(int px, int py, int x, int y, int w, int h, int radius)
{
    float cx = (float)px + 0.5f;
    float cy = (float)py + 0.5f;
    float dx = fmaxf((float)(x + radius) - cx, cx - (float)(x + w - radius));
    float dy = fmaxf((float)(y + radius) - cy, cy - (float)(y + h - radius));
    if (dx <= 0 || dy <= 0)
        return 1;
    return unit((float)radius + 0.5f - sqrtf(dx * dx + dy * dy));
}

static void canvas_discard(void)
{
    if (canvas.surface.bitmap) {
        SelectObject(canvas.dc, canvas.previous);
        DeleteObject(canvas.surface.bitmap);
    }
    if (canvas.dc)
        DeleteDC(canvas.dc);
    memset(&canvas, 0, sizeof canvas);
}

void tv_rect(int32_t x, int32_t y, int32_t w, int32_t h, int32_t radius, int32_t rgb)
{
    if (!canvas.dc || w <= 0 || h <= 0)
        return;
    radius = bounded(radius, 0, (w < h ? w : h) / 2);
    RECT area = on_canvas(x, y, w, h);
    // Queued GDI text must land before the pixels are touched directly.
    GdiFlush();
    for (int py = area.top; py < area.bottom; py++)
        for (int px = area.left; px < area.right; px++)
            blend(px, py, (uint32_t)rgb & 0xffffff,
                  radius ? coverage(px, py, x, y, w, h, radius) : 1);
}

int32_t tv_paint_begin(int32_t layer, int32_t w, int32_t h)
{
    canvas_discard();
    if (!canvas_ready() || layer < 0 || layer >= LAYERS || w <= 0 || h <= 0 || w > CANVAS_LIMIT ||
        h > CANVAS_LIMIT) {
        fprintf(stderr, "blood bridge: cannot paint layer %d at %dx%d; open the demo first\n",
                (int)layer, (int)w, (int)h);
        return -1;
    }
    BITMAPINFO info = {.bmiHeader = {.biSize = sizeof(BITMAPINFOHEADER),
                                     .biWidth = w,
                                     .biHeight = -h,
                                     .biPlanes = 1,
                                     .biBitCount = 32,
                                     .biCompression = BI_RGB}};
    void *bits = NULL;
    canvas.dc = CreateCompatibleDC(NULL);
    HBITMAP bitmap =
        canvas.dc ? CreateDIBSection(canvas.dc, &info, DIB_RGB_COLORS, &bits, NULL, 0) : NULL;
    if (!bitmap) {
        fprintf(stderr, "blood bridge: cannot create a %dx%d drawing surface; free some memory\n",
                (int)w, (int)h);
        canvas_discard();
        return -1;
    }
    canvas.previous = SelectObject(canvas.dc, bitmap);
    canvas.surface = (Surface){bitmap, w, h};
    canvas.pixels = bits;
    canvas.layer = layer;
    SetBkMode(canvas.dc, TRANSPARENT);
    tv_rect(0, 0, w, h, 0, BACKDROP);
    return 0;
}

// A line with round ends.
void tv_line(int32_t x1, int32_t y1, int32_t x2, int32_t y2, int32_t thickness, int32_t rgb)
{
    if (!canvas.dc || thickness <= 0)
        return;
    RECT area = on_canvas((x1 < x2 ? x1 : x2) - thickness, (y1 < y2 ? y1 : y2) - thickness,
                          abs(x2 - x1) + 2 * thickness, abs(y2 - y1) + 2 * thickness);
    float along_x = (float)(x2 - x1);
    float along_y = (float)(y2 - y1);
    float length = along_x * along_x + along_y * along_y;
    GdiFlush();
    for (int py = area.top; py < area.bottom; py++) {
        for (int px = area.left; px < area.right; px++) {
            float from_x = (float)(px - x1) + 0.5f;
            float from_y = (float)(py - y1) + 0.5f;
            float at = length > 0 ? unit((from_x * along_x + from_y * along_y) / length) : 0;
            float dx = from_x - at * along_x;
            float dy = from_y - at * along_y;
            float amount = unit((float)thickness / 2 + 0.5f - sqrtf(dx * dx + dy * dy));
            if (amount > 0)
                blend(px, py, (uint32_t)rgb & 0xffffff, amount);
        }
    }
}

void tv_text(int32_t x, int32_t y, int32_t max_width, int32_t size, int32_t bold, int32_t rgb,
             const char *text)
{
    if (!canvas.dc || max_width <= 0 || size <= 0 || !text || !text[0])
        return;
    wchar_t wide[512];
    int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text, -1, wide,
                                     (int)(sizeof wide / sizeof wide[0]));
    HFONT font = CreateFontW(-size, 0, 0, 0, bold ? FW_SEMIBOLD : FW_NORMAL, FALSE, FALSE, FALSE,
                             DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
                             ANTIALIASED_QUALITY, DEFAULT_PITCH | FF_DONTCARE, L"Segoe UI");
    if (length > 0 && font) {
        HGDIOBJ previous = SelectObject(canvas.dc, font);
        SetTextColor(canvas.dc, RGB((rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff));
        // Twice the size leaves room for descenders.
        RECT box = {x, y, x + max_width, y + 2 * size};
        if (!DrawTextW(canvas.dc, wide, -1, &box, DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX))
            canvas.failed = 1;
        SelectObject(canvas.dc, previous);
    } else {
        fprintf(stderr, "blood bridge: cannot draw a label; check it is short, valid UTF-8\n");
        canvas.failed = 1;
    }
    if (font)
        DeleteObject(font);
}

// Tightly packed top-down BGRA, which reads as 0xAARRGGBB words.
static const uint32_t *load_art(int index)
{
    if (index < 0 || index >= ART_COUNT) {
        fprintf(stderr, "blood bridge: there is no artwork %d\n", index);
        return NULL;
    }
    if (art[index])
        return art[index];
    char path[32];
    snprintf(path, sizeof path, "offline/cover-%d.bgra", index);
    FILE *file = fopen(path, "rb");
    uint32_t *pixels = file ? malloc(ART_BYTES) : NULL;
    if (pixels && (fread(pixels, 1, ART_BYTES, file) != ART_BYTES || fgetc(file) != EOF)) {
        free(pixels);
        pixels = NULL;
    }
    if (file)
        fclose(file);
    if (!pixels)
        fprintf(stderr, "blood bridge: cannot read %s; prepare the demo media again\n", path);
    art[index] = pixels;
    return pixels;
}

static uint32_t sample(const uint32_t *image, float u, float v)
{
    u = fminf(fmaxf(u, 0), ART_WIDTH - 1);
    v = fminf(fmaxf(v, 0), ART_HEIGHT - 1);
    int left = (int)u;
    int top = (int)v;
    int right = bounded(left + 1, 0, ART_WIDTH - 1);
    const uint32_t *upper = image + (size_t)top * ART_WIDTH;
    const uint32_t *lower = image + (size_t)bounded(top + 1, 0, ART_HEIGHT - 1) * ART_WIDTH;
    float x = u - (float)left;
    return mix(mix(upper[left], upper[right], x), mix(lower[left], lower[right], x),
               v - (float)top);
}

// How a cover maps onto a box: its longer side is cropped equally.
typedef struct {
    float step;
    float start_x;
    float start_y;
    int taps;
} Crop;

static Crop crop_art(int w, int h)
{
    float step = fminf((float)ART_WIDTH / (float)w, (float)ART_HEIGHT / (float)h);
    // Several samples per pixel keep small thumbnails from shimmering.
    return (Crop){step, ((float)ART_WIDTH - step * (float)w) / 2,
                  ((float)ART_HEIGHT - step * (float)h) / 2, bounded((int)ceilf(step), 1, 4)};
}

// The colour of the box's pixel in this column and row.
static uint32_t resample(const uint32_t *image, const Crop *crop, int column, int row)
{
    unsigned red = 0, green = 0, blue = 0;
    for (int j = 0; j < crop->taps; j++) {
        for (int i = 0; i < crop->taps; i++) {
            float across = (float)column + ((float)i + 0.5f) / (float)crop->taps;
            float down = (float)row + ((float)j + 0.5f) / (float)crop->taps;
            uint32_t color = sample(image, crop->start_x + across * crop->step - 0.5f,
                                    crop->start_y + down * crop->step - 0.5f);
            red += (color >> 16) & 0xff;
            green += (color >> 8) & 0xff;
            blue += color & 0xff;
        }
    }
    unsigned count = (unsigned)(crop->taps * crop->taps);
    return (red / count) << 16 | (green / count) << 8 | (blue / count);
}

// The whole cover at w by h, or NULL when this size is not cached.
static const uint32_t *cached_art(int index, const uint32_t *image, const Crop *crop, int w, int h)
{
    if (w < CACHE_MIN_WIDTH || w > CACHE_MAX_SIDE || h > CACHE_MAX_SIDE)
        return NULL;
    if (scaled[index].pixels && scaled[index].width == w && scaled[index].height == h)
        return scaled[index].pixels;
    free(scaled[index].pixels);
    uint32_t *pixels = malloc((size_t)w * h * sizeof *pixels);
    scaled[index].pixels = pixels;
    scaled[index].width = w;
    scaled[index].height = h;
    if (!pixels)
        return NULL;
    for (int row = 0; row < h; row++)
        for (int column = 0; column < w; column++)
            pixels[(size_t)row * w + column] = resample(image, crop, column, row);
    return pixels;
}

// Fills the box with the artwork.
void tv_art(int32_t index, int32_t x, int32_t y, int32_t w, int32_t h, int32_t radius)
{
    if (!canvas.dc || w <= 0 || h <= 0)
        return;
    const uint32_t *image = load_art(index);
    if (!image) {
        canvas.failed = 1;
        return;
    }
    radius = bounded(radius, 0, (w < h ? w : h) / 2);
    Crop crop = crop_art(w, h);
    const uint32_t *ready = cached_art(index, image, &crop, w, h);
    RECT area = on_canvas(x, y, w, h);
    GdiFlush();
    for (int py = area.top; py < area.bottom; py++) {
        for (int px = area.left; px < area.right; px++) {
            uint32_t color = ready ? ready[(size_t)(py - y) * w + (px - x)]
                                   : resample(image, &crop, px - x, py - y);
            blend(px, py, color, radius ? coverage(px, py, x, y, w, h, radius) : 1);
        }
    }
}

int32_t tv_paint_end(void)
{
    if (!canvas.dc)
        return -1;
    GdiFlush();
    // A bitmap must leave this thread's DC before the window thread can use it.
    SelectObject(canvas.dc, canvas.previous);
    DeleteDC(canvas.dc);
    Surface surface = canvas.surface;
    int layer = canvas.layer;
    int failed = canvas.failed;
    memset(&canvas, 0, sizeof canvas);
    if (failed || !canvas_post(layer, &surface)) {
        DeleteObject(surface.bitmap);
        return -1;
    }
    return 0;
}

// Window thread: takes ownership of a finished painting.
static void canvas_keep(int layer, const Surface *surface)
{
    if (layers[layer].bitmap)
        DeleteObject(layers[layer].bitmap);
    layers[layer] = *surface;
}

// Window thread: copies the cached painting into whatever part of the window needs it.
static void canvas_present(HWND hwnd, int layer)
{
    PAINTSTRUCT paint;
    HDC dc = BeginPaint(hwnd, &paint);
    if (!dc)
        return;
    Surface surface = layers[layer];
    HDC source = surface.bitmap ? CreateCompatibleDC(dc) : NULL;
    if (source) {
        HGDIOBJ previous = SelectObject(source, surface.bitmap);
        if (BitBlt(dc, 0, 0, surface.width, surface.height, source, 0, 0, SRCCOPY))
            ExcludeClipRect(dc, 0, 0, surface.width, surface.height);
        SelectObject(source, previous);
        DeleteDC(source);
    }
    SetDCBrushColor(dc, RGB(BACKDROP >> 16, (BACKDROP >> 8) & 0xff, BACKDROP & 0xff));
    FillRect(dc, &paint.rcPaint, (HBRUSH)GetStockObject(DC_BRUSH));
    EndPaint(hwnd, &paint);
}

// Call once the window thread has stopped.
static void canvas_close(void)
{
    canvas_discard();
    for (int i = 0; i < LAYERS; i++) {
        if (layers[i].bitmap)
            DeleteObject(layers[i].bitmap);
        layers[i] = (Surface){0};
    }
    for (int i = 0; i < ART_COUNT; i++) {
        free(art[i]);
        art[i] = NULL;
        free(scaled[i].pixels);
        scaled[i].pixels = NULL;
    }
}
