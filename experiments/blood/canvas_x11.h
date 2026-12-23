// The demo's static drawing: each layer is painted once into a pixmap that the X server keeps as
// a window's background, so damage and moves need no redraw. Included by bridge.c only, which
// owns `display`, `window` and `frame`.
#ifndef TV_CANVAS_X11_H
#define TV_CANVAS_X11_H

#include <cairo/cairo-xlib.h>

#define LAYERS 3
#define POPUP_LAYER 2
#define LARGEST_SIDE 16384
#define POSTERS 12
#define POSTER_WIDTH 448
#define POSTER_HEIGHT 252
#define QUARTER_TURN 1.57079632679489661923

// Layer 0 is the player window, layer 1 the frame that carries the mini player's header, and layer
// 2 the popup, whose window may not exist while it is painted.
static Pixmap backing[LAYERS];
static cairo_surface_t *posters[POSTERS];
// The paint in progress.
static Pixmap draft;
static cairo_t *pen;
static int32_t draft_layer;
static int draft_incomplete;

static void paint_discard(void)
{
    if (pen) {
        cairo_destroy(pen);
        pen = NULL;
    }
    if (draft) {
        XFreePixmap(display, draft);
        draft = None;
    }
}

static void canvas_close(void)
{
    paint_discard();
    for (int i = 0; i < LAYERS; i++) {
        if (backing[i]) {
            XFreePixmap(display, backing[i]);
            backing[i] = None;
        }
    }
    for (int i = 0; i < POSTERS; i++) {
        if (posters[i]) {
            cairo_surface_destroy(posters[i]);
            posters[i] = NULL;
        }
    }
}

static void paint_colour(int32_t rgb)
{
    cairo_set_source_rgb(pen, (rgb >> 16 & 0xff) / 255.0, (rgb >> 8 & 0xff) / 255.0,
                         (rgb & 0xff) / 255.0);
}

static void rounded_path(double x, double y, double w, double h, double radius)
{
    double limit = (w < h ? w : h) / 2;
    if (radius > limit)
        radius = limit;
    cairo_new_path(pen);
    if (radius <= 0) {
        cairo_rectangle(pen, x, y, w, h);
        return;
    }
    cairo_arc(pen, x + w - radius, y + radius, radius, -QUARTER_TURN, 0);
    cairo_arc(pen, x + w - radius, y + h - radius, radius, 0, QUARTER_TURN);
    cairo_arc(pen, x + radius, y + h - radius, radius, QUARTER_TURN, 2 * QUARTER_TURN);
    cairo_arc(pen, x + radius, y + radius, radius, 2 * QUARTER_TURN, 3 * QUARTER_TURN);
    cairo_close_path(pen);
}

// Covers are tightly packed BGRA, which is cairo's own pixel layout on a little-endian machine.
static cairo_surface_t *poster(int32_t index)
{
    if (index < 0 || index >= POSTERS)
        return NULL;
    if (posters[index])
        return posters[index];

    char path[40];
    snprintf(path, sizeof path, "offline/cover-%d.bgra", (int)index);
    FILE *file = fopen(path, "rb");
    if (!file)
        return NULL;
    cairo_surface_t *image =
        cairo_image_surface_create(CAIRO_FORMAT_RGB24, POSTER_WIDTH, POSTER_HEIGHT);
    int complete = cairo_surface_status(image) == CAIRO_STATUS_SUCCESS;
    if (complete) {
        cairo_surface_flush(image);
        unsigned char *pixels = cairo_image_surface_get_data(image);
        int stride = cairo_image_surface_get_stride(image);
        for (int row = 0; complete && row < POSTER_HEIGHT; row++)
            complete = fread(pixels + (size_t)row * (size_t)stride, 4, POSTER_WIDTH, file) ==
                       POSTER_WIDTH;
        complete = complete && fgetc(file) == EOF;
        cairo_surface_mark_dirty(image);
    }
    fclose(file);
    if (!complete) {
        cairo_surface_destroy(image);
        return NULL;
    }
    posters[index] = image;
    return image;
}

int32_t tv_paint_begin(int32_t layer, int32_t w, int32_t h)
{
    // The popup's pixmap is made against the player window, which shares its depth.
    Window target = layer == 1 ? frame : window;
    if (!demo_mode || !display || !target || layer < 0 || layer >= LAYERS || w <= 0 || h <= 0 ||
        w > LARGEST_SIDE || h > LARGEST_SIDE) {
        fprintf(stderr,
                "blood bridge: cannot paint layer %d at %dx%d; the previous picture stays; "
                "paint only with an open --demo player and a positive size\n",
                (int)layer, (int)w, (int)h);
        return -1;
    }
    paint_discard();

    int screen = DefaultScreen(display);
    draft = XCreatePixmap(display, target, (unsigned)w, (unsigned)h,
                          (unsigned)DefaultDepth(display, screen));
    cairo_surface_t *surface =
        cairo_xlib_surface_create(display, draft, DefaultVisual(display, screen), w, h);
    pen = cairo_create(surface);
    // The context keeps its own reference.
    cairo_surface_destroy(surface);
    draft_layer = layer;
    draft_incomplete = 0;
    // A fresh pixmap holds garbage until something covers it.
    paint_colour(DEMO_BASE);
    cairo_paint(pen);
    return 0;
}

void tv_rect(int32_t x, int32_t y, int32_t w, int32_t h, int32_t radius, int32_t rgb)
{
    if (!pen || w <= 0 || h <= 0)
        return;
    paint_colour(rgb);
    rounded_path(x, y, w, h, radius);
    cairo_fill(pen);
}

void tv_line(int32_t x1, int32_t y1, int32_t x2, int32_t y2, int32_t thickness, int32_t rgb)
{
    if (!pen || thickness <= 0)
        return;
    // Odd widths sit on pixel centres to stay sharp.
    double centre = thickness % 2 ? 0.5 : 0.0;
    paint_colour(rgb);
    cairo_set_line_width(pen, thickness);
    cairo_set_line_cap(pen, CAIRO_LINE_CAP_ROUND);
    cairo_new_path(pen);
    cairo_move_to(pen, x1 + centre, y1 + centre);
    cairo_line_to(pen, x2 + centre, y2 + centre);
    cairo_stroke(pen);
}

// Steps back over UTF-8 continuation bytes; cairo rejects a split character.
static size_t utf8_boundary(const char *text, size_t length)
{
    while (length > 0 && ((unsigned char)text[length] & 0xc0) == 0x80)
        length--;
    return length;
}

void tv_text(int32_t x, int32_t y, int32_t max_width, int32_t size, int32_t bold, int32_t rgb,
             const char *text)
{
    static const char ellipsis[] = "\xe2\x80\xa6";
    if (!pen || max_width <= 0 || size <= 0 || !text)
        return;
    cairo_select_font_face(pen, "sans-serif", CAIRO_FONT_SLANT_NORMAL,
                           bold ? CAIRO_FONT_WEIGHT_BOLD : CAIRO_FONT_WEIGHT_NORMAL);
    cairo_set_font_size(pen, size);
    cairo_font_extents_t font;
    cairo_font_extents(pen, &font);

    char line[512];
    size_t length = strlen(text);
    int cut = length > sizeof line - sizeof ellipsis;
    if (cut)
        length = utf8_boundary(text, sizeof line - sizeof ellipsis);
    memcpy(line, text, length);
    line[length] = '\0';

    cairo_text_extents_t extents;
    cairo_text_extents(pen, line, &extents);
    if (cut || extents.x_advance > max_width) {
        for (;;) {
            memcpy(line + length, ellipsis, sizeof ellipsis);
            cairo_text_extents(pen, line, &extents);
            if (extents.x_advance <= max_width)
                break;
            if (length == 0)
                return;
            length = utf8_boundary(line, length - 1);
        }
    }
    paint_colour(rgb);
    cairo_move_to(pen, x, y + font.ascent);
    cairo_show_text(pen, line);
}

void tv_art(int32_t index, int32_t x, int32_t y, int32_t w, int32_t h, int32_t radius)
{
    if (!pen || w <= 0 || h <= 0)
        return;
    cairo_surface_t *image = poster(index);
    if (!image) {
        fprintf(stderr,
                "blood bridge: cannot read offline/cover-%d.bgra as a %dx%d BGRA cover; "
                "this repaint is dropped; regenerate the demo media with ./run --demo\n",
                (int)index, POSTER_WIDTH, POSTER_HEIGHT);
        draft_incomplete = 1;
        return;
    }
    // Centre crop: fill the box and let the longer side overflow the clip.
    double wide = (double)w / POSTER_WIDTH;
    double tall = (double)h / POSTER_HEIGHT;
    double scale = wide > tall ? wide : tall;
    cairo_save(pen);
    rounded_path(x, y, w, h, radius);
    cairo_clip(pen);
    cairo_translate(pen, x + (w - POSTER_WIDTH * scale) / 2, y + (h - POSTER_HEIGHT * scale) / 2);
    cairo_scale(pen, scale, scale);
    cairo_set_source_surface(pen, image, 0, 0);
    cairo_pattern_set_extend(cairo_get_source(pen), CAIRO_EXTEND_PAD);
    cairo_paint(pen);
    cairo_restore(pen);
}

int32_t tv_paint_end(void)
{
    if (!pen) {
        fprintf(stderr, "blood bridge: no paint is in progress; the previous picture stays; "
                        "call tv_paint_begin first\n");
        return -1;
    }
    cairo_surface_flush(cairo_get_target(pen));
    cairo_status_t status = cairo_status(pen);
    if (status != CAIRO_STATUS_SUCCESS)
        fprintf(stderr,
                "blood bridge: drawing failed: %s; the previous picture stays; "
                "check the installed fonts and free memory\n",
                cairo_status_to_string(status));
    Window target = draft_layer == 1 ? frame : window;
    if (status != CAIRO_STATUS_SUCCESS || draft_incomplete || !target) {
        paint_discard();
        return -1;
    }
    cairo_destroy(pen);
    pen = NULL;

    // The popup takes its picture in tv_popup, together with its size.
    if (draft_layer != POPUP_LAYER) {
        // Clearing repaints from the new background and leaves child windows, so the video, alone.
        XSetWindowBackgroundPixmap(display, target, draft);
        XClearWindow(display, target);
    }
    if (backing[draft_layer])
        XFreePixmap(display, backing[draft_layer]);
    backing[draft_layer] = draft;
    draft = None;
    XFlush(display);
    return 0;
}

#endif
