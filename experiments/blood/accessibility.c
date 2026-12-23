// The demo's read-only AT-SPI tree: an application object with one flat level of children, rebuilt
// from the semantic lines of tv_access. A private thread owns the bus connection and the tree, so a
// slow or missing accessibility bus never holds up the player. Nothing happens unless
// GTV_BLOOD_A11Y_BUS names an accessibility bus.
#define _POSIX_C_SOURCE 200809L

#include "player_host.h"

#include <gio/gio.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define NODE_LIMIT 48
#define NAME_LIMIT 128
// Larger than the longest tree within both limits.
#define TREE_BYTES 8192

#define TREE_PATH "/org/a11y/atspi/accessible"
#define ROOT_PATH TREE_PATH "/root"
#define NULL_PATH "/org/a11y/atspi/null"
#define ACCESSIBLE "org.a11y.atspi.Accessible"
#define APPLICATION "org.a11y.atspi.Application"
#define REGISTRY "org.a11y.atspi.Registry"
#define SOCKET "org.a11y.atspi.Socket"
#define OBJECT_EVENTS "org.a11y.atspi.Event.Object"
#define APP_NAME "ghost-tv Blood player"

// AtspiRole and AtspiStateType values, so the build does not need the at-spi2 headers.
enum {
    ROLE_CHECK_BOX = 7,
    ROLE_LIST_ITEM = 32,
    ROLE_MENU_ITEM = 35,
    ROLE_PAGE_TAB = 37,
    ROLE_BUTTON = 43,
    ROLE_STATUS_BAR = 54,
    ROLE_APPLICATION = 75,
    ROLE_ENTRY = 79,
};
enum {
    STATE_CHECKED = 4,
    STATE_ENABLED = 8,
    STATE_FOCUSABLE = 11,
    STATE_FOCUSED = 12,
    STATE_SELECTABLE = 22,
    STATE_SELECTED = 23,
    STATE_SENSITIVE = 24,
    STATE_SHOWING = 25,
    STATE_SINGLE_LINE = 26,
    STATE_VISIBLE = 30,
    STATE_CHECKABLE = 41,
};

typedef struct {
    const char *wire;
    const char *name;
    uint32_t role;
} Role;

static const Role roles[] = {
    {"button", "button", ROLE_BUTTON},          {"entry", "entry", ROLE_ENTRY},
    {"listitem", "list item", ROLE_LIST_ITEM},  {"menuitem", "menu item", ROLE_MENU_ITEM},
    {"tab", "page tab", ROLE_PAGE_TAB},         {"check", "check box", ROLE_CHECK_BOX},
    {"status", "status bar", ROLE_STATUS_BAR},
};

// Zeroed before it is filled, so whole trees can be compared with memcmp.
typedef struct {
    const Role *role;
    int focused;
    int selected;
    char name[NAME_LIMIT + 1];
} Node;

typedef struct {
    int count;
    Node nodes[NODE_LIMIT];
} Tree;

static const char interfaces_xml[] =
    "<node>"
    " <interface name='" ACCESSIBLE "'>"
    "  <property name='Name' type='s' access='read'/>"
    "  <property name='Description' type='s' access='read'/>"
    "  <property name='Parent' type='(so)' access='read'/>"
    "  <property name='ChildCount' type='i' access='read'/>"
    "  <property name='Locale' type='s' access='read'/>"
    "  <property name='AccessibleId' type='s' access='read'/>"
    "  <property name='HelpText' type='s' access='read'/>"
    "  <method name='GetChildAtIndex'>"
    "   <arg type='i' direction='in'/><arg type='(so)' direction='out'/>"
    "  </method>"
    "  <method name='GetChildren'><arg type='a(so)' direction='out'/></method>"
    "  <method name='GetIndexInParent'><arg type='i' direction='out'/></method>"
    "  <method name='GetRelationSet'><arg type='a(ua(so))' direction='out'/></method>"
    "  <method name='GetRole'><arg type='u' direction='out'/></method>"
    "  <method name='GetRoleName'><arg type='s' direction='out'/></method>"
    "  <method name='GetLocalizedRoleName'><arg type='s' direction='out'/></method>"
    "  <method name='GetState'><arg type='au' direction='out'/></method>"
    "  <method name='GetAttributes'><arg type='a{ss}' direction='out'/></method>"
    "  <method name='GetApplication'><arg type='(so)' direction='out'/></method>"
    "  <method name='GetInterfaces'><arg type='as' direction='out'/></method>"
    " </interface>"
    " <interface name='" APPLICATION "'>"
    "  <property name='ToolkitName' type='s' access='read'/>"
    "  <property name='Version' type='s' access='read'/>"
    "  <property name='ToolkitVersion' type='s' access='read'/>"
    "  <property name='AtspiVersion' type='s' access='read'/>"
    "  <property name='Id' type='i' access='readwrite'/>"
    "  <method name='GetLocale'>"
    "   <arg type='u' direction='in'/><arg type='s' direction='out'/>"
    "  </method>"
    " </interface>"
    "</node>";

// Main thread.
static GThread *thread;
static GMainContext *context;
static GMainLoop *loop;
static GCancellable *cancellable;
static char *address;
static Tree sent;

// The handoff between the threads.
static GMutex lock;
static Tree pending;
static int apply_queued;

// Accessibility thread.
static Tree tree;
static GDBusNodeInfo *node_info;
static GDBusConnection *connection;
static char *parent_name;
static char *parent_path;
static int32_t application_id;
static int embedded;

// Children are numbered from 1 in user data; 0 is the root.
static const Node *child_of(gpointer data)
{
    int index = GPOINTER_TO_INT(data) - 1;
    return index >= 0 && index < tree.count ? &tree.nodes[index] : NULL;
}

static void child_path(int index, char *out, size_t capacity)
{
    snprintf(out, capacity, TREE_PATH "/%d", index);
}

static GVariant *reference(const char *path)
{
    return g_variant_new("(so)", g_dbus_connection_get_unique_name(connection), path);
}

static GVariant *parent_reference(int root)
{
    if (!root)
        return reference(ROOT_PATH);
    if (parent_name)
        return g_variant_new("(so)", parent_name, parent_path);
    return g_variant_new("(so)", "", NULL_PATH);
}

static GVariant *state_set(const Node *node)
{
    uint64_t states = UINT64_C(1) << STATE_ENABLED | UINT64_C(1) << STATE_SENSITIVE |
                      UINT64_C(1) << STATE_SHOWING | UINT64_C(1) << STATE_VISIBLE;
    if (node) {
        uint32_t role = node->role->role;
        if (role != ROLE_STATUS_BAR)
            states |= UINT64_C(1) << STATE_FOCUSABLE;
        if (node->focused)
            states |= UINT64_C(1) << STATE_FOCUSED;
        if (role == ROLE_ENTRY)
            states |= UINT64_C(1) << STATE_SINGLE_LINE;
        if (role == ROLE_CHECK_BOX) {
            states |= UINT64_C(1) << STATE_CHECKABLE;
            if (node->selected)
                states |= UINT64_C(1) << STATE_CHECKED;
        } else {
            if (role == ROLE_LIST_ITEM || role == ROLE_MENU_ITEM || role == ROLE_PAGE_TAB ||
                node->selected)
                states |= UINT64_C(1) << STATE_SELECTABLE;
            if (node->selected)
                states |= UINT64_C(1) << STATE_SELECTED;
        }
    }
    uint32_t words[2] = {(uint32_t)states, (uint32_t)(states >> 32)};
    return g_variant_new_fixed_array(G_VARIANT_TYPE_UINT32, words, 2, sizeof words[0]);
}

static void method_call(GDBusConnection *bus, const char *sender, const char *path,
                        const char *interface, const char *method, GVariant *arguments,
                        GDBusMethodInvocation *invocation, gpointer data)
{
    (void)bus;
    (void)sender;
    (void)path;
    int root = GPOINTER_TO_INT(data) == 0;
    const Node *node = child_of(data);
    if (!root && !node) {
        g_dbus_method_invocation_return_error_literal(
            invocation, G_DBUS_ERROR, G_DBUS_ERROR_UNKNOWN_OBJECT, "this object is gone");
        return;
    }
    if (strcmp(interface, APPLICATION) == 0) {
        // GetLocale, its only method.
        g_dbus_method_invocation_return_value(invocation, g_variant_new("(s)", "en_US.UTF-8"));
        return;
    }

    GVariant *result = NULL;
    if (strcmp(method, "GetChildAtIndex") == 0) {
        int32_t index;
        g_variant_get(arguments, "(i)", &index);
        if (root && index >= 0 && index < tree.count) {
            char child[64];
            child_path(index, child, sizeof child);
            result = reference(child);
        } else {
            result = g_variant_new("(so)", "", NULL_PATH);
        }
    } else if (strcmp(method, "GetChildren") == 0) {
        GVariantBuilder children;
        g_variant_builder_init(&children, G_VARIANT_TYPE("a(so)"));
        for (int i = 0; root && i < tree.count; i++) {
            char child[64];
            child_path(i, child, sizeof child);
            g_variant_builder_add_value(&children, reference(child));
        }
        result = g_variant_builder_end(&children);
    } else if (strcmp(method, "GetIndexInParent") == 0) {
        result = g_variant_new_int32(root ? -1 : GPOINTER_TO_INT(data) - 1);
    } else if (strcmp(method, "GetRelationSet") == 0) {
        result = g_variant_new_array(G_VARIANT_TYPE("(ua(so))"), NULL, 0);
    } else if (strcmp(method, "GetRole") == 0) {
        result = g_variant_new_uint32(root ? ROLE_APPLICATION : node->role->role);
    } else if (strcmp(method, "GetRoleName") == 0 ||
               strcmp(method, "GetLocalizedRoleName") == 0) {
        result = g_variant_new_string(root ? "application" : node->role->name);
    } else if (strcmp(method, "GetState") == 0) {
        result = state_set(node);
    } else if (strcmp(method, "GetAttributes") == 0) {
        result = g_variant_new_array(G_VARIANT_TYPE("{ss}"), NULL, 0);
    } else if (strcmp(method, "GetApplication") == 0) {
        result = reference(ROOT_PATH);
    } else {
        const char *names[] = {ACCESSIBLE, APPLICATION};
        result = g_variant_new_strv(names, root ? 2 : 1);
    }
    g_dbus_method_invocation_return_value(invocation, g_variant_new_tuple(&result, 1));
}

static GVariant *get_property(GDBusConnection *bus, const char *sender, const char *path,
                              const char *interface, const char *property, GError **error,
                              gpointer data)
{
    (void)bus;
    (void)sender;
    (void)path;
    int root = GPOINTER_TO_INT(data) == 0;
    const Node *node = child_of(data);
    if (!root && !node) {
        g_set_error_literal(error, G_DBUS_ERROR, G_DBUS_ERROR_UNKNOWN_OBJECT,
                            "this object is gone");
        return NULL;
    }
    if (strcmp(interface, APPLICATION) == 0) {
        if (strcmp(property, "Id") == 0)
            return g_variant_new_int32(application_id);
        if (strcmp(property, "ToolkitName") == 0)
            return g_variant_new_string("Blood");
        if (strcmp(property, "AtspiVersion") == 0)
            return g_variant_new_string("2.1");
        return g_variant_new_string("0.0.19");
    }
    if (strcmp(property, "Name") == 0)
        return g_variant_new_string(root ? APP_NAME : node->name);
    if (strcmp(property, "Parent") == 0)
        return parent_reference(root);
    if (strcmp(property, "ChildCount") == 0)
        return g_variant_new_int32(root ? tree.count : 0);
    if (strcmp(property, "Locale") == 0)
        return g_variant_new_string("en_US.UTF-8");
    return g_variant_new_string("");
}

// The registry numbers each application it embeds; nothing else is writable.
static gboolean set_property(GDBusConnection *bus, const char *sender, const char *path,
                             const char *interface, const char *property, GVariant *value,
                             GError **error, gpointer data)
{
    (void)bus;
    (void)sender;
    (void)path;
    (void)interface;
    (void)property;
    (void)error;
    (void)data;
    application_id = g_variant_get_int32(value);
    return TRUE;
}

static const GDBusInterfaceVTable object_vtable = {
    .method_call = method_call,
    .get_property = get_property,
    .set_property = set_property,
};

static char **enumerate_nodes(GDBusConnection *bus, const char *sender, const char *path,
                              gpointer data)
{
    (void)bus;
    (void)sender;
    (void)path;
    (void)data;
    char **names = g_new0(char *, (size_t)tree.count + 2);
    names[0] = g_strdup("root");
    for (int i = 0; i < tree.count; i++)
        names[i + 1] = g_strdup_printf("%d", i);
    return names;
}

// The user data for a node name, or -1 when there is no such object.
static int node_data(const char *node)
{
    if (!node)
        return -1;
    if (strcmp(node, "root") == 0)
        return 0;
    for (int i = 0; i < tree.count; i++) {
        char name[16];
        snprintf(name, sizeof name, "%d", i);
        if (strcmp(node, name) == 0)
            return i + 1;
    }
    return -1;
}

static GDBusInterfaceInfo **introspect_node(GDBusConnection *bus, const char *sender,
                                            const char *path, const char *node, gpointer data)
{
    (void)bus;
    (void)sender;
    (void)path;
    (void)data;
    int found = node_data(node);
    if (found < 0)
        return NULL;
    GDBusInterfaceInfo **infos = g_new0(GDBusInterfaceInfo *, 3);
    infos[0] = g_dbus_interface_info_ref(
        g_dbus_node_info_lookup_interface(node_info, ACCESSIBLE));
    if (found == 0)
        infos[1] = g_dbus_interface_info_ref(
            g_dbus_node_info_lookup_interface(node_info, APPLICATION));
    return infos;
}

static const GDBusInterfaceVTable *dispatch_node(GDBusConnection *bus, const char *sender,
                                                 const char *path, const char *interface,
                                                 const char *node, gpointer *out_data,
                                                 gpointer data)
{
    (void)bus;
    (void)sender;
    (void)path;
    (void)interface;
    (void)data;
    int found = node_data(node);
    if (found < 0)
        return NULL;
    *out_data = GINT_TO_POINTER(found);
    return &object_vtable;
}

static const GDBusSubtreeVTable subtree_vtable = {
    .enumerate = enumerate_nodes,
    .introspect = introspect_node,
    .dispatch = dispatch_node,
};

static void emit(const char *path, const char *signal, const char *detail, int32_t value,
                 GVariant *any)
{
    GVariantBuilder properties;
    g_variant_builder_init(&properties, G_VARIANT_TYPE("a{sv}"));
    // A closed bus only loses the event.
    g_dbus_connection_emit_signal(connection, NULL, path, OBJECT_EVENTS, signal,
                                  g_variant_new("(siiva{sv})", detail, value, 0, any, &properties),
                                  NULL);
}

static void emit_state(int index, const char *state, int value)
{
    char path[64];
    child_path(index, path, sizeof path);
    emit(path, "StateChanged", state, value, g_variant_new_int32(0));
}

static void emit_child(int index, const char *change)
{
    char path[64];
    child_path(index, path, sizeof path);
    emit(ROOT_PATH, "ChildrenChanged", change, index, reference(path));
}

static const char *selection_state(const Node *node)
{
    return node->role->role == ROLE_CHECK_BOX ? "checked" : "selected";
}

// Objects are positions, so another name or role in the same position is another control.
static int replaced(const Node *before, const Node *after)
{
    return before->role != after->role || strcmp(before->name, after->name) != 0;
}

// Losses go out before gains, so a reader never sees two focused objects.
static void announce(const Tree *old)
{
    for (int i = 0; i < old->count; i++) {
        const Node *before = &old->nodes[i];
        const Node *after = i < tree.count ? &tree.nodes[i] : NULL;
        if (before->focused && (!after || !after->focused || replaced(before, after)))
            emit_state(i, "focused", 0);
        if (before->selected && (!after || !after->selected || before->role != after->role))
            emit_state(i, selection_state(before), 0);
    }
    for (int i = old->count - 1; i >= tree.count; i--)
        emit_child(i, "remove");
    for (int i = old->count; i < tree.count; i++)
        emit_child(i, "add");
    for (int i = 0; i < old->count && i < tree.count; i++) {
        const Node *before = &old->nodes[i];
        const Node *after = &tree.nodes[i];
        char path[64];
        child_path(i, path, sizeof path);
        if (before->role != after->role)
            emit(path, "PropertyChange", "accessible-role", 0,
                 g_variant_new_uint32(after->role->role));
        if (strcmp(before->name, after->name) != 0)
            emit(path, "PropertyChange", "accessible-name", 0,
                 g_variant_new_string(after->name));
    }
    for (int i = 0; i < tree.count; i++) {
        const Node *before = i < old->count ? &old->nodes[i] : NULL;
        const Node *after = &tree.nodes[i];
        if (after->selected && (!before || !before->selected || before->role != after->role))
            emit_state(i, selection_state(after), 1);
        if (after->focused && (!before || !before->focused || replaced(before, after)))
            emit_state(i, "focused", 1);
    }
}

static gboolean apply_pending(gpointer data)
{
    (void)data;
    static Tree old;
    old = tree;
    g_mutex_lock(&lock);
    tree = pending;
    apply_queued = 0;
    g_mutex_unlock(&lock);
    if (connection)
        announce(&old);
    return G_SOURCE_REMOVE;
}

static void embed_done(GObject *source, GAsyncResult *result, gpointer data)
{
    (void)data;
    // The registry is optional: clients can still reach the objects by bus name.
    GVariant *reply = g_dbus_connection_call_finish(G_DBUS_CONNECTION(source), result, NULL);
    if (!reply)
        return;
    g_free(parent_name);
    g_free(parent_path);
    g_variant_get(reply, "((so))", &parent_name, &parent_path);
    embedded = 1;
    g_variant_unref(reply);
}

static void registry_appeared(GDBusConnection *bus, const char *name, const char *owner,
                              gpointer data)
{
    (void)name;
    (void)owner;
    (void)data;
    GVariant *plug = reference(ROOT_PATH);
    g_dbus_connection_call(bus, REGISTRY, ROOT_PATH, SOCKET, "Embed",
                           g_variant_new_tuple(&plug, 1), G_VARIANT_TYPE("((so))"),
                           G_DBUS_CALL_FLAGS_NO_AUTO_START, 2000, cancellable, embed_done, NULL);
}

static void registry_vanished(GDBusConnection *bus, const char *name, gpointer data)
{
    (void)bus;
    (void)name;
    (void)data;
    embedded = 0;
    g_clear_pointer(&parent_name, g_free);
    g_clear_pointer(&parent_path, g_free);
}

static void unembed(void)
{
    GVariant *plug = reference(ROOT_PATH);
    GVariant *reply = g_dbus_connection_call_sync(
        connection, REGISTRY, ROOT_PATH, SOCKET, "Unembed", g_variant_new_tuple(&plug, 1), NULL,
        G_DBUS_CALL_FLAGS_NO_AUTO_START, 200, NULL, NULL);
    if (reply)
        g_variant_unref(reply);
}

static void name_lost(GDBusConnection *bus, const char *name, gpointer data)
{
    (void)bus;
    (void)name;
    (void)data;
    fprintf(stderr, "blood accessibility: could not own the player's bus name; "
                    "clients can still find it through the registry\n");
}

static void serve(void)
{
    GError *error = NULL;
    connection = g_dbus_connection_new_for_address_sync(
        address,
        G_DBUS_CONNECTION_FLAGS_AUTHENTICATION_CLIENT |
            G_DBUS_CONNECTION_FLAGS_MESSAGE_BUS_CONNECTION,
        NULL, cancellable, &error);
    if (!connection) {
        if (!g_error_matches(error, G_IO_ERROR, G_IO_ERROR_CANCELLED))
            fprintf(stderr, "blood accessibility: cannot reach the accessibility bus; "
                            "the player works without screen reader support\n");
        g_clear_error(&error);
        return;
    }

    node_info = g_dbus_node_info_new_for_xml(interfaces_xml, &error);
    guint subtree = 0;
    if (node_info)
        subtree = g_dbus_connection_register_subtree(connection, TREE_PATH, &subtree_vtable,
                                                     G_DBUS_SUBTREE_FLAGS_NONE, NULL, NULL,
                                                     &error);
    if (subtree) {
        // The tree is in place before the name tells clients to look.
        apply_pending(NULL);
        char name[64];
        snprintf(name, sizeof name, "org.ghosttv.Blood.p%ld", (long)getpid());
        guint owner = g_bus_own_name_on_connection(
            connection, name, G_BUS_NAME_OWNER_FLAGS_DO_NOT_QUEUE, NULL, name_lost, NULL, NULL);
        guint watch = g_bus_watch_name_on_connection(connection, REGISTRY,
                                                     G_BUS_NAME_WATCHER_FLAGS_NONE,
                                                     registry_appeared, registry_vanished, NULL,
                                                     NULL);
        g_main_loop_run(loop);
        g_bus_unwatch_name(watch);
        if (embedded)
            unembed();
        g_bus_unown_name(owner);
        g_dbus_connection_unregister_subtree(connection, subtree);
    } else {
        fprintf(stderr, "blood accessibility: cannot publish the accessibility tree; "
                        "the player works without screen reader support\n");
        g_clear_error(&error);
    }

    g_dbus_connection_close_sync(connection, NULL, NULL);
    g_clear_object(&connection);
    // Lets cancelled calls and removed registrations finish before their state is reset.
    while (g_main_context_iteration(context, FALSE)) {
    }
    g_clear_pointer(&node_info, g_dbus_node_info_unref);
    g_clear_pointer(&parent_name, g_free);
    g_clear_pointer(&parent_path, g_free);
    embedded = 0;
    application_id = 0;
}

static gpointer run(gpointer data)
{
    (void)data;
    g_main_context_push_thread_default(context);
    serve();
    g_main_context_pop_thread_default(context);
    return NULL;
}

// Attaches rather than invokes: an unowned context would run the callback on the caller's thread.
static void queue(GSourceFunc function)
{
    GSource *source = g_idle_source_new();
    g_source_set_priority(source, G_PRIORITY_DEFAULT);
    g_source_set_callback(source, function, NULL, NULL);
    g_source_attach(source, context);
    g_source_unref(source);
}

static gboolean quit(gpointer data)
{
    (void)data;
    g_main_loop_quit(loop);
    return G_SOURCE_REMOVE;
}

static void release(void)
{
    g_clear_pointer(&loop, g_main_loop_unref);
    g_clear_pointer(&context, g_main_context_unref);
    g_clear_object(&cancellable);
    g_clear_pointer(&address, g_free);
}

void tv_access_open(void)
{
    if (thread)
        return;
    const char *value = getenv("GTV_BLOOD_A11Y_BUS");
    address = value && *value ? g_strdup(value) : NULL;
    // Nothing the player starts later should inherit it.
    unsetenv("GTV_BLOOD_A11Y_BUS");
    if (!address)
        return;

    memset(&tree, 0, sizeof tree);
    memset(&sent, 0, sizeof sent);
    memset(&pending, 0, sizeof pending);
    apply_queued = 0;
    context = g_main_context_new();
    loop = g_main_loop_new(context, FALSE);
    cancellable = g_cancellable_new();
    GError *error = NULL;
    thread = g_thread_try_new("blood-a11y", run, NULL, &error);
    if (!thread) {
        fprintf(stderr, "blood accessibility: cannot start its thread; "
                        "the player works without screen reader support\n");
        g_clear_error(&error);
        release();
    }
}

// One "role<TAB>focused<TAB>selected<TAB>name<LF>" line into `node`; returns the next line or NULL.
static const char *parse_line(const char *line, const char *end, Node *node)
{
    const char *stop = memchr(line, '\n', (size_t)(end - line));
    if (!stop)
        return NULL;
    const char *tab = memchr(line, '\t', (size_t)(stop - line));
    if (!tab || stop - tab < 5)
        return NULL;
    size_t length = (size_t)(tab - line);
    for (size_t i = 0; i < sizeof roles / sizeof roles[0]; i++)
        if (strlen(roles[i].wire) == length && memcmp(roles[i].wire, line, length) == 0)
            node->role = &roles[i];
    if (!node->role || (tab[1] != '0' && tab[1] != '1') || tab[2] != '\t' ||
        (tab[3] != '0' && tab[3] != '1') || tab[4] != '\t')
        return NULL;
    node->focused = tab[1] == '1';
    node->selected = tab[3] == '1';

    const char *name = tab + 5;
    size_t size = (size_t)(stop - name);
    if (size > NAME_LIMIT || !g_utf8_validate(name, (gssize)size, NULL))
        return NULL;
    for (const char *at = name; at < stop; at = g_utf8_next_char(at))
        if (g_unichar_iscntrl(g_utf8_get_char(at)))
            return NULL;
    memcpy(node->name, name, size);
    return stop + 1;
}

static int parse(const char *text, Tree *out)
{
    memset(out, 0, sizeof *out);
    size_t length = strnlen(text, TREE_BYTES + 1);
    if (length > TREE_BYTES)
        return -1;
    const char *end = text + length;
    while (text < end) {
        if (out->count == NODE_LIMIT)
            return -1;
        text = parse_line(text, end, &out->nodes[out->count]);
        if (!text)
            return -1;
        out->count++;
    }
    return 0;
}

void tv_access(const char *wire)
{
    if (!thread || !wire)
        return;
    static Tree next;
    if (parse(wire, &next) != 0) {
        // The text stays out of the log: it is screen content.
        fprintf(stderr, "blood accessibility: ignored a malformed tree; "
                        "screen readers keep the previous one\n");
        return;
    }
    if (memcmp(&next, &sent, sizeof next) == 0)
        return;
    // Copies the zeroed padding too, which the comparison above reads.
    memcpy(&sent, &next, sizeof sent);

    g_mutex_lock(&lock);
    pending = next;
    int schedule = !apply_queued;
    apply_queued = 1;
    g_mutex_unlock(&lock);
    if (schedule)
        queue(apply_pending);
}

void tv_access_close(void)
{
    if (!thread)
        return;
    g_cancellable_cancel(cancellable);
    queue(quit);
    g_thread_join(thread);
    thread = NULL;
    release();
}
