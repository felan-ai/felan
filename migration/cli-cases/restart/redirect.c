#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>

static int fixture_connect(int fd, const struct sockaddr *address, socklen_t length) {
    const char *endpoint = getenv("C7_ENDPOINT");
    const char *gate = getenv("C7_GATE");
    if (endpoint && gate && address && address->sa_family == AF_UNIX) {
        const struct sockaddr_un *source = (const struct sockaddr_un *)address;
        struct sockaddr_un target = {0};
        if (strncmp(source->sun_path, endpoint, sizeof source->sun_path) == 0 && strlen(gate) < sizeof target.sun_path) {
            target.sun_family = AF_UNIX;
            strcpy(target.sun_path, gate);
            target.sun_len = (unsigned char)(offsetof(struct sockaddr_un, sun_path) + strlen(gate));
            return connect(fd, (const struct sockaddr *)&target, target.sun_len);
        }
    }
    return connect(fd, address, length);
}

__attribute__((used, section("__DATA,__interpose")))
static const void *const redirect_connect[] = {(const void *)fixture_connect, (const void *)connect};
