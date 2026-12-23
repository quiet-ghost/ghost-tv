// Opt-in storage for the demo's profile: opaque bytes, one writer, replaced atomically.
// Nothing here logs, so a path or the profile's contents never reach the output.
#if !defined(_WIN32)
// For O_PATH, which passes through a parent that may be entered but not listed.
#define _GNU_SOURCE
#elif !defined(WIN32_LEAN_AND_MEAN)
#define WIN32_LEAN_AND_MEAN
#endif

#include "player_host.h"

#include <string.h>

#define PROFILE_LIMIT 32768
#define PROFILE_VARIABLE "GTV_BLOOD_PROFILE"
#define SCHEME_VARIABLE "GTV_BLOOD_SCHEME"

static int32_t read_state(uint8_t *out, size_t capacity);

// What state.txt held when opened or last saved. An editor or a newer player may ignore the
// lock, and its change must not be overwritten.
static uint8_t seen[PROFILE_LIMIT];
static int32_t seen_length;

static void remember(const uint8_t *bytes, size_t length)
{
    memcpy(seen, bytes, length);
    seen_length = (int32_t)length;
}

// A file that appeared, vanished or can no longer be read safely counts as changed.
static int state_unchanged(void)
{
    static uint8_t current[PROFILE_LIMIT];
    int32_t length = read_state(current, sizeof current);
    return length == seen_length && memcmp(current, seen, (size_t)length) == 0;
}

#ifdef _WIN32

#include <stdio.h>
#include <stdlib.h>
#include <wchar.h>
#include <windows.h>

#define WIDE_(text) L##text
#define WIDE(text) WIDE_(text)

// Short enough that the file names added to it stay under MAX_PATH.
enum { PATH_LIMIT = 230 };

// The folder handle pins the path; the unshared lock handle keeps other players out.
static HANDLE folder = INVALID_HANDLE_VALUE;
static HANDLE guard = INVALID_HANDLE_VALUE;
static wchar_t state_path[MAX_PATH];
static wchar_t temp_path[MAX_PATH];

// The CRT keeps its own copy of the environment beside the process's.
static void forget(const char *name, const wchar_t *wide_name)
{
    _putenv_s(name, "");
    SetEnvironmentVariableW(wide_name, NULL);
}

int32_t tv_system_dark(void)
{
    wchar_t scheme[8];
    DWORD length = GetEnvironmentVariableW(WIDE(SCHEME_VARIABLE), scheme, 8);
    forget(SCHEME_VARIABLE, WIDE(SCHEME_VARIABLE));
    return !(length == 5 && wcscmp(scheme, L"light") == 0);
}

void tv_profile_close(void)
{
    if (guard != INVALID_HANDLE_VALUE)
        CloseHandle(guard);
    if (folder != INVALID_HANDLE_VALUE)
        CloseHandle(folder);
    guard = INVALID_HANDLE_VALUE;
    folder = INVALID_HANDLE_VALUE;
}

static int profile_held(void)
{
    return guard != INVALID_HANDLE_VALUE;
}

static int separator(wchar_t c)
{
    return c == L'\\' || c == L'/';
}

// Only a plain drive path, with no component that Windows would quietly rewrite.
static int valid_path(const wchar_t *path)
{
    int drive = (path[0] >= L'A' && path[0] <= L'Z') || (path[0] >= L'a' && path[0] <= L'z');
    if (!drive || path[1] != L':' || !separator(path[2]))
        return 0;
    const wchar_t *name = path + 3;
    for (;;) {
        size_t length = 0;
        for (; name[length] && !separator(name[length]); length++) {
            if (name[length] < 32 || wcschr(L"<>:\"|?*", name[length]))
                return 0;
        }
        // This also rejects "." and "..".
        if (length == 0 || name[length - 1] == L'.' || name[length - 1] == L' ')
            return 0;
        if (!name[length])
            return wcscmp(name, L"ghost-tv-blood-demo") == 0;
        name += length + 1;
    }
}

static int plain_directory(DWORD attributes)
{
    return attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY) &&
           !(attributes & FILE_ATTRIBUTE_REPARSE_POINT);
}

// Walks from the drive root, creating what is missing and refusing junctions and links.
static int make_folders(wchar_t *path)
{
    for (wchar_t *end = path + 3;; end++) {
        wchar_t here = *end;
        if (here && !separator(here))
            continue;
        *end = L'\0';
        DWORD attributes = GetFileAttributesW(path);
        if (attributes == INVALID_FILE_ATTRIBUTES && GetLastError() == ERROR_FILE_NOT_FOUND &&
            (CreateDirectoryW(path, NULL) || GetLastError() == ERROR_ALREADY_EXISTS))
            attributes = GetFileAttributesW(path);
        *end = here;
        if (!plain_directory(attributes))
            return -1;
        if (!here)
            return 0;
    }
}

static int plain_file(HANDLE file, BY_HANDLE_FILE_INFORMATION *info)
{
    return GetFileInformationByHandle(file, info) &&
           !(info->dwFileAttributes &
             (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)) &&
           info->nNumberOfLinks == 1;
}

static int32_t read_state(uint8_t *out, size_t capacity)
{
    HANDLE file = CreateFileW(state_path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING,
                              FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    if (file == INVALID_HANDLE_VALUE)
        return GetLastError() == ERROR_FILE_NOT_FOUND ? 0 : -2;
    BY_HANDLE_FILE_INFORMATION info;
    int32_t result = -2;
    if (plain_file(file, &info) && info.nFileSizeHigh == 0 && info.nFileSizeLow > 0 &&
        info.nFileSizeLow <= PROFILE_LIMIT && info.nFileSizeLow <= capacity) {
        DWORD got = 0;
        if (ReadFile(file, out, info.nFileSizeLow, &got, NULL) && got == info.nFileSizeLow)
            result = (int32_t)got;
    }
    CloseHandle(file);
    return result;
}

static int32_t open_profile(uint8_t *out, size_t capacity)
{
    wchar_t path[PATH_LIMIT];
    DWORD length = GetEnvironmentVariableW(WIDE(PROFILE_VARIABLE), path, PATH_LIMIT);
    forget(PROFILE_VARIABLE, WIDE(PROFILE_VARIABLE));
    if (length == 0)
        return -1;
    if (length >= PATH_LIMIT || !valid_path(path) || make_folders(path) < 0)
        return -2;

    folder = CreateFileW(path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL,
                         OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                         NULL);
    BY_HANDLE_FILE_INFORMATION info;
    if (folder == INVALID_HANDLE_VALUE || !GetFileInformationByHandle(folder, &info) ||
        !plain_directory(info.dwFileAttributes))
        return -2;

    wchar_t lock_path[MAX_PATH];
    swprintf(lock_path, MAX_PATH, L"%ls\\state.lock", path);
    swprintf(state_path, MAX_PATH, L"%ls\\state.txt", path);
    swprintf(temp_path, MAX_PATH, L"%ls\\state.tmp", path);
    guard = CreateFileW(lock_path, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_ALWAYS,
                        FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    if (guard == INVALID_HANDLE_VALUE || !plain_file(guard, &info))
        return -2;
    return read_state(out, capacity);
}

static int replace_state(const uint8_t *bytes, size_t length)
{
    DWORD attributes = GetFileAttributesW(state_path);
    if (attributes == INVALID_FILE_ATTRIBUTES) {
        if (GetLastError() != ERROR_FILE_NOT_FOUND)
            return -1;
    } else if (attributes & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_DIRECTORY |
                             FILE_ATTRIBUTE_REPARSE_POINT)) {
        return -1;
    }
    // The lock makes this name ours; deleting a link removes the link, not its target.
    if (!DeleteFileW(temp_path) && GetLastError() != ERROR_FILE_NOT_FOUND)
        return -1;
    HANDLE file = CreateFileW(temp_path, GENERIC_WRITE, 0, NULL, CREATE_NEW,
                              FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    if (file == INVALID_HANDLE_VALUE)
        return -1;
    DWORD written = 0;
    int ok = WriteFile(file, bytes, (DWORD)length, &written, NULL) && written == length &&
             FlushFileBuffers(file);
    ok = CloseHandle(file) && ok;
    // A virus scanner can hold either file for a moment. Compared before every attempt.
    for (int attempt = 0; ok && attempt < 5 && state_unchanged(); attempt++) {
        if (MoveFileExW(temp_path, state_path,
                        MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH))
            return 0;
        DWORD error = GetLastError();
        if (error != ERROR_ACCESS_DENIED && error != ERROR_SHARING_VIOLATION)
            break;
        Sleep(20);
    }
    DeleteFileW(temp_path);
    return -1;
}

#else

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>

enum { PATH_LIMIT = 4096 };

// The folder stays open, so later writes cannot be redirected by changing the path.
static int folder = -1;
static int guard = -1;

int32_t tv_system_dark(void)
{
    const char *scheme = getenv(SCHEME_VARIABLE);
    int32_t dark = !scheme || strcmp(scheme, "light") != 0;
    unsetenv(SCHEME_VARIABLE);
    return dark;
}

void tv_profile_close(void)
{
    // Closing the lock file releases the lock.
    if (guard >= 0)
        close(guard);
    if (folder >= 0)
        close(folder);
    guard = -1;
    folder = -1;
}

static int profile_held(void)
{
    return guard >= 0;
}

static int valid_path(const char *path)
{
    if (path[0] != '/')
        return 0;
    const char *name = path + 1;
    for (;;) {
        size_t length = strcspn(name, "/");
        if (length == 0 || (length == 1 && name[0] == '.') ||
            (length == 2 && name[0] == '.' && name[1] == '.'))
            return 0;
        if (!name[length])
            return strcmp(name, "ghost-tv-blood-demo") == 0;
        name += length + 1;
    }
}

static int trusted_folder(int directory, int last)
{
    struct stat info;
    if (fstat(directory, &info) < 0)
        return 0;
    if (last)
        return info.st_uid == geteuid() && !(info.st_mode & (S_IWGRP | S_IWOTH));
    // A shared parent such as /tmp is safe only while others cannot rename our entries.
    return (info.st_uid == 0 || info.st_uid == geteuid()) &&
           (!(info.st_mode & S_IWOTH) || (info.st_mode & S_ISVTX));
}

// Walks from the root, creating what is missing and following no link. Cuts `path` apart.
static int open_folder(char *path)
{
    const int flags = O_PATH | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC;
    int parent = open("/", flags);
    char *name = path + 1;
    while (parent >= 0) {
        char *slash = strchr(name, '/');
        if (slash)
            *slash = '\0';
        int child = openat(parent, name, flags);
        if (child < 0 && errno == ENOENT &&
            (mkdirat(parent, name, 0700) == 0 || errno == EEXIST))
            child = openat(parent, name, flags);
        close(parent);
        if (child < 0)
            break;
        if (!trusted_folder(child, !slash)) {
            close(child);
            break;
        }
        if (!slash) {
            // An O_PATH descriptor cannot be synced after a rename.
            int result = openat(child, ".", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
            close(child);
            return result;
        }
        parent = child;
        name = slash + 1;
    }
    return -1;
}

static int plain_file(int file)
{
    struct stat info;
    return fstat(file, &info) == 0 && S_ISREG(info.st_mode) && info.st_uid == geteuid() &&
           info.st_nlink == 1;
}

static int32_t read_state(uint8_t *out, size_t capacity)
{
    // Nonblocking, so that a planted pipe cannot hang the player.
    int file = openat(folder, "state.txt", O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
    if (file < 0)
        return errno == ENOENT ? 0 : -2;
    struct stat info;
    int32_t result = -2;
    if (plain_file(file) && fstat(file, &info) == 0 && info.st_size > 0 &&
        info.st_size <= PROFILE_LIMIT && (size_t)info.st_size <= capacity) {
        size_t size = (size_t)info.st_size;
        size_t done = 0;
        while (done < size) {
            ssize_t got = read(file, out + done, size - done);
            if (got < 0 && errno == EINTR)
                continue;
            if (got <= 0)
                break;
            done += (size_t)got;
        }
        if (done == size)
            result = (int32_t)size;
    }
    close(file);
    return result;
}

static int32_t open_profile(uint8_t *out, size_t capacity)
{
    const char *value = getenv(PROFILE_VARIABLE);
    char path[PATH_LIMIT];
    size_t length = value ? strlen(value) : 0;
    if (length > 0 && length < sizeof path)
        memcpy(path, value, length + 1);
    // mpv and anything it starts must not learn where the settings are.
    unsetenv(PROFILE_VARIABLE);
    if (length == 0)
        return -1;
    if (length >= sizeof path || !valid_path(path))
        return -2;

    folder = open_folder(path);
    if (folder < 0)
        return -2;
    guard = openat(folder, "state.lock", O_RDWR | O_CREAT | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC,
                   0600);
    if (guard < 0 || !plain_file(guard) || flock(guard, LOCK_EX | LOCK_NB) < 0)
        return -2;
    return read_state(out, capacity);
}

static int replace_state(const uint8_t *bytes, size_t length)
{
    struct stat info;
    if (fstatat(folder, "state.txt", &info, AT_SYMLINK_NOFOLLOW) == 0) {
        // A rename would replace a read-only file, or a link put there since the read.
        if (!S_ISREG(info.st_mode) || info.st_uid != geteuid() || !(info.st_mode & S_IWUSR))
            return -1;
    } else if (errno != ENOENT) {
        return -1;
    }
    // The lock makes this name ours; unlinking never follows a link.
    if (unlinkat(folder, "state.tmp", 0) < 0 && errno != ENOENT)
        return -1;
    int file = openat(folder, "state.tmp", O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
                      0600);
    if (file < 0)
        return -1;
    size_t done = 0;
    while (done < length) {
        ssize_t put = write(file, bytes + done, length - done);
        if (put < 0 && errno == EINTR)
            continue;
        if (put <= 0)
            break;
        done += (size_t)put;
    }
    int ok = done == length && fsync(file) == 0;
    ok = close(file) == 0 && ok;
    // Compared last, to leave another writer as little time as possible.
    if (ok && state_unchanged() && renameat(folder, "state.tmp", folder, "state.txt") == 0) {
        // The new file is already in place, so a failed sync is not a failed write.
        (void)fsync(folder);
        return 0;
    }
    unlinkat(folder, "state.tmp", 0);
    return -1;
}

#endif

int32_t tv_profile_read(uint8_t *out, size_t capacity)
{
    if (profile_held())
        return -2;
    int32_t result = open_profile(out, capacity);
    // Without a good read nothing may be written, so the lock is not kept either.
    if (result < 0)
        tv_profile_close();
    else
        remember(out, (size_t)result);
    return result;
}

int32_t tv_profile_write(const uint8_t *bytes, size_t length)
{
    if (!profile_held() || !bytes || length == 0 || length > PROFILE_LIMIT)
        return -1;
    int result = replace_state(bytes, length);
    if (result == 0)
        remember(bytes, length);
    return result;
}
