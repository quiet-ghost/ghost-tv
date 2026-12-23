// Text input, input methods, the clipboard and motion preference. Included by host.c only, after
// its event queue. The window thread owns the input method and the clipboard; the Blood thread
// asks with SendMessage and holds no lock while it waits.

// Owned by the window thread.
static wchar_t high_surrogate;
static int composing;
// Set while cancelling, whose own notifications must not reach the queue.
static int cancelling;
// Where the input method shows its candidates, in client pixels.
static POINT spot;

// Queues a text event, or an input error for text that is too long or not valid UTF-16.
static int push_utf16(int code, const wchar_t *units, int length)
{
    char text[TV_TEXT_CAP];
    int bytes = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, units, length, text,
                                    (int)sizeof text, NULL, NULL);
    if (bytes <= 0 || memchr(text, 0, (size_t)bytes)) {
        push(TV_INPUT_ERROR);
        return 0;
    }
    push_text(code, text, (size_t)bytes);
    return 1;
}

// One typed UTF-16 unit. Printable ASCII stays a key that may be a shortcut; the rest is text.
static void type_unit(uint32_t unit, int held)
{
    wchar_t high = high_surrogate;
    high_surrogate = 0;
    if (unit >= 0xDC00 && unit <= 0xDFFF) {
        wchar_t pair[2] = {high, (wchar_t)unit};
        if (high)
            push_utf16(TV_COMMIT, pair, 2);
        else
            push(TV_INPUT_ERROR);
        return;
    }
    // The first half was never completed.
    if (high)
        push(TV_INPUT_ERROR);
    if (unit >= 0xD800 && unit <= 0xDBFF) {
        high_surrogate = (wchar_t)unit;
    } else if (unit >= ' ' && unit <= '~') {
        if (text_repeats(unit) || !held)
            push(TV_TEXT + (int)unit);
    } else if (unit >= 0xA0 && unit <= 0xFFFF) {
        wchar_t one = (wchar_t)unit;
        push_utf16(TV_COMMIT, &one, 1);
    }
}

static void type_point(uint32_t point, int held)
{
    if (point > 0x10FFFF || (point >= 0xD800 && point <= 0xDFFF)) {
        push(TV_INPUT_ERROR);
    } else if (point > 0xFFFF) {
        type_unit(0xD800 + ((point - 0x10000) >> 10), held);
        type_unit(0xDC00 + ((point - 0x10000) & 0x3FF), held);
    } else {
        type_unit(point, held);
    }
}

static void apply_spot(void)
{
    HIMC context = ImmGetContext(window);
    if (!context)
        return;
    COMPOSITIONFORM composition = {.dwStyle = CFS_FORCE_POSITION, .ptCurrentPos = spot};
    CANDIDATEFORM candidates = {.dwStyle = CFS_CANDIDATEPOS, .ptCurrentPos = spot};
    ImmSetCompositionWindow(context, &composition);
    ImmSetCandidateWindow(context, &candidates);
    ImmReleaseContext(window, context);
}

// Queues one composition string and returns its length in UTF-16 units, or 0 if none is kept.
static int push_composition(HIMC context, DWORD part, int code)
{
    wchar_t units[TV_TEXT_CAP];
    LONG bytes = ImmGetCompositionStringW(context, part, NULL, 0);
    if (bytes > 0 && bytes <= (LONG)sizeof units)
        bytes = ImmGetCompositionStringW(context, part, units, sizeof units);
    int length = bytes > 0 && bytes <= (LONG)sizeof units ? (int)(bytes / sizeof *units) : 0;
    if (length && push_utf16(code, units, length))
        return length;
    // Nothing replaces the shown composition, so clear it.
    if (code == TV_PREEDIT || bytes != 0)
        push(TV_PREEDIT);
    if (bytes < 0 || bytes > (LONG)sizeof units)
        push(TV_INPUT_ERROR);
    return 0;
}

static void ime_composition(LPARAM parts)
{
    if (cancelling)
        return;
    HIMC context = ImmGetContext(window);
    if (!context)
        return;
    if (parts & GCS_RESULTSTR) {
        composing = 0;
        push_composition(context, GCS_RESULTSTR, TV_COMMIT);
    }
    if (parts & GCS_COMPSTR) {
        composing = push_composition(context, GCS_COMPSTR, TV_PREEDIT) > 0;
        apply_spot();
    } else if (!parts && composing) {
        composing = 0;
        push(TV_PREEDIT);
    }
    ImmReleaseContext(window, context);
}

// A composition that ends without a result was abandoned.
static void ime_end(void)
{
    if (!cancelling && composing) {
        composing = 0;
        push(TV_PREEDIT);
    }
}

static void cancel_composition(void)
{
    if (!composing)
        return;
    composing = 0;
    HIMC context = ImmGetContext(window);
    if (!context)
        return;
    cancelling = 1;
    ImmNotifyIME(context, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
    cancelling = 0;
    ImmReleaseContext(window, context);
}

// Cancels and says so, ahead of the input that caused it. Never commits.
static void abandon_composition(void)
{
    if (!composing)
        return;
    cancel_composition();
    push(TV_COMPOSE_CANCEL);
}

// A pending first surrogate is kept: the mode can change between the two posted halves.
static void apply_mode(int32_t mode)
{
    cancel_composition();
    drop_preedit();
    if (mode)
        ImmAssociateContextEx(window, NULL, IACE_DEFAULT);
    else
        ImmAssociateContext(window, NULL);
}

// Clipboard viewers hold it for a moment after every change.
static int clipboard_open(void)
{
    for (int attempt = 0; attempt < 5; attempt++) {
        if (OpenClipboard(window))
            return 1;
        Sleep(5);
    }
    return 0;
}

static int clipboard_write(const wchar_t *text)
{
    size_t size = (wcslen(text) + 1) * sizeof *text;
    HGLOBAL memory = GlobalAlloc(GMEM_MOVEABLE, size);
    if (!memory)
        return 0;
    void *copy = GlobalLock(memory);
    int done = 0;
    if (copy) {
        memcpy(copy, text, size);
        GlobalUnlock(memory);
        if (clipboard_open()) {
            done = EmptyClipboard() && SetClipboardData(CF_UNICODETEXT, memory) != NULL;
            CloseClipboard();
        }
    }
    // The clipboard owns the memory only once it has accepted it.
    if (!done)
        GlobalFree(memory);
    return done;
}

// Fills `out`, which holds TV_TEXT_CAP bytes, and returns the length, or 0 for no usable text.
static int clipboard_read(char *out)
{
    if (!clipboard_open())
        return 0;
    int bytes = 0;
    HANDLE data = GetClipboardData(CF_UNICODETEXT);
    const wchar_t *text = data ? GlobalLock(data) : NULL;
    if (text) {
        // Another program wrote this, so the terminator has to lie inside the block.
        size_t room = GlobalSize(data) / sizeof *text;
        size_t limit = room < TV_TEXT_CAP + 1 ? room : TV_TEXT_CAP + 1;
        size_t length = wcsnlen(text, limit);
        if (length > 0 && length < limit)
            bytes = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, text, (int)length, out,
                                        TV_TEXT_CAP, NULL, NULL);
        GlobalUnlock(data);
    }
    CloseClipboard();
    return bytes;
}

static int editing(void)
{
    return demo_mode && window && input_mode;
}

void tv_input_mode(int32_t mode)
{
    if (!demo_mode || !window || mode < 0 || mode > 3 || mode == input_mode)
        return;
    input_mode = mode;
    SendMessageW(window, APP_MODE, (WPARAM)mode, 0);
}

int32_t tv_copy(const uint8_t *text, size_t length)
{
    wchar_t units[TV_TEXT_CAP + 1];
    int count_units = 0;
    if (editing() && text && length > 0 && length <= TV_TEXT_CAP && !memchr(text, 0, length))
        count_units = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (const char *)text,
                                          (int)length, units, TV_TEXT_CAP);
    if (count_units > 0) {
        units[count_units] = 0;
        if (SendMessageW(window, APP_COPY, 0, (LPARAM)units))
            return 0;
    }
    fprintf(stderr,
            "blood bridge: cannot copy to the clipboard; the text is unchanged, try again\n");
    return -1;
}

int32_t tv_paste(void)
{
    char text[TV_TEXT_CAP];
    if (editing()) {
        int length = (int)SendMessageW(window, APP_PASTE, 0, (LPARAM)text);
        if (push_reply(length > 0 ? TV_PASTED : TV_INPUT_ERROR, text,
                       length > 0 ? (size_t)length : 0))
            return 0;
    }
    fprintf(stderr, "blood bridge: cannot paste; the field is unchanged, try again\n");
    return -1;
}

void tv_ime_spot(int32_t x, int32_t y)
{
    if (demo_mode && window)
        PostMessageW(window, APP_SPOT, 0, MAKELPARAM(x, y));
}

int32_t tv_reduced_motion(void)
{
    wchar_t forced[2];
    if (GetEnvironmentVariableW(L"GTV_BLOOD_REDUCED_MOTION", forced, 2) == 1 && forced[0] == L'1')
        return 1;
    BOOL animate = TRUE;
    return SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &animate, 0) && !animate;
}
