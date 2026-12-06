#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <unistd.h>

static void hold_history(int fd, const void *bytes, size_t count) {
    const char *endpoint = getenv("FELAN_HISTORY_FIXTURE_ENDPOINT");
    const char *path = getenv("FELAN_HISTORY_FIXTURE_GATE");
    const char *arm = getenv("FELAN_HISTORY_FIXTURE_ARM");
    const char operation[] = "\"op\":\"session.history\"";
    if (!endpoint || !path || !arm || !memmem(bytes, count, operation, sizeof operation - 1) ||
        !memmem(bytes, count, "\"cursor\":", 9) || access(arm, F_OK) != 0) return;
    struct sockaddr_un peer = {0};
    socklen_t length = sizeof peer;
    if (getpeername(fd, (struct sockaddr *)&peer, &length) != 0 || peer.sun_family != AF_UNIX ||
        strncmp(peer.sun_path, endpoint, sizeof peer.sun_path) != 0) return;
    struct sockaddr_un gate = {.sun_family = AF_UNIX};
    if (strlen(path) >= sizeof gate.sun_path) _exit(125);
    strcpy(gate.sun_path, path);
    int channel = socket(AF_UNIX, SOCK_STREAM, 0);
    if (channel < 0 || connect(channel, (struct sockaddr *)&gate, sizeof gate) != 0) _exit(125);
    const char *remaining = bytes;
    while (count) {
        ssize_t sent = write(channel, remaining, count);
        if (sent < 0 && errno == EINTR) continue;
        if (sent <= 0) _exit(125);
        remaining += sent;
        count -= (size_t)sent;
    }
    char release = 0;
    ssize_t received;
    do { received = read(channel, &release, 1); } while (received < 0 && errno == EINTR);
    if (received != 1 || release != 'y') _exit(125);
    close(channel);
}

static ssize_t gated_write(int fd, const void *bytes, size_t count) {
    hold_history(fd, bytes, count);
    return write(fd, bytes, count);
}

static ssize_t gated_send(int fd, const void *bytes, size_t count, int flags) {
    hold_history(fd, bytes, count);
    return send(fd, bytes, count, flags);
}

static ssize_t gated_writev(int fd, const struct iovec *iov, int count) {
    for (int i = 0; i < count; i++) hold_history(fd, iov[i].iov_base, iov[i].iov_len);
    return writev(fd, iov, count);
}

#define INTERPOSE(new, original) \
    __attribute__((used, section("__DATA,__interpose"))) \
    static const void *const redirect_##original[] = {(const void *)(new), (const void *)(original)}

INTERPOSE(gated_write, write);
INTERPOSE(gated_send, send);
INTERPOSE(gated_writev, writev);
