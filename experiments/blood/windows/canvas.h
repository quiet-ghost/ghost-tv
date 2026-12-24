// Static drawing for the demo, included by host.c only. The Blood thread paints a bitmap once and
// the window thread keeps it for repaints, scrimmed behind a dialog. Shapes are blended by hand:
// GDI does not antialias them.
#include <math.h>
#include <stdlib.h>
#include <usp10.h>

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
// GDI draws no more than this in one call, far past any label's width.
#define TEXT_UNITS 8192
// Room for a full editor field with a whole composition inside it.
#define FIELD_BYTES 16384
// A fade takes at most this many repaints of the whole window.
#define VEIL_LEVELS 16
// The black in a full scrim, out of 256: 55%.
#define VEIL_DARKEST 141

// A patch is not a layer of its own: it lands on the window's painting.
enum { LAYER_ROOT, LAYER_HEADER, LAYER_POPUP, LAYERS, LAYER_PATCH = LAYERS };

typedef struct {
    HBITMAP bitmap;
    // Owned by the bitmap, top row first.
    uint32_t *pixels;
    int width;
    int height;
} Surface;

// A finished painting on its way to the window thread.
typedef struct {
    Surface surface;
    int layer;
    // Where a patch lands in the window.
    int x;
    int y;
} Painting;

// Owned by the Blood thread.
static struct {
    HDC dc;
    Surface surface;
    HGDIOBJ previous;
    int layer;
    int x;
    int y;
    int failed;
} canvas;
static uint32_t *art[ART_COUNT];
// Each cover as last resampled, so hover and focus repaints only copy it.
static struct {
    uint32_t *pixels;
    int width;
    int height;
} scaled[ART_COUNT];

// A place the caret can go: its byte offset, and its distance from the start of the text.
typedef struct {
    int byte;
    int x;
} CaretStop;

// The field as last painted, so that hit testing needs no native objects.
static struct {
    CaretStop *stops;
    int count;
    int client_x;
    int scroll;
} canvas_field;

// Owned by the window thread.
static Surface layers[LAYERS];
// The scrimmed copy of the window's painting, kept only while it is dimmed.
static Surface veil;
static int veil_level;

// Supplied by the host: whether the demo window is open, and the handoff to its thread.
static int canvas_ready(void);
static int canvas_post(const Painting *painting);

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
    uint32_t *pixel = canvas.surface.pixels + (size_t)y * canvas.surface.width + x;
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

static int paintable(int w, int h)
{
    return w > 0 && h > 0 && w <= CANVAS_LIMIT && h <= CANVAS_LIMIT;
}

// A top-down 32-bit bitmap whose pixels can be touched directly; empty on failure.
static Surface surface_create(int w, int h)
{
    BITMAPINFO info = {.bmiHeader = {.biSize = sizeof(BITMAPINFOHEADER),
                                     .biWidth = w,
                                     .biHeight = -h,
                                     .biPlanes = 1,
                                     .biBitCount = 32,
                                     .biCompression = BI_RGB}};
    void *bits = NULL;
    HBITMAP bitmap = CreateDIBSection(NULL, &info, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!bitmap) {
        fprintf(stderr, "blood bridge: cannot create a %dx%d drawing surface; free some memory\n",
                w, h);
        return (Surface){0};
    }
    return (Surface){bitmap, bits, w, h};
}

static int canvas_open(int layer, int w, int h)
{
    canvas.dc = CreateCompatibleDC(NULL);
    Surface surface = canvas.dc ? surface_create(w, h) : (Surface){0};
    if (!surface.bitmap) {
        canvas_discard();
        return -1;
    }
    canvas.previous = SelectObject(canvas.dc, surface.bitmap);
    canvas.surface = surface;
    canvas.layer = layer;
    SetBkMode(canvas.dc, TRANSPARENT);
    tv_rect(0, 0, w, h, 0, BACKDROP);
    return 0;
}

int32_t tv_paint_begin(int32_t layer, int32_t w, int32_t h)
{
    canvas_discard();
    if (!canvas_ready() || layer < 0 || layer >= LAYERS || !paintable(w, h)) {
        fprintf(stderr, "blood bridge: cannot paint layer %d at %dx%d; open the demo first\n",
                (int)layer, (int)w, (int)h);
        return -1;
    }
    return canvas_open(layer, w, h);
}

// Draws in local coordinates; tv_paint_end copies the result to (x, y) on the window's painting.
int32_t tv_patch(int32_t x, int32_t y, int32_t w, int32_t h)
{
    canvas_discard();
    if (!canvas_ready() || x < 0 || y < 0 || x > CANVAS_LIMIT || y > CANVAS_LIMIT ||
        !paintable(w, h)) {
        fprintf(stderr, "blood bridge: cannot repaint %dx%d at %d,%d; open the demo first\n",
                (int)w, (int)h, (int)x, (int)y);
        return -1;
    }
    if (canvas_open(LAYER_PATCH, w, h) != 0)
        return -1;
    canvas.x = x;
    canvas.y = y;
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

static HFONT canvas_font(int size, int weight)
{
    return CreateFontW(-size, 0, 0, 0, weight, FALSE, FALSE, FALSE, DEFAULT_CHARSET,
                       OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY,
                       DEFAULT_PITCH | FF_DONTCARE, L"Segoe UI");
}

static void canvas_ink(int32_t rgb)
{
    SetTextColor(canvas.dc, RGB((rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff));
}

// Allocated UTF-16 for `bytes` of UTF-8 (-1 includes the terminator); NULL if invalid or too big.
static wchar_t *canvas_wide(const char *text, int bytes, int *units)
{
    *units = 0;
    int needed = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text, bytes, NULL, 0);
    wchar_t *wide = needed > 0 ? malloc((size_t)needed * sizeof *wide) : NULL;
    if (wide &&
        MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text, bytes, wide, needed) != needed) {
        free(wide);
        wide = NULL;
    }
    if (wide)
        *units = needed;
    return wide;
}

// The units of a label that one GDI call takes, never half of a surrogate pair.
static int canvas_length(const wchar_t *wide, int units)
{
    int length = units - 1;
    if (length <= TEXT_UNITS)
        return length;
    return IS_HIGH_SURROGATE(wide[TEXT_UNITS - 1]) ? TEXT_UNITS - 1 : TEXT_UNITS;
}

// 100..900 as given, with 0 and 1 meaning regular and semibold; 0 for anything else.
static int canvas_weight(int weight)
{
    if (weight == 0)
        return FW_NORMAL;
    if (weight == 1)
        return FW_SEMIBOLD;
    return weight >= 100 && weight <= 900 ? weight : 0;
}

// A label ready to be measured as tv_text draws it, with or without a painting in progress.
typedef struct {
    HDC dc;
    HFONT font;
    HGDIOBJ previous;
    wchar_t *wide;
    int length;
} Measure;

static void measure_close(Measure *measure)
{
    if (measure->previous)
        SelectObject(measure->dc, measure->previous);
    if (measure->font)
        DeleteObject(measure->font);
    if (measure->dc)
        DeleteDC(measure->dc);
    free(measure->wide);
    *measure = (Measure){0};
}

static int measure_open(Measure *measure, int size, int weight, const char *text)
{
    *measure = (Measure){0};
    int face = canvas_weight(weight);
    if (size > 0 && size <= CANVAS_LIMIT && face && text) {
        int units = 0;
        measure->wide = canvas_wide(text, -1, &units);
        measure->dc = measure->wide ? CreateCompatibleDC(NULL) : NULL;
        measure->font = measure->dc ? canvas_font(size, face) : NULL;
        measure->previous = measure->font ? SelectObject(measure->dc, measure->font) : NULL;
        if (measure->previous) {
            measure->length = canvas_length(measure->wide, units);
            return 1;
        }
    }
    measure_close(measure);
    fprintf(stderr, "blood bridge: cannot measure a label; check its size, weight and UTF-8\n");
    return 0;
}

// The width DrawText gives the first `length` units, or -1.
static int canvas_measure(HDC dc, const wchar_t *wide, int length)
{
    if (length <= 0)
        return 0;
    RECT box = {0};
    if (!DrawTextW(dc, wide, length, &box, DT_SINGLELINE | DT_NOPREFIX | DT_CALCRECT))
        return -1;
    return box.right - box.left;
}

static int canvas_blank(wchar_t unit)
{
    return unit == L' ' || unit == L'\t' || unit == L'\r';
}

// Whether a line ending before `end` fits; the blanks left hanging by a break take no room.
static int canvas_fits(HDC dc, const wchar_t *wide, int end, int width)
{
    while (end > 0 && canvas_blank(wide[end - 1]))
        end--;
    int measured = canvas_measure(dc, wide, end);
    return measured >= 0 && measured <= width;
}

// The units the first line takes, including the blanks or newline that end it; -1 on failure.
static int canvas_first_line(HDC dc, const wchar_t *wide, int length, int width)
{
    int stop = 0;
    while (stop < length && wide[stop] != L'\n')
        stop++;
    if (canvas_fits(dc, wide, stop, width))
        return stop < length ? stop + 1 : stop;

    int fit = 0;
    SIZE extent;
    if (!GetTextExtentExPointW(dc, wide, stop, width, &fit, NULL, &extent))
        return -1;
    fit = bounded(fit, 0, stop);
    SCRIPT_CONTROL control = {0};
    SCRIPT_STATE state = {0};
    SCRIPT_STRING_ANALYSIS analysis = NULL;
    if (FAILED(ScriptStringAnalyse(dc, wide, stop, stop + stop / 2 + 16, -1,
                                   SSA_GLYPHS | SSA_FALLBACK | SSA_LINK | SSA_BREAK, 0, &control,
                                   &state, NULL, NULL, NULL, &analysis)))
        return -1;
    const SCRIPT_LOGATTR *attributes = ScriptString_pLogAttr(analysis);
    int line = attributes ? 0 : -1;

    int reach = fit;
    while (reach < stop && canvas_blank(wide[reach]))
        reach++;
    // The last word break that fits, else the last whole character of a word too long for a line.
    for (int words = 1; words >= 0 && line == 0; words--) {
        for (int at = bounded(words ? reach : fit, 0, stop - 1); at > 0; at--) {
            if (!attributes[at].fCharStop || IS_LOW_SURROGATE(wide[at]))
                continue;
            if (words && (canvas_blank(wide[at]) ||
                          (!attributes[at].fSoftBreak && !canvas_blank(wide[at - 1]))))
                continue;
            if (canvas_fits(dc, wide, at, width)) {
                line = at;
                break;
            }
        }
    }
    ScriptStringFree(&analysis);
    return line;
}

int32_t tv_text_width(int32_t size, int32_t weight, const char *text)
{
    Measure measure;
    if (!measure_open(&measure, size, weight, text))
        return -1;
    int width = canvas_measure(measure.dc, measure.wide, measure.length);
    measure_close(&measure);
    return width;
}

int32_t tv_text_fit(int32_t width, int32_t size, int32_t weight, const char *text)
{
    Measure measure;
    if (width <= 0 || !measure_open(&measure, size, weight, text))
        return -1;
    int bytes = 0;
    if (measure.length) {
        int units = canvas_first_line(measure.dc, measure.wide, measure.length, width);
        if (units > 0) {
            bytes = WideCharToMultiByte(CP_UTF8, 0, measure.wide, units, NULL, 0, NULL, NULL);
            if (bytes <= 0)
                bytes = -1;
        } else {
            bytes = units;
        }
    }
    measure_close(&measure);
    return bytes;
}

void tv_text(int32_t x, int32_t y, int32_t max_width, int32_t size, int32_t weight, int32_t rgb,
             const char *text)
{
    if (!canvas.dc || max_width <= 0 || size <= 0 || !text || !text[0])
        return;
    int units = 0;
    wchar_t *wide = canvas_wide(text, -1, &units);
    int face = canvas_weight(weight);
    HFONT font = face ? canvas_font(size, face) : NULL;
    if (wide && font) {
        int length = canvas_length(wide, units);
        HGDIOBJ previous = SelectObject(canvas.dc, font);
        canvas_ink(rgb);
        // Twice the size leaves room for descenders.
        RECT box = {x, y, x + max_width, y + 2 * size};
        if (!DrawTextW(canvas.dc, wide, length, &box,
                       DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX))
            canvas.failed = 1;
        SelectObject(canvas.dc, previous);
    } else {
        fprintf(stderr, "blood bridge: cannot draw a label; check its weight and UTF-8\n");
        canvas.failed = 1;
    }
    if (font)
        DeleteObject(font);
    free(wide);
}

static void field_forget(void)
{
    free(canvas_field.stops);
    canvas_field.stops = NULL;
    canvas_field.count = 0;
}

// The UTF-16 index of a byte offset in valid UTF-8; an offset inside a character rounds down.
static int field_unit(const char *text, int bytes, int byte)
{
    byte = bounded(byte, 0, bytes);
    while (byte > 0 && byte < bytes && (text[byte] & 0xc0) == 0x80)
        byte--;
    int units = 0;
    for (int i = 0; i < byte; i++) {
        unsigned char c = (unsigned char)text[i];
        if ((c & 0xc0) != 0x80)
            units += c >= 0xf0 ? 2 : 1;
    }
    return units;
}

// The logical caret position before `unit`; right-to-left runs do not advance it visually.
static int field_caret(SCRIPT_STRING_ANALYSIS analysis, int unit, int units)
{
    int x = 0;
    int past = unit >= units;
    if (!analysis || FAILED(ScriptStringCPtoX(analysis, past ? units - 1 : unit, past, &x)))
        return 0;
    return x;
}

// Fills under each character in [from, to), so split bidirectional ranges stay split.
static void field_mark(SCRIPT_STRING_ANALYSIS analysis, int from, int to, int origin, int left,
                       int right, int y, int h, int32_t rgb)
{
    for (int unit = from; analysis && unit < to; unit++) {
        int leading = 0;
        int trailing = 0;
        if (FAILED(ScriptStringCPtoX(analysis, unit, FALSE, &leading)) ||
            FAILED(ScriptStringCPtoX(analysis, unit, TRUE, &trailing)))
            continue;
        int low = bounded(origin + (leading < trailing ? leading : trailing), left, right);
        int high = bounded(origin + (leading < trailing ? trailing : leading), left, right);
        tv_rect(low, y, high - low, h, 0, rgb);
    }
}

void tv_field(int32_t x, int32_t y, int32_t width, int32_t size, int32_t ink, int32_t accent,
              int32_t selection, const char *text, int32_t caret, int32_t anchor,
              int32_t pre_start, int32_t pre_end, int32_t client_x, int32_t client_y)
{
    if (!canvas.dc)
        return;
    field_forget();
    if (width <= 0 || size <= 0 || !text)
        return;
    size_t length = strlen(text);
    int bytes = length <= FIELD_BYTES ? (int)length : 0;
    int units = 0;
    wchar_t *wide = bytes ? canvas_wide(text, bytes, &units) : NULL;
    CaretStop *stops = malloc(((size_t)bytes + 1) * sizeof *stops);
    HFONT font = canvas_font(size, FW_NORMAL);
    HGDIOBJ previous = font ? SelectObject(canvas.dc, font) : NULL;
    TEXTMETRICW metrics = {0};
    int ready = length <= FIELD_BYTES && (!bytes || wide) && stops && font &&
                GetTextMetricsW(canvas.dc, &metrics);

    SCRIPT_STRING_ANALYSIS analysis = NULL;
    const SIZE *extent = NULL;
    const SCRIPT_LOGATTR *attributes = NULL;
    if (ready && units) {
        // Passing both, even zeroed, turns on the bidirectional algorithm.
        SCRIPT_CONTROL control = {0};
        SCRIPT_STATE state = {0};
        if (SUCCEEDED(ScriptStringAnalyse(
                canvas.dc, wide, units, units + units / 2 + 16, -1,
                SSA_GLYPHS | SSA_FALLBACK | SSA_LINK | SSA_BREAK, 0, &control, &state, NULL, NULL,
                NULL, &analysis))) {
            extent = ScriptString_pSize(analysis);
            attributes = ScriptString_pLogAttr(analysis);
        }
        ready = extent && attributes;
    }

    if (ready) {
        int thin = bounded((size + 4) / 8, 1, size);
        int room = width > thin ? width - thin : 0;
        int caret_unit = field_unit(text, bytes, caret);
        int at = field_caret(analysis, caret_unit, units);
        int total = extent ? extent->cx : 0;
        // Scrolls only as far as the caret needs, and never past the end of the text.
        int scroll = bounded(canvas_field.scroll, at - room, at);
        scroll = bounded(scroll, 0, total > room ? total - room : 0);
        int origin = x - scroll;
        int right = x + width;
        int pad = size / 8;

        int anchor_unit = field_unit(text, bytes, anchor);
        field_mark(analysis, caret_unit < anchor_unit ? caret_unit : anchor_unit,
                   caret_unit < anchor_unit ? anchor_unit : caret_unit, origin, x, right, y - pad,
                   metrics.tmHeight + pad, selection);
        if (analysis) {
            canvas_ink(ink);
            RECT clip = {x, y - pad, right, y + 2 * size};
            if (FAILED(ScriptStringOut(analysis, origin, y, ETO_CLIPPED, &clip, 0, 0, FALSE)))
                canvas.failed = 1;
        }
        field_mark(analysis, field_unit(text, bytes, pre_start), field_unit(text, bytes, pre_end),
                   origin, x, right, y + metrics.tmAscent + bounded(size / 8, 1, size),
                   bounded(size / 14, 1, size), accent);
        int visible = bounded(at - scroll, 0, room);
        tv_rect(x + visible, y, thin, size + size / 4, 0, accent);

        int count = 0;
        int unit = 0;
        for (int byte = 0; byte <= bytes; byte++) {
            unsigned char c = (unsigned char)text[byte];
            if ((c & 0xc0) == 0x80)
                continue;
            if (byte == 0 || byte == bytes || attributes[unit].fCharStop)
                stops[count++] = (CaretStop){byte, field_caret(analysis, unit, units)};
            unit += c >= 0xf0 ? 2 : 1;
        }
        canvas_field.stops = stops;
        canvas_field.count = count;
        canvas_field.client_x = client_x;
        canvas_field.scroll = scroll;
        stops = NULL;
        tv_ime_spot(client_x + visible, client_y + size + 4);
    } else {
        fprintf(stderr, "blood bridge: cannot draw the text field; check free memory and fonts\n");
        canvas.failed = 1;
    }

    if (analysis)
        ScriptStringFree(&analysis);
    if (font) {
        SelectObject(canvas.dc, previous);
        DeleteObject(font);
    }
    free(stops);
    free(wide);
}

int32_t tv_field_hit(int32_t client_x)
{
    if (!canvas_field.count)
        return -1;
    long long target = (long long)client_x - canvas_field.client_x + canvas_field.scroll;
    CaretStop best = canvas_field.stops[0];
    for (int i = 1; i < canvas_field.count; i++)
        if (llabs(canvas_field.stops[i].x - target) < llabs(best.x - target))
            best = canvas_field.stops[i];
    return best.byte;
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

void tv_dim(void)
{
    if (!canvas.dc || canvas.layer != LAYER_ROOT)
        return;
    GdiFlush();
    size_t count = (size_t)canvas.surface.width * (size_t)canvas.surface.height;
    for (size_t i = 0; i < count; i++)
        canvas.surface.pixels[i] = mix(canvas.surface.pixels[i], 0, 0.55f);
}

int32_t tv_paint_end(void)
{
    if (!canvas.dc)
        return -1;
    GdiFlush();
    // A bitmap must leave this thread's DC before the window thread can use it.
    SelectObject(canvas.dc, canvas.previous);
    DeleteDC(canvas.dc);
    Painting painting = {canvas.surface, canvas.layer, canvas.x, canvas.y};
    int failed = canvas.failed;
    memset(&canvas, 0, sizeof canvas);
    int posted = !failed && canvas_post(&painting);
    // A patch was only copied; any other painting now belongs to the window thread.
    if (!posted || painting.layer == LAYER_PATCH)
        DeleteObject(painting.surface.bitmap);
    return posted ? 0 : -1;
}

// Darkens a box of the window's painting into its scrimmed copy. Whole numbers keep a fade smooth
// on a large window.
static void veil_fill(RECT area)
{
    uint32_t keep = 256 - (uint32_t)(veil_level * VEIL_DARKEST + VEIL_LEVELS / 2) / VEIL_LEVELS;
    for (int py = area.top; py < area.bottom; py++) {
        size_t row = (size_t)py * veil.width;
        for (int px = area.left; px < area.right; px++) {
            uint32_t color = layers[LAYER_ROOT].pixels[row + px];
            uint32_t red_blue = (((color & 0xff00ff) * keep + 0x800080) >> 8) & 0xff00ff;
            uint32_t green = (((color & 0x00ff00) * keep + 0x008000) >> 8) & 0x00ff00;
            veil.pixels[row + px] = red_blue | green;
        }
    }
}

static void veil_drop(void)
{
    if (veil.bitmap)
        DeleteObject(veil.bitmap);
    veil = (Surface){0};
}

// Window thread: brings the scrimmed copy up to date with the whole painting.
static void veil_refresh(void)
{
    const Surface *root = &layers[LAYER_ROOT];
    if (!veil_level || !root->bitmap) {
        veil_drop();
        return;
    }
    if (veil.width != root->width || veil.height != root->height) {
        veil_drop();
        // Without it the window stays readable, only undimmed.
        veil = surface_create(root->width, root->height);
        if (!veil.bitmap)
            return;
    }
    GdiFlush();
    veil_fill((RECT){0, 0, veil.width, veil.height});
}

// Window thread: sets the scrim from 0 to 1000 and says whether the window needs repainting.
static int canvas_shade(int shade)
{
    int level = (bounded(shade, 0, 1000) * VEIL_LEVELS + 500) / 1000;
    if (level == veil_level)
        return 0;
    veil_level = level;
    veil_refresh();
    return 1;
}

// Window thread: takes ownership of a finished painting.
static void canvas_keep(int layer, const Surface *surface)
{
    if (layers[layer].bitmap)
        DeleteObject(layers[layer].bitmap);
    layers[layer] = *surface;
    if (layer == LAYER_ROOT)
        veil_refresh();
}

// Window thread: copies a patch into the window's painting. `changed` receives the box to repaint.
static int canvas_patch(const Painting *patch, RECT *changed)
{
    const Surface *root = &layers[LAYER_ROOT];
    if (!root->bitmap) {
        fprintf(stderr, "blood bridge: nothing to repaint part of; paint the window first\n");
        return 0;
    }
    RECT area = {
        bounded(patch->x, 0, root->width),
        bounded(patch->y, 0, root->height),
        bounded(patch->x + patch->surface.width, 0, root->width),
        bounded(patch->y + patch->surface.height, 0, root->height),
    };
    GdiFlush();
    for (int py = area.top; py < area.bottom; py++)
        memcpy(root->pixels + (size_t)py * root->width + area.left,
               patch->surface.pixels + (size_t)(py - patch->y) * patch->surface.width,
               (size_t)(area.right - area.left) * sizeof *root->pixels);
    if (veil.bitmap)
        veil_fill(area);
    *changed = area;
    return 1;
}

// Window thread: copies the cached painting into whatever part of the window needs it.
static void canvas_present(HWND hwnd, int layer)
{
    PAINTSTRUCT paint;
    HDC dc = BeginPaint(hwnd, &paint);
    if (!dc)
        return;
    Surface surface = layer == LAYER_ROOT && veil.bitmap ? veil : layers[layer];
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
    field_forget();
    canvas_field.scroll = 0;
    for (int i = 0; i < LAYERS; i++) {
        if (layers[i].bitmap)
            DeleteObject(layers[i].bitmap);
        layers[i] = (Surface){0};
    }
    veil_drop();
    veil_level = 0;
    for (int i = 0; i < ART_COUNT; i++) {
        free(art[i]);
        art[i] = NULL;
        free(scaled[i].pixels);
        scaled[i].pixels = NULL;
    }
}
