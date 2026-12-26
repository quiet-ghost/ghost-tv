// The demo's read-only MSAA tree, included by host.c only, after its `window` handle. Children are
// simple elements numbered from 1. The Blood thread replaces the snapshot; clients only read it.
#include <ole2.h>
#include <oleacc.h>
#include <oleauto.h>
#include <wchar.h>

#define ACCESS_NODES 48
#define ACCESS_NAME_BYTES 128

typedef struct {
    LONG role;
    int focused;
    int selected;
    // UTF-16 never needs more units than the UTF-8 had bytes.
    wchar_t name[ACCESS_NAME_BYTES + 1];
} AccessNode;

typedef struct {
    AccessNode nodes[ACCESS_NODES];
    int count;
} AccessTree;

// Client calls arrive on other threads than the one that replaces the tree.
static SRWLOCK access_lock = SRWLOCK_INIT;
static AccessTree access_tree;
// Keeps tv_access_close from leaving COM while the window thread is handing out the object.
static SRWLOCK access_gate = SRWLOCK_INIT;
static volatile LONG access_live;
// The object is static, so a client that outlives the window can never reach freed memory.
static volatile LONG access_references = 1;
static HWND access_window;

static int access_connected(void)
{
    return InterlockedCompareExchange(&access_live, 0, 0) != 0;
}

// Returns the child ID, or -1 for one that does not exist. `node` is filled for IDs above zero.
static int access_child(VARIANT child, AccessNode *node)
{
    if (V_VT(&child) != VT_I4 || V_I4(&child) < 0)
        return -1;
    int id = (int)V_I4(&child);
    if (id == CHILDID_SELF)
        return id;
    AcquireSRWLockShared(&access_lock);
    int valid = id <= access_tree.count;
    if (valid)
        *node = access_tree.nodes[id - 1];
    ReleaseSRWLockShared(&access_lock);
    return valid ? id : -1;
}

static void access_number(VARIANT *out, LONG value)
{
    V_VT(out) = VT_I4;
    V_I4(out) = value;
}

static HRESULT access_string(const wchar_t *text, BSTR *out)
{
    *out = SysAllocString(text);
    return *out ? S_OK : E_OUTOFMEMORY;
}

// For properties that no element has.
static HRESULT access_nothing(VARIANT child, BSTR *out)
{
    AccessNode node;
    if (!out)
        return E_POINTER;
    *out = NULL;
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    return access_child(child, &node) < 0 ? E_INVALIDARG : S_FALSE;
}

static HRESULT STDMETHODCALLTYPE access_query(IAccessible *self, REFIID riid, void **out)
{
    if (!out)
        return E_POINTER;
    if (!IsEqualIID(riid, &IID_IUnknown) && !IsEqualIID(riid, &IID_IDispatch) &&
        !IsEqualIID(riid, &IID_IAccessible)) {
        *out = NULL;
        return E_NOINTERFACE;
    }
    *out = self;
    InterlockedIncrement(&access_references);
    return S_OK;
}

static ULONG STDMETHODCALLTYPE access_add_ref(IAccessible *self)
{
    (void)self;
    return (ULONG)InterlockedIncrement(&access_references);
}

static ULONG STDMETHODCALLTYPE access_release(IAccessible *self)
{
    (void)self;
    return (ULONG)InterlockedDecrement(&access_references);
}

// Clients use the IAccessible table; late binding by name is not offered.
static HRESULT STDMETHODCALLTYPE access_type_count(IAccessible *self, UINT *count)
{
    (void)self;
    if (!count)
        return E_POINTER;
    *count = 0;
    return S_OK;
}

static HRESULT STDMETHODCALLTYPE access_type_info(IAccessible *self, UINT index, LCID locale,
                                                  ITypeInfo **info)
{
    (void)self;
    (void)index;
    (void)locale;
    if (info)
        *info = NULL;
    return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE access_ids(IAccessible *self, REFIID riid, LPOLESTR *names,
                                            UINT count, LCID locale, DISPID *ids)
{
    (void)self;
    (void)riid;
    (void)names;
    (void)count;
    (void)locale;
    (void)ids;
    return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE access_invoke(IAccessible *self, DISPID member, REFIID riid,
                                               LCID locale, WORD flags, DISPPARAMS *parameters,
                                               VARIANT *result, EXCEPINFO *exception,
                                               UINT *argument)
{
    (void)self;
    (void)member;
    (void)riid;
    (void)locale;
    (void)flags;
    (void)parameters;
    (void)result;
    (void)exception;
    (void)argument;
    return E_NOTIMPL;
}

static HRESULT STDMETHODCALLTYPE access_parent(IAccessible *self, IDispatch **parent)
{
    (void)self;
    if (!parent)
        return E_POINTER;
    *parent = NULL;
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    return CreateStdAccessibleObject(access_window, OBJID_WINDOW, &IID_IDispatch, (void **)parent);
}

static HRESULT STDMETHODCALLTYPE access_child_count(IAccessible *self, LONG *count)
{
    (void)self;
    if (!count)
        return E_POINTER;
    *count = 0;
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    AcquireSRWLockShared(&access_lock);
    *count = access_tree.count;
    ReleaseSRWLockShared(&access_lock);
    return S_OK;
}

static HRESULT STDMETHODCALLTYPE access_get_child(IAccessible *self, VARIANT child, IDispatch **out)
{
    (void)self;
    AccessNode node;
    if (!out)
        return E_POINTER;
    *out = NULL;
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    // Simple elements have no object of their own.
    return access_child(child, &node) > 0 ? S_FALSE : E_INVALIDARG;
}

static HRESULT STDMETHODCALLTYPE access_name(IAccessible *self, VARIANT child, BSTR *name)
{
    (void)self;
    AccessNode node;
    if (!name)
        return E_POINTER;
    *name = NULL;
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    int id = access_child(child, &node);
    if (id < 0)
        return E_INVALIDARG;
    return access_string(id == CHILDID_SELF ? L"ghost-tv" : node.name, name);
}

// Typed text is never exposed, so nothing has a value.
static HRESULT STDMETHODCALLTYPE access_value(IAccessible *self, VARIANT child, BSTR *value)
{
    (void)self;
    HRESULT result = access_nothing(child, value);
    return result == S_FALSE ? DISP_E_MEMBERNOTFOUND : result;
}

static HRESULT STDMETHODCALLTYPE access_description(IAccessible *self, VARIANT child, BSTR *out)
{
    (void)self;
    return access_nothing(child, out);
}

static HRESULT STDMETHODCALLTYPE access_role(IAccessible *self, VARIANT child, VARIANT *role)
{
    (void)self;
    AccessNode node;
    if (!role)
        return E_POINTER;
    VariantInit(role);
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    int id = access_child(child, &node);
    if (id < 0)
        return E_INVALIDARG;
    access_number(role, id == CHILDID_SELF ? ROLE_SYSTEM_CLIENT : node.role);
    return S_OK;
}

static HRESULT STDMETHODCALLTYPE access_state(IAccessible *self, VARIANT child, VARIANT *state)
{
    (void)self;
    AccessNode node;
    if (!state)
        return E_POINTER;
    VariantInit(state);
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    int id = access_child(child, &node);
    if (id < 0)
        return E_INVALIDARG;
    LONG flags = 0;
    if (id == CHILDID_SELF) {
        flags = STATE_SYSTEM_FOCUSABLE;
    } else if (node.role == ROLE_SYSTEM_STATICTEXT) {
        flags = STATE_SYSTEM_READONLY;
    } else {
        flags = STATE_SYSTEM_FOCUSABLE;
        if (node.focused)
            flags |= STATE_SYSTEM_FOCUSED;
        if (node.role == ROLE_SYSTEM_CHECKBUTTON) {
            if (node.selected)
                flags |= STATE_SYSTEM_CHECKED;
        } else {
            flags |= STATE_SYSTEM_SELECTABLE;
            if (node.selected)
                flags |= STATE_SYSTEM_SELECTED;
        }
    }
    access_number(state, flags);
    return S_OK;
}

static HRESULT STDMETHODCALLTYPE access_help_topic(IAccessible *self, BSTR *file, VARIANT child,
                                                   LONG *topic)
{
    (void)self;
    (void)child;
    if (file)
        *file = NULL;
    if (topic)
        *topic = 0;
    return DISP_E_MEMBERNOTFOUND;
}

static HRESULT STDMETHODCALLTYPE access_focus(IAccessible *self, VARIANT *child)
{
    (void)self;
    if (!child)
        return E_POINTER;
    VariantInit(child);
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    AcquireSRWLockShared(&access_lock);
    for (int i = 0; i < access_tree.count; i++) {
        if (access_tree.nodes[i].focused) {
            access_number(child, i + 1);
            break;
        }
    }
    ReleaseSRWLockShared(&access_lock);
    return S_OK;
}

// One child is reported: the focused selection when there is one, else the first. Check marks are
// not selections. Every child's own state stays complete.
static HRESULT STDMETHODCALLTYPE access_selection(IAccessible *self, VARIANT *child)
{
    (void)self;
    if (!child)
        return E_POINTER;
    VariantInit(child);
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    int found = CHILDID_SELF;
    AcquireSRWLockShared(&access_lock);
    for (int i = 0; i < access_tree.count; i++) {
        const AccessNode *node = &access_tree.nodes[i];
        if (!node->selected || node->role == ROLE_SYSTEM_CHECKBUTTON)
            continue;
        if (found == CHILDID_SELF || node->focused)
            found = i + 1;
        if (node->focused)
            break;
    }
    ReleaseSRWLockShared(&access_lock);
    if (found != CHILDID_SELF)
        access_number(child, found);
    return S_OK;
}

// The tree is read only: nothing can be selected, activated or renamed through it.
static HRESULT STDMETHODCALLTYPE access_select(IAccessible *self, LONG flags, VARIANT child)
{
    (void)self;
    (void)flags;
    (void)child;
    return DISP_E_MEMBERNOTFOUND;
}

static HRESULT STDMETHODCALLTYPE access_location(IAccessible *self, LONG *left, LONG *top,
                                                 LONG *width, LONG *height, VARIANT child)
{
    (void)self;
    AccessNode node;
    if (!left || !top || !width || !height)
        return E_POINTER;
    *left = *top = *width = *height = 0;
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    int id = access_child(child, &node);
    if (id < 0)
        return E_INVALIDARG;
    // The snapshot carries no child boxes, and a made-up one would mislead.
    if (id != CHILDID_SELF)
        return DISP_E_MEMBERNOTFOUND;
    RECT client;
    POINT origin = {0, 0};
    if (!GetClientRect(access_window, &client) || !ClientToScreen(access_window, &origin))
        return E_FAIL;
    *left = origin.x;
    *top = origin.y;
    *width = client.right;
    *height = client.bottom;
    return S_OK;
}

// Only order is known, so the spatial directions are not offered.
static HRESULT STDMETHODCALLTYPE access_navigate(IAccessible *self, LONG direction, VARIANT start,
                                                 VARIANT *end)
{
    (void)self;
    AccessNode node;
    if (!end)
        return E_POINTER;
    VariantInit(end);
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    int id = access_child(start, &node);
    if (id < 0)
        return E_INVALIDARG;
    AcquireSRWLockShared(&access_lock);
    int count = access_tree.count;
    ReleaseSRWLockShared(&access_lock);
    int found = 0;
    switch (direction) {
    case NAVDIR_FIRSTCHILD:
    case NAVDIR_LASTCHILD:
        if (id != CHILDID_SELF)
            return E_INVALIDARG;
        found = direction == NAVDIR_FIRSTCHILD ? 1 : count;
        break;
    case NAVDIR_NEXT:
    case NAVDIR_PREVIOUS:
        // The window's own siblings belong to its parent.
        if (id == CHILDID_SELF)
            return S_FALSE;
        found = direction == NAVDIR_NEXT ? id + 1 : id - 1;
        break;
    default:
        return DISP_E_MEMBERNOTFOUND;
    }
    if (found < 1 || found > count)
        return S_FALSE;
    access_number(end, found);
    return S_OK;
}

static HRESULT STDMETHODCALLTYPE access_hit(IAccessible *self, LONG x, LONG y, VARIANT *child)
{
    (void)self;
    if (!child)
        return E_POINTER;
    VariantInit(child);
    if (!access_connected())
        return CO_E_OBJNOTCONNECTED;
    RECT client;
    POINT point = {x, y};
    if (!ScreenToClient(access_window, &point) || !GetClientRect(access_window, &client) ||
        !PtInRect(&client, point))
        return S_FALSE;
    access_number(child, CHILDID_SELF);
    return S_OK;
}

static HRESULT STDMETHODCALLTYPE access_action(IAccessible *self, VARIANT child)
{
    (void)self;
    (void)child;
    return DISP_E_MEMBERNOTFOUND;
}

static HRESULT STDMETHODCALLTYPE access_put(IAccessible *self, VARIANT child, BSTR text)
{
    (void)self;
    (void)child;
    (void)text;
    return DISP_E_MEMBERNOTFOUND;
}

static IAccessibleVtbl access_methods = {
    .QueryInterface = access_query,
    .AddRef = access_add_ref,
    .Release = access_release,
    .GetTypeInfoCount = access_type_count,
    .GetTypeInfo = access_type_info,
    .GetIDsOfNames = access_ids,
    .Invoke = access_invoke,
    .get_accParent = access_parent,
    .get_accChildCount = access_child_count,
    .get_accChild = access_get_child,
    .get_accName = access_name,
    .get_accValue = access_value,
    .get_accDescription = access_description,
    .get_accRole = access_role,
    .get_accState = access_state,
    .get_accHelp = access_description,
    .get_accHelpTopic = access_help_topic,
    .get_accKeyboardShortcut = access_description,
    .get_accFocus = access_focus,
    .get_accSelection = access_selection,
    .get_accDefaultAction = access_description,
    .accSelect = access_select,
    .accLocation = access_location,
    .accNavigate = access_navigate,
    .accHitTest = access_hit,
    .accDoDefaultAction = access_action,
    .put_accName = access_put,
    .put_accValue = access_put,
};

static IAccessible access_server = {.lpVtbl = &access_methods};

// Never waits on the Blood thread, which may itself be waiting on the window thread.
static LRESULT access_object(HWND hwnd, WPARAM wparam, LPARAM lparam)
{
    LRESULT result = 0;
    // Only the low 32 bits of the object ID are meaningful.
    if ((DWORD)lparam == (DWORD)OBJID_CLIENT && TryAcquireSRWLockShared(&access_gate)) {
        if (access_connected())
            result = LresultFromObject(&IID_IAccessible, wparam, (IUnknown *)&access_server);
        ReleaseSRWLockShared(&access_gate);
    }
    return result ? result : DefWindowProcW(hwnd, WM_GETOBJECT, wparam, lparam);
}

void tv_access_open(void)
{
    if (access_connected() || !window)
        return;
    // The multithreaded apartment also covers the window thread, and lets clients be answered
    // without either of our threads pumping for them.
    HRESULT started = CoInitializeEx(NULL, COINIT_MULTITHREADED);
    if (FAILED(started)) {
        fprintf(stderr,
                "blood bridge: screen reader support is unavailable (COM error 0x%08lx); "
                "the demo works without it\n",
                (unsigned long)started);
        return;
    }
    AcquireSRWLockExclusive(&access_lock);
    memset(&access_tree, 0, sizeof access_tree);
    ReleaseSRWLockExclusive(&access_lock);
    AcquireSRWLockExclusive(&access_gate);
    access_window = window;
    InterlockedExchange(&access_live, 1);
    ReleaseSRWLockExclusive(&access_gate);
}

// One `role<TAB>focused<TAB>selected<TAB>name` line. Returns 0 for a line that is not one.
static int access_parse(const char *line, size_t length, AccessNode *node)
{
    static const struct {
        const char *name;
        LONG role;
    } roles[] = {
        {"button", ROLE_SYSTEM_PUSHBUTTON},   {"entry", ROLE_SYSTEM_TEXT},
        {"listitem", ROLE_SYSTEM_LISTITEM},   {"menuitem", ROLE_SYSTEM_MENUITEM},
        {"tab", ROLE_SYSTEM_PAGETAB},         {"check", ROLE_SYSTEM_CHECKBUTTON},
        {"status", ROLE_SYSTEM_STATICTEXT},
    };
    const char *tab = memchr(line, '\t', length);
    if (!tab)
        return 0;
    size_t prefix = (size_t)(tab - line);
    // The two flags and their tabs take five bytes from the first tab.
    if (length - prefix < 5 || (tab[1] != '0' && tab[1] != '1') || tab[2] != '\t' ||
        (tab[3] != '0' && tab[3] != '1') || tab[4] != '\t')
        return 0;
    LONG role = 0;
    for (size_t i = 0; i < sizeof roles / sizeof roles[0]; i++) {
        if (strlen(roles[i].name) == prefix && memcmp(roles[i].name, line, prefix) == 0)
            role = roles[i].role;
    }
    const char *name = tab + 5;
    size_t bytes = length - prefix - 5;
    if (!role || bytes > ACCESS_NAME_BYTES)
        return 0;
    for (size_t i = 0; i < bytes; i++) {
        if ((unsigned char)name[i] < ' ' || name[i] == 0x7f)
            return 0;
    }
    if (bytes && !MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, name, (int)bytes, node->name,
                                      ACCESS_NAME_BYTES))
        return 0;
    node->role = role;
    node->focused = tab[1] == '1';
    node->selected = tab[3] == '1';
    return 1;
}

static int access_focused(const AccessTree *tree)
{
    for (int i = 0; i < tree->count; i++) {
        if (tree->nodes[i].focused)
            return i + 1;
    }
    return CHILDID_SELF;
}

static void access_notify(DWORD event, int child)
{
    NotifyWinEvent(event, access_window, OBJID_CLIENT, child);
}

// Called without the lock: a hook may read the tree from inside the notification.
static void access_announce(const AccessTree *before, const AccessTree *after)
{
    int reordered = before->count != after->count;
    for (int i = 0; !reordered && i < after->count; i++)
        reordered = before->nodes[i].role != after->nodes[i].role;
    if (reordered)
        access_notify(EVENT_OBJECT_REORDER, CHILDID_SELF);
    for (int i = 0; !reordered && i < after->count; i++) {
        const AccessNode *old = &before->nodes[i];
        const AccessNode *node = &after->nodes[i];
        if (wcscmp(old->name, node->name) != 0)
            access_notify(EVENT_OBJECT_NAMECHANGE, i + 1);
        if (old->focused != node->focused || old->selected != node->selected)
            access_notify(EVENT_OBJECT_STATECHANGE, i + 1);
        if (!old->selected && node->selected && node->role != ROLE_SYSTEM_CHECKBUTTON)
            access_notify(EVENT_OBJECT_SELECTION, i + 1);
    }
    int was = access_focused(before);
    int is = access_focused(after);
    // The same ID can come to stand for another element.
    if (was != is || (is != CHILDID_SELF &&
                      (reordered || wcscmp(before->nodes[is - 1].name, after->nodes[is - 1].name))))
        access_notify(EVENT_OBJECT_FOCUS, is);
}

void tv_access(const char *tree)
{
    // Owned by the Blood thread, and too large for comfort on its stack.
    static AccessTree before;
    static AccessTree after;
    if (!access_connected() || !tree)
        return;
    memset(&after, 0, sizeof after);
    while (*tree && after.count < ACCESS_NODES) {
        const char *end = strchr(tree, '\n');
        size_t length = end ? (size_t)(end - tree) : strlen(tree);
        AccessNode node = {0};
        if (access_parse(tree, length, &node))
            after.nodes[after.count++] = node;
        tree += length + (end != NULL);
    }
    AcquireSRWLockExclusive(&access_lock);
    before = access_tree;
    access_tree = after;
    ReleaseSRWLockExclusive(&access_lock);
    access_announce(&before, &after);
}

// Call before the window is destroyed; safe after a failed or missing open.
void tv_access_close(void)
{
    if (!access_connected())
        return;
    AcquireSRWLockExclusive(&access_gate);
    InterlockedExchange(&access_live, 0);
    ReleaseSRWLockExclusive(&access_gate);
    CoDisconnectObject((IUnknown *)&access_server, 0);
    CoUninitialize();
}
