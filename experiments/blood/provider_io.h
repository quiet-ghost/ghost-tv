// The player's end of the provider helper's socket: one datagram per message, and at most one
// passed pipe. Included by bridge.c only, from the main thread, which owns `display` and
// `demo_mode`.
#ifndef TV_PROVIDER_IO_H
#define TV_PROVIDER_IO_H

#include <fcntl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>

#define PROVIDER_PACKET 24576
// Room to receive, and so close, descriptors a message should not carry.
#define PROVIDER_FDS 8

static int provider_fd = -1;
static int provider_pipe = -1;
// Stays set after a disconnect, so demo media never stands in for provider media.
static int provider_mode;

static void provider_drop_pipe(void)
{
    if (provider_pipe >= 0) {
        close(provider_pipe);
        provider_pipe = -1;
    }
}

static void provider_disconnect(void)
{
    provider_drop_pipe();
    if (provider_fd >= 0) {
        close(provider_fd);
        provider_fd = -1;
    }
}

static void provider_close(void)
{
    provider_disconnect();
    provider_mode = 0;
}

// Only an unnamed, connected socketpair qualifies; a socket with a path could belong to anyone.
static int private_socket(int fd)
{
    int domain = 0;
    int type = 0;
    socklen_t domain_length = sizeof domain;
    socklen_t type_length = sizeof type;
    struct sockaddr_un peer;
    socklen_t peer_length = sizeof peer;
    return getsockopt(fd, SOL_SOCKET, SO_DOMAIN, &domain, &domain_length) == 0 &&
           domain == AF_UNIX && getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &type_length) == 0 &&
           type == SOCK_SEQPACKET &&
           getpeername(fd, (struct sockaddr *)&peer, &peer_length) == 0 &&
           peer_length == sizeof(sa_family_t);
}

int32_t tv_provider_open(int32_t fd)
{
    if (!display || !demo_mode || provider_mode || fd < 3 || !private_socket(fd)) {
        fprintf(stderr, "blood bridge: cannot use the provider connection; providers stay off; "
                        "start them with ./run --providers --allow-network\n");
        return -1;
    }
    int status = fcntl(fd, F_GETFL);
    if (status < 0 || fcntl(fd, F_SETFL, status | O_NONBLOCK) < 0 ||
        fcntl(fd, F_SETFD, FD_CLOEXEC) < 0) {
        fprintf(stderr, "blood bridge: cannot prepare the provider connection; providers stay off; "
                        "restart the player\n");
        return -1;
    }
    provider_fd = fd;
    provider_mode = 1;
    return 0;
}

int32_t tv_provider_send(const uint8_t *bytes, size_t length)
{
    if (provider_fd < 0 || !bytes || length == 0 || length > PROVIDER_PACKET ||
        memchr(bytes, '\0', length))
        return -1;
    ssize_t sent;
    do
        sent = send(provider_fd, bytes, length, MSG_NOSIGNAL | MSG_DONTWAIT);
    while (sent < 0 && errno == EINTR);
    return sent == (ssize_t)length ? 0 : -1;
}

static int read_only_pipe(int fd)
{
    struct stat info;
    int flags = fcntl(fd, F_GETFL);
    return flags >= 0 && (flags & O_ACCMODE) == O_RDONLY && fstat(fd, &info) == 0 &&
           S_ISFIFO(info.st_mode);
}

// Returns the message's length, 0 if there is nothing to act on, or -1 once disconnected.
int32_t tv_provider_read(uint8_t *out, size_t capacity)
{
    if (provider_fd < 0 || !out || capacity == 0)
        return -1;
    struct iovec part = {.iov_base = out,
                         .iov_len = capacity < PROVIDER_PACKET ? capacity : PROVIDER_PACKET};
    union {
        struct cmsghdr align;
        unsigned char bytes[CMSG_SPACE(PROVIDER_FDS * sizeof(int))];
    } control;
    struct msghdr message = {.msg_iov = &part,
                             .msg_iovlen = 1,
                             .msg_control = control.bytes,
                             .msg_controllen = sizeof control.bytes};
    ssize_t got;
    do
        got = recvmsg(provider_fd, &message, MSG_DONTWAIT | MSG_CMSG_CLOEXEC);
    while (got < 0 && errno == EINTR);
    if (got < 0) {
        if (errno == EAGAIN || errno == EWOULDBLOCK)
            return 0;
        provider_disconnect();
        return -1;
    }

    int passed = -1;
    size_t count = 0;
    for (struct cmsghdr *item = CMSG_FIRSTHDR(&message); item;
         item = CMSG_NXTHDR(&message, item)) {
        if (item->cmsg_level != SOL_SOCKET || item->cmsg_type != SCM_RIGHTS)
            continue;
        size_t carried = (item->cmsg_len - CMSG_LEN(0)) / sizeof(int);
        for (size_t i = 0; i < carried; i++) {
            int fd;
            memcpy(&fd, CMSG_DATA(item) + i * sizeof fd, sizeof fd);
            if (count++ == 0)
                passed = fd;
            else
                close(fd);
        }
    }
    if (got == 0 && count == 0) {
        provider_disconnect();
        return -1;
    }

    // A pipe belongs to the message it came with, so an unclaimed one is stale by now.
    provider_drop_pipe();
    int damaged = (message.msg_flags & (MSG_TRUNC | MSG_CTRUNC)) != 0;
    int live = got >= 2 && out[0] == 'L' && out[1] == '\t';
    // A live message without a usable pipe still arrives, so the player can report the failure.
    if (live && !damaged && count == 1 && passed >= 3 && read_only_pipe(passed))
        provider_pipe = passed;
    else if (passed >= 0)
        close(passed);
    return damaged ? 0 : (int32_t)got;
}

// The caller owns the returned descriptor.
int32_t tv_provider_pipe(void)
{
    int fd = provider_pipe;
    provider_pipe = -1;
    return fd;
}

// Level triggered: it repeats until tv_provider_read takes the message or sees the hangup.
static int provider_event(void)
{
    if (provider_fd < 0)
        return TV_NONE;
    struct pollfd ready = {.fd = provider_fd, .events = POLLIN};
    return poll(&ready, 1, 0) > 0 && ready.revents ? TV_PROVIDER : TV_NONE;
}

#endif
