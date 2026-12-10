#define _DEFAULT_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#ifdef __APPLE__
#include <malloc/malloc.h>
#else
#include <malloc.h>
#endif

struct sample {
    size_t live;
    size_t reserved;
};

static struct sample measure(void) {
#ifdef __APPLE__
    malloc_statistics_t stats = {0};
    malloc_zone_statistics(NULL, &stats);
    return (struct sample){stats.size_in_use, stats.size_allocated};
#else
    struct mallinfo2 stats = mallinfo2();
    return (struct sample){stats.uordblks + stats.hblkhd, stats.arena + stats.hblkhd};
#endif
}

static long long sqlite_memory(void) {
    long long (*memory_used)(void) = dlsym(RTLD_DEFAULT, "sqlite3_memory_used");
    return memory_used == NULL ? -1 : memory_used();
}

static size_t reclaim(void) {
#ifdef __APPLE__
    return malloc_zone_pressure_relief(NULL, 0);
#else
    return (size_t)malloc_trim(0);
#endif
}

static void *poll_samples(void *input) {
    const char *path = input;
    char output[4096], tmp[4096], previous[128] = "";
    if (snprintf(output, sizeof output, "%s.native", path) >= (int)sizeof output ||
        snprintf(tmp, sizeof tmp, "%s.tmp", output) >= (int)sizeof tmp) return NULL;
    for (;;) {
        char tag[128] = "";
        int fd = open(path, O_RDONLY);
        ssize_t size = fd < 0 ? -1 : read(fd, tag, sizeof tag - 1);
        if (fd >= 0) close(fd);
        if (size > 0 && strcmp(tag, previous) != 0) {
            strcpy(previous, tag);
            struct sample before = measure();
            size_t released = 0;
            double reclaim_ms = 0;
            if (strncmp(tag, "trim:", 5) == 0) {
                struct timespec start, end;
                clock_gettime(CLOCK_MONOTONIC, &start);
                released = reclaim();
                clock_gettime(CLOCK_MONOTONIC, &end);
                reclaim_ms = (end.tv_sec - start.tv_sec) * 1000.0 + (end.tv_nsec - start.tv_nsec) / 1000000.0;
            }
            struct sample after = measure();
            FILE *file = fopen(tmp, "w");
            if (file != NULL) {
                fprintf(file, "{\"tag\":\"%s\",\"live\":%zu,\"reserved\":%zu,\"afterLive\":%zu,\"afterReserved\":%zu,\"reclaimResult\":%zu,\"reclaimMs\":%.3f,\"sqliteLive\":%lld}\n",
                        tag, before.live, before.reserved, after.live, after.reserved, released, reclaim_ms, sqlite_memory());
                if (fclose(file) == 0) rename(tmp, output);
            }
        }
        usleep(30000);
    }
}

__attribute__((constructor)) static void start_probe(void) {
    const char *path = getenv("FELAN_MEMORY_PROBE");
    if (path == NULL || path[0] != '/') return;
    pthread_t thread;
    if (pthread_create(&thread, NULL, poll_samples, (void *)path) == 0) pthread_detach(thread);
}
