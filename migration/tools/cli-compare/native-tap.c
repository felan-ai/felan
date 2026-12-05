#include <errno.h>
#include <fcntl.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <unistd.h>

static _Atomic uint32_t connections[65536];
static _Atomic uint32_t next_connection;
static const char *endpoint;
static int output = -1;

__attribute__((constructor)) static void init(void) {
    endpoint = getenv("FELAN_CLI_COMPARE_TAP_ENDPOINT");
    const char *file = getenv("FELAN_CLI_COMPARE_TAP_FILE");
    if (!endpoint || !file) return;
    output = open(file, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (output < 0) _exit(125);
}

static uint32_t lookup(int fd) {
    if (fd < 0 || (size_t)fd >= sizeof connections / sizeof *connections) return 0;
    return atomic_load_explicit(&connections[fd], memory_order_relaxed);
}

static int tap_accept(int fd, struct sockaddr *address, socklen_t *size) {
    int accepted = accept(fd, address, size);
    if (accepted < 0 || output < 0) return accepted;
    int error = errno;
    struct sockaddr_un local = {0};
    socklen_t length = sizeof local;
    if (getsockname(fd, (struct sockaddr *)&local, &length) == 0 && local.sun_family == AF_UNIX &&
        strncmp(local.sun_path, endpoint, sizeof local.sun_path) == 0) {
        if ((size_t)accepted >= sizeof connections / sizeof *connections) _exit(125);
        uint32_t id = atomic_fetch_add_explicit(&next_connection, 1, memory_order_relaxed) + 1;
        atomic_store_explicit(&connections[accepted], id, memory_order_relaxed);
    }
    errno = error;
    return accepted;
}

static int tap_close(int fd) {
    if (lookup(fd)) atomic_store_explicit(&connections[fd], 0, memory_order_relaxed);
    return close(fd);
}

static void record(uint32_t connection, void *bytes, ssize_t count) {
    if (!connection || count <= 0) return;
    int error = errno;
    uint32_t header[] = {(uint32_t)getpid(), connection, (uint32_t)count};
    struct iovec record[] = {{header, sizeof header}, {bytes, (size_t)count}};
    ssize_t written;
    do { written = writev(output, record, 2); } while (written < 0 && errno == EINTR);
    if (written != (ssize_t)sizeof header + count) _exit(125);
    errno = error;
}

static ssize_t tap_read(int fd, void *buffer, size_t size) {
    uint32_t id = lookup(fd);
    ssize_t count = read(fd, buffer, size);
    record(id, buffer, count);
    return count;
}

static ssize_t tap_recv(int fd, void *buffer, size_t size, int flags) {
    uint32_t id = lookup(fd);
    ssize_t count = recv(fd, buffer, size, flags);
    if (!(flags & MSG_PEEK)) record(id, buffer, count);
    return count;
}

#define INTERPOSE(new, original) \
    __attribute__((used, section("__DATA,__interpose"))) \
    static const void *const redirect_##original[] = {(const void *)(new), (const void *)(original)}

INTERPOSE(tap_accept, accept);
INTERPOSE(tap_close, close);
INTERPOSE(tap_read, read);
INTERPOSE(tap_recv, recv);
