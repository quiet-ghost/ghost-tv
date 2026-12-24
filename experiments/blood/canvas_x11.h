// The demo's static drawing: each layer is painted once into a pixmap and copied to its window,
// again on damage, so damage and moves need no redraw. A patch updates part of the cached root,
// and a scrim darkens it on the server without touching it. Window backgrounds stay solid: a
// background pixmap would tile as soon as its window outgrew the picture. Included by bridge.c
// only, which owns `display`, `window`, `frame`, `popup`, `demo_mode` and `provider_mode`.
#ifndef TV_CANVAS_X11_H
#define TV_CANVAS_X11_H

#include <cairo/cairo-xlib.h>
#include <fcntl.h>
#include <pango/pangocairo.h>
#include <sys/stat.h>

#define LAYERS 3
#define POPUP_LAYER 2
#define LARGEST_SIDE 16384
#define POSTERS 12
#define POSTER_WIDTH 448
#define POSTER_HEIGHT 252
#define QUARTER_TURN 1.57079632679489661923
// Bounds the shaping cost of one label or field.
#define LABEL_BYTES 1024
#define FIELD_BYTES 8192
// Enough for every size and weight drawn at one scale.
#define FACES 32
#define SHADE_FULL 1000
// How dark the scrim is at full shade.
#define SCRIM_ALPHA 0.55

// Layer 0 is the player window, layer 1 the frame that carries the mini player's header, and layer
// 2 the popup, whose window may not exist while it is painted.
static Pixmap backing[LAYERS];
static int32_t backing_width[LAYERS];
static int32_t backing_height[LAYERS];
// The colour under each picture, shown where a window has outgrown it.
static int32_t backdrop[LAYERS] = {DEMO_BASE, DEMO_BASE, DEMO_BASE};
static int32_t draft_backdrop;
static cairo_surface_t *posters[POSTERS];
// The paint in progress: a whole layer, or a patch of the root at (draft_x, draft_y).
static Pixmap draft;
static cairo_t *pen;
static int32_t draft_layer;
static int draft_patch;
static int32_t draft_x;
static int32_t draft_y;
static int32_t draft_width;
static int32_t draft_height;
static int draft_incomplete;
// A darkened copy of the root, held only while a scrim shows.
static Pixmap scrim;
static int32_t root_shade;
static GC copier;

typedef struct {
    PangoFontDescription *description;
    int size;
    int weight;
    int ascent;
    int height;
} TextFace;

static PangoFontMap *font_map;
static PangoContext *text_context;
static PangoLayout *label_layout;
// Keeps its text and scroll after painting, so the pointer can be resolved against them.
static PangoLayout *field_layout;
static TextFace faces[FACES];
static int next_face;
static int field_live;
static int32_t field_left;
static int field_scroll;

static void text_open(void)
{
    if (text_context)
        return;
    // A private map, so closing the canvas releases its fonts.
    font_map = pango_cairo_font_map_new();
    text_context = pango_font_map_create_context(font_map);
    label_layout = pango_layout_new(text_context);
    pango_layout_set_single_paragraph_mode(label_layout, TRUE);
    pango_layout_set_ellipsize(label_layout, PANGO_ELLIPSIZE_END);
    field_layout = pango_layout_new(text_context);
    pango_layout_set_single_paragraph_mode(field_layout, TRUE);
}

static void text_close(void)
{
    g_clear_object(&label_layout);
    g_clear_object(&field_layout);
    g_clear_object(&text_context);
    g_clear_object(&font_map);
    for (int i = 0; i < FACES; i++) {
        if (faces[i].description)
            pango_font_description_free(faces[i].description);
        faces[i] = (TextFace){0};
    }
    next_face = 0;
    field_live = 0;
    field_scroll = 0;
}

// 0 is regular and 1 semibold; anything else is a numeric weight.
static int font_weight(int32_t weight)
{
    if (weight == 0)
        return PANGO_WEIGHT_NORMAL;
    if (weight == 1)
        return PANGO_WEIGHT_SEMIBOLD;
    return weight < PANGO_WEIGHT_THIN    ? PANGO_WEIGHT_THIN
           : weight > PANGO_WEIGHT_HEAVY ? PANGO_WEIGHT_HEAVY
                                         : weight;
}

// Metrics come from the primary face, so fallback glyphs never move a baseline.
static const TextFace *text_face(int size, int32_t requested)
{
    int weight = font_weight(requested);
    for (int i = 0; i < FACES; i++) {
        if (faces[i].description && faces[i].size == size && faces[i].weight == weight)
            return &faces[i];
    }
    TextFace *face = &faces[next_face];
    next_face = (next_face + 1) % FACES;
    if (face->description)
        pango_font_description_free(face->description);
    face->description = pango_font_description_new();
    // The desktop app's Inter, else Adwaita Sans, which is drawn from it.
    pango_font_description_set_family_static(face->description, "Inter,Adwaita Sans,sans-serif");
    pango_font_description_set_weight(face->description, (PangoWeight)weight);
    pango_font_description_set_absolute_size(face->description, (double)size * PANGO_SCALE);
    face->size = size;
    face->weight = weight;
    PangoFontMetrics *metrics = pango_context_get_metrics(text_context, face->description, NULL);
    face->ascent = PANGO_PIXELS(pango_font_metrics_get_ascent(metrics));
    face->height = face->ascent + PANGO_PIXELS(pango_font_metrics_get_descent(metrics));
    pango_font_metrics_unref(metrics);
    return face;
}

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

static void scrim_free(void)
{
    if (scrim) {
        XFreePixmap(display, scrim);
        scrim = None;
    }
}

// Without exposure events, which every copy would otherwise queue.
static GC copy_context(void)
{
    if (!copier) {
        XGCValues values = {.graphics_exposures = False};
        copier = XCreateGC(display, window, GCGraphicsExposures, &values);
    }
    return copier;
}

static void darken_scrim(int x, int y, int w, int h)
{
    int screen = DefaultScreen(display);
    cairo_surface_t *surface = cairo_xlib_surface_create(
        display, scrim, DefaultVisual(display, screen), backing_width[0], backing_height[0]);
    cairo_t *shader = cairo_create(surface);
    cairo_set_source_rgba(shader, 0, 0, 0, SCRIM_ALPHA * root_shade / SHADE_FULL);
    cairo_rectangle(shader, x, y, w, h);
    cairo_fill(shader);
    cairo_destroy(shader);
    cairo_surface_flush(surface);
    cairo_surface_destroy(surface);
}

static Window layer_window(int32_t layer)
{
    return layer == 0 ? window : layer == 1 ? frame : popup;
}

// Copies a layer's picture over a box of its window, stopping at the picture's edge. Child windows,
// so the video, are clipped out.
static void present(int32_t layer, int x, int y, int w, int h)
{
    Window target = layer_window(layer);
    Pixmap picture = layer == 0 && scrim ? scrim : backing[layer];
    if (!target || !picture)
        return;
    int right = x + w < backing_width[layer] ? x + w : backing_width[layer];
    int bottom = y + h < backing_height[layer] ? y + h : backing_height[layer];
    x = x > 0 ? x : 0;
    y = y > 0 ? y : 0;
    if (x < right && y < bottom)
        XCopyArea(display, picture, target, copy_context(), x, y, (unsigned)(right - x),
                  (unsigned)(bottom - y), x, y);
}

static void present_all(int32_t layer)
{
    present(layer, 0, 0, backing_width[layer], backing_height[layer]);
}

// Refills what a child has just left, in the same batch as the move, so the bare background does
// not show while the damage event waits.
static void repair(int x, int y, int w, int h)
{
    present(0, x, y, w, h);
    present_all(1);
}

static void canvas_expose(const XExposeEvent *event)
{
    for (int32_t layer = 0; layer < LAYERS; layer++) {
        if (event->window == layer_window(layer))
            present(layer, event->x, event->y, event->width, event->height);
    }
    // Only after the last of a run, and then at once: nothing else may flush for a while.
    if (!event->count)
        XFlush(display);
}

// Keeps what is drawn anchored at the top left through a resize, instead of blanking it all first.
static void keep_drawn(Window target)
{
    XSetWindowAttributes kept = {.bit_gravity = NorthWestGravity};
    XChangeWindowAttributes(display, target, CWBitGravity, &kept);
}

// Brings a box of the root up to date under the current scrim. The box lies inside the picture.
static void show_root(int x, int y, int w, int h)
{
    if (!window || !backing[0] || w <= 0 || h <= 0)
        return;
    if (root_shade > 0) {
        if (!scrim) {
            scrim = XCreatePixmap(display, window, (unsigned)backing_width[0],
                                  (unsigned)backing_height[0],
                                  (unsigned)DefaultDepth(display, DefaultScreen(display)));
            x = 0;
            y = 0;
            w = backing_width[0];
            h = backing_height[0];
        }
        // Always from the undarkened picture, so shading never compounds.
        XCopyArea(display, backing[0], scrim, copy_context(), x, y, (unsigned)w, (unsigned)h, x, y);
        darken_scrim(x, y, w, h);
    } else {
        scrim_free();
    }
    present(0, x, y, w, h);
}

static void set_root_shade(int32_t shade)
{
    shade = shade < 0 ? 0 : shade > SHADE_FULL ? SHADE_FULL : shade;
    if (shade == root_shade)
        return;
    root_shade = shade;
    show_root(0, 0, backing_width[0], backing_height[0]);
}

static void canvas_close(void)
{
    paint_discard();
    text_close();
    scrim_free();
    if (copier) {
        XFreeGC(display, copier);
        copier = NULL;
    }
    root_shade = 0;
    for (int i = 0; i < LAYERS; i++) {
        if (backing[i]) {
            XFreePixmap(display, backing[i]);
            backing[i] = None;
        }
        backing_width[i] = 0;
        backing_height[i] = 0;
        backdrop[i] = DEMO_BASE;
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
// NULL unless the file holds exactly one.
static cairo_surface_t *read_cover(FILE *file)
{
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
    if (!complete) {
        cairo_surface_destroy(image);
        return NULL;
    }
    return image;
}

static cairo_surface_t *poster(int32_t index)
{
    if (index < 0 || index >= POSTERS)
        return NULL;
    // Provider slots only ever show what tv_provider_art put there.
    if (posters[index] || provider_mode)
        return posters[index];

    char path[40];
    snprintf(path, sizeof path, "offline/cover-%d.bgra", (int)index);
    FILE *file = fopen(path, "rb");
    if (!file)
        return NULL;
    posters[index] = read_cover(file);
    fclose(file);
    return posters[index];
}

// Thumbnails come only from the private media folder in the working directory, never via links.
static FILE *open_thumbnail(int32_t ticket, int32_t ordinal)
{
    int folder = open("media", O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (folder < 0)
        return NULL;
    struct stat info;
    int fd = -1;
    if (fstat(folder, &info) == 0 && info.st_uid == geteuid() && !(info.st_mode & 022)) {
        char name[32];
        snprintf(name, sizeof name, "t%d-%d.bgra", (int)ticket, (int)ordinal);
        // Nonblocking, so a pipe in its place cannot stall the window before it is refused.
        fd = openat(folder, name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
    }
    close(folder);
    if (fd < 0)
        return NULL;
    FILE *file = NULL;
    if (fstat(fd, &info) == 0 && S_ISREG(info.st_mode) && info.st_uid == geteuid() &&
        info.st_size == (off_t)POSTER_WIDTH * POSTER_HEIGHT * 4)
        file = fdopen(fd, "rb");
    if (!file)
        close(fd);
    return file;
}

int32_t tv_provider_art(int32_t slot, int32_t ticket, int32_t ordinal)
{
    if (!provider_mode || slot < 0 || slot >= POSTERS || ticket < 1 || ticket > 99999999 ||
        ordinal < 0 || ordinal > 7)
        return -1;
    FILE *file = open_thumbnail(ticket, ordinal);
    if (!file)
        return -1;
    cairo_surface_t *image = read_cover(file);
    fclose(file);
    if (!image)
        return -1;
    if (posters[slot])
        cairo_surface_destroy(posters[slot]);
    posters[slot] = image;
    return 0;
}

static void draft_open(Window target, int32_t layer, int32_t w, int32_t h)
{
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
    draft_patch = 0;
    draft_width = w;
    draft_height = h;
    draft_incomplete = 0;
    draft_backdrop = DEMO_BASE;
    text_open();
    pango_cairo_update_context(pen, text_context);
    // A fresh pixmap holds garbage until something covers it.
    paint_colour(DEMO_BASE);
    cairo_paint(pen);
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
    draft_open(target, layer, w, h);
    // A repainted menu may no longer hold a field.
    if (layer == POPUP_LAYER)
        field_live = 0;
    return 0;
}

int32_t tv_patch(int32_t x, int32_t y, int32_t w, int32_t h)
{
    if (!demo_mode || !display || !window || !backing[0] || x < -LARGEST_SIDE || x > LARGEST_SIDE ||
        y < -LARGEST_SIDE || y > LARGEST_SIDE || w <= 0 || h <= 0 || w > LARGEST_SIDE ||
        h > LARGEST_SIDE) {
        fprintf(stderr,
                "blood bridge: cannot patch a %dx%d box; the previous picture stays; "
                "paint layer 0 first and pass a positive size\n",
                (int)w, (int)h);
        return -1;
    }
    draft_open(window, 0, w, h);
    draft_patch = 1;
    draft_x = x;
    draft_y = y;
    return 0;
}

// Copies the finished patch into the cached root, clipped to it: a resize may have left the box
// partly or wholly outside.
static void commit_patch(void)
{
    int left = draft_x > 0 ? draft_x : 0;
    int top = draft_y > 0 ? draft_y : 0;
    int right = draft_x + draft_width < backing_width[0] ? draft_x + draft_width : backing_width[0];
    int bottom =
        draft_y + draft_height < backing_height[0] ? draft_y + draft_height : backing_height[0];
    if (left < right && top < bottom) {
        XCopyArea(display, draft, backing[0], copy_context(), left - draft_x, top - draft_y,
                  (unsigned)(right - left), (unsigned)(bottom - top), left, top);
        show_root(left, top, right - left, bottom - top);
    }
    XFreePixmap(display, draft);
    draft = None;
}

void tv_rect(int32_t x, int32_t y, int32_t w, int32_t h, int32_t radius, int32_t rgb)
{
    if (!pen || w <= 0 || h <= 0)
        return;
    // A square box under the whole layer is also the colour to show beyond it.
    if (x <= 0 && y <= 0 && radius <= 0 && x + w >= draft_width && y + h >= draft_height)
        draft_backdrop = rgb;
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

// Steps back over UTF-8 continuation bytes, so a cut never splits a character.
static size_t utf8_boundary(const char *text, size_t length)
{
    while (length > 0 && ((unsigned char)text[length] & 0xc0) == 0x80)
        length--;
    return length;
}

static const char ellipsis[] = "\xe2\x80\xa6";

// What tv_text draws of `text`: itself, or a cut copy in `label` ending in an ellipsis. NULL for
// bad UTF-8.
static const char *label_of(const char *text, char label[LABEL_BYTES + sizeof ellipsis],
                            size_t *length)
{
    *length = strnlen(text, LABEL_BYTES + 1);
    if (*length > LABEL_BYTES) {
        *length = utf8_boundary(text, LABEL_BYTES);
        memcpy(label, text, *length);
        memcpy(label + *length, ellipsis, sizeof ellipsis);
        *length += sizeof ellipsis - 1;
        text = label;
    }
    return g_utf8_validate(text, (gssize)*length, NULL) ? text : NULL;
}

// The width of the label layout's first line, in Pango units.
static int first_line_width(void)
{
    PangoRectangle logical;
    pango_layout_line_get_extents(pango_layout_get_line_readonly(label_layout, 0), NULL, &logical);
    return logical.width;
}

void tv_text(int32_t x, int32_t y, int32_t max_width, int32_t size, int32_t weight, int32_t rgb,
             const char *text)
{
    if (!pen || max_width <= 0 || size <= 0 || !text || !text[0])
        return;

    char label[LABEL_BYTES + sizeof ellipsis];
    size_t length;
    text = label_of(text, label, &length);
    if (!text)
        return;

    const TextFace *face = text_face(size, weight);
    int limit = (max_width < LARGEST_SIDE ? max_width : LARGEST_SIDE) * PANGO_SCALE;
    pango_layout_set_font_description(label_layout, face->description);
    pango_layout_set_width(label_layout, limit);
    pango_layout_set_text(label_layout, text, (int)length);
    // Too narrow even for the ellipsis.
    if (first_line_width() > limit)
        return;
    paint_colour(rgb);
    // Drawing the line, not the layout, keeps right-to-left labels at x.
    cairo_move_to(pen, x, y + face->ascent);
    pango_cairo_show_layout_line(pen, pango_layout_get_line_readonly(label_layout, 0));
}

int32_t tv_text_width(int32_t size, int32_t weight, const char *text)
{
    if (!pen || size <= 0 || size > LARGEST_SIDE || !text)
        return -1;
    char label[LABEL_BYTES + sizeof ellipsis];
    size_t length;
    text = label_of(text, label, &length);
    if (!text)
        return -1;

    pango_layout_set_font_description(label_layout, text_face(size, weight)->description);
    pango_layout_set_width(label_layout, -1);
    pango_layout_set_text(label_layout, text, (int)length);
    // Rounded up, so passing it back to tv_text as the limit never elides.
    int width = PANGO_PIXELS_CEIL(first_line_width());
    pango_layout_set_text(label_layout, "", 0);
    return width;
}

int32_t tv_text_fit(int32_t width, int32_t size, int32_t weight, const char *text)
{
    if (!pen || width <= 0 || size <= 0 || size > LARGEST_SIDE || !text)
        return -1;
    size_t length = strnlen(text, LABEL_BYTES + 1);
    if (length > LABEL_BYTES)
        length = utf8_boundary(text, LABEL_BYTES);
    if (!g_utf8_validate(text, (gssize)length, NULL))
        return -1;

    int limit = (width < LARGEST_SIDE ? width : LARGEST_SIDE) * PANGO_SCALE;
    // tv_text adds no hyphen, so none may take room here.
    PangoAttrList *plain = pango_attr_list_new();
    pango_attr_list_insert(plain, pango_attr_insert_hyphens_new(FALSE));
    pango_layout_set_attributes(label_layout, plain);
    pango_attr_list_unref(plain);
    pango_layout_set_font_description(label_layout, text_face(size, weight)->description);
    pango_layout_set_ellipsize(label_layout, PANGO_ELLIPSIZE_NONE);
    pango_layout_set_wrap(label_layout, PANGO_WRAP_WORD_CHAR);
    // A newline ends the line here, though tv_text draws it as a glyph.
    pango_layout_set_single_paragraph_mode(label_layout, FALSE);
    pango_layout_set_width(label_layout, limit);
    pango_layout_set_text(label_layout, text, (int)length);

    // Up to the next line's start, so the spaces or newline that end this one are counted.
    int fit = pango_layout_get_line_count(label_layout) > 1
                  ? pango_layout_get_line_readonly(label_layout, 1)->start_index
                  : (int)length;
    int count = 0;
    const PangoLogAttr *attributes = pango_layout_get_log_attrs_readonly(label_layout, &count);
    glong characters = g_utf8_pointer_to_offset(text, text + fit);
    while (characters > 0 && characters < count && !attributes[characters].is_cursor_position)
        characters--;
    fit = (int)(g_utf8_offset_to_pointer(text, characters) - text);

    int end = pango_layout_get_line_readonly(label_layout, 0)->length;
    while (end > 0 && (text[end - 1] == ' ' || text[end - 1] == '\t'))
        end--;
    glong shown = g_utf8_pointer_to_offset(text, text + end);
    glong first = 1;
    while (first < shown && !attributes[first].is_cursor_position)
        first++;
    // Pango keeps one grapheme on a line however narrow; that one does not fit.
    if (shown > 0 && first >= shown && first_line_width() > limit)
        fit = 0;

    pango_layout_set_text(label_layout, "", 0);
    pango_layout_set_attributes(label_layout, NULL);
    pango_layout_set_single_paragraph_mode(label_layout, TRUE);
    pango_layout_set_wrap(label_layout, PANGO_WRAP_WORD);
    pango_layout_set_ellipsize(label_layout, PANGO_ELLIPSIZE_END);
    return fit;
}

static int field_index(const char *text, size_t length, int32_t byte)
{
    if (byte <= 0)
        return 0;
    if ((size_t)byte >= length)
        return (int)length;
    return (int)utf8_boundary(text, (size_t)byte);
}

// Fills behind a logical byte range, which bidirectional text may split into several boxes.
static void field_span(PangoLayoutLine *line, int origin, int start, int end, int top, int height,
                       int32_t rgb)
{
    if (start >= end)
        return;
    int *ranges = NULL;
    int count = 0;
    pango_layout_line_get_x_ranges(line, start, end, &ranges, &count);
    paint_colour(rgb);
    for (int i = 0; i < count; i++) {
        rounded_path(origin + (double)ranges[2 * i] / PANGO_SCALE, top,
                     (double)(ranges[2 * i + 1] - ranges[2 * i]) / PANGO_SCALE, height, 0);
        cairo_fill(pen);
    }
    g_free(ranges);
}

void tv_field(int32_t x, int32_t y, int32_t width, int32_t size, int32_t ink, int32_t accent,
              int32_t selection, const char *text, int32_t caret, int32_t anchor, int32_t pre_start,
              int32_t pre_end, int32_t client_x, int32_t client_y)
{
    field_live = 0;
    if (!pen || width <= 0 || size <= 0 || !text)
        return;
    size_t length = strnlen(text, FIELD_BYTES + 1);
    if (length > FIELD_BYTES || !g_utf8_validate(text, (gssize)length, NULL))
        return;

    const TextFace *face = text_face(size, 0);
    pango_layout_set_font_description(field_layout, face->description);
    pango_layout_set_text(field_layout, text, (int)length);
    int at = field_index(text, length, caret);
    int mark = field_index(text, length, anchor);
    PangoLayoutLine *line = pango_layout_get_line_readonly(field_layout, 0);
    PangoRectangle logical;
    pango_layout_line_get_extents(line, NULL, &logical);
    PangoRectangle cursor;
    pango_layout_get_cursor_pos(field_layout, at, &cursor, NULL);
    int offset = PANGO_PIXELS(cursor.x);
    int thickness = size >= 24 ? size / 12 : 1;

    // Scroll as little as keeps the caret inside, and never past the end of the text.
    int overflow = PANGO_PIXELS_CEIL(logical.width) + thickness - width;
    if (field_scroll > offset)
        field_scroll = offset;
    if (field_scroll < offset + thickness - width)
        field_scroll = offset + thickness - width;
    if (field_scroll > overflow)
        field_scroll = overflow;
    if (field_scroll < 0)
        field_scroll = 0;
    int origin = x - field_scroll;

    cairo_save(pen);
    // Spare room above and below for taller fallback glyphs.
    rounded_path(x, y - size / 4, width, face->height + size / 2, 0);
    cairo_clip(pen);
    field_span(line, origin, at < mark ? at : mark, at < mark ? mark : at, y, face->height,
               selection);
    paint_colour(ink);
    cairo_move_to(pen, origin, y + face->ascent);
    pango_cairo_show_layout_line(pen, line);
    field_span(line, origin, field_index(text, length, pre_start),
               field_index(text, length, pre_end), y + face->ascent + 2, thickness, accent);
    tv_rect(origin + offset, y, thickness, face->height, 0, accent);
    cairo_restore(pen);

    field_left = client_x;
    field_live = 1;
    tv_ime_spot(client_x + offset - field_scroll, client_y + size + 4);
}

int32_t tv_field_hit(int32_t client_x)
{
    if (!field_live)
        return -1;
    int64_t within = (int64_t)client_x - field_left + field_scroll;
    if (within < -LARGEST_SIDE)
        within = -LARGEST_SIDE;
    if (within > 16 * LARGEST_SIDE)
        within = 16 * LARGEST_SIDE;
    int index = 0;
    int trailing = 0;
    pango_layout_xy_to_index(field_layout, (int)within * PANGO_SCALE, 0, &index, &trailing);
    const char *text = pango_layout_get_text(field_layout);
    const char *at = text + index;
    // A hit on the far half of a cluster counts the characters to step over.
    while (trailing-- > 0 && *at)
        at = g_utf8_next_char(at);
    return (int32_t)(at - text);
}

void tv_art(int32_t index, int32_t x, int32_t y, int32_t w, int32_t h, int32_t radius)
{
    if (!pen || w <= 0 || h <= 0)
        return;
    cairo_surface_t *image = poster(index);
    if (!image) {
        // A missing provider thumbnail leaves the card's placeholder instead of stalling the UI.
        if (provider_mode)
            return;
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

void tv_dim(void)
{
    // Only the window's own picture: the video is a child window, which this never touches.
    if (!pen || draft_layer != 0 || draft_patch)
        return;
    cairo_save(pen);
    cairo_set_source_rgba(pen, 0, 0, 0, 0.55);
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

    if (draft_patch) {
        commit_patch();
        XFlush(display);
        return 0;
    }
    if (backing[draft_layer])
        XFreePixmap(display, backing[draft_layer]);
    if (draft_layer == 0 && (draft_width != backing_width[0] || draft_height != backing_height[0]))
        scrim_free();
    backing[draft_layer] = draft;
    draft = None;
    backing_width[draft_layer] = draft_width;
    backing_height[draft_layer] = draft_height;
    backdrop[draft_layer] = draft_backdrop;
    // The popup takes its picture in tv_popup, together with its size.
    if (draft_layer != POPUP_LAYER) {
        XSetWindowBackground(display, target, (unsigned long)draft_backdrop);
        // A scrim already showing covers the new picture too.
        if (draft_layer == 0)
            show_root(0, 0, draft_width, draft_height);
        else
            present_all(draft_layer);
    }
    XFlush(display);
    return 0;
}

#endif
