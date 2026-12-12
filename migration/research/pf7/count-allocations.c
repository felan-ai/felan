#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>

struct allocation {
    void *ptr;
    size_t size;
};

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static struct allocation *allocations;
static size_t capacity, used, live;

static size_t bucket(void *ptr, size_t count) {
    uint64_t bits = (uintptr_t)ptr >> 4;
    bits ^= bits >> 27;
    return (bits * UINT64_C(0x9e3779b97f4a7c15) >> 32) & (count - 1);
}

static size_t next(size_t index) {
    return (index + 1) & (capacity - 1);
}

static void put(struct allocation row) {
    size_t index = bucket(row.ptr, capacity);
    while (allocations[index].ptr != NULL) index = next(index);
    allocations[index] = row;
}

static void grow(void) {
    struct allocation *old = allocations;
    size_t previous = capacity;
    capacity = capacity == 0 ? 1024 : capacity * 2;
    allocations = mmap(NULL, capacity * sizeof(*allocations), PROT_READ | PROT_WRITE,
                       MAP_ANON | MAP_PRIVATE, -1, 0);
    if (allocations == MAP_FAILED) abort();
    if (old == NULL) return;
    for (size_t i = 0; i < previous; i++) {
        if (old[i].ptr != NULL) put(old[i]);
    }
    munmap(old, previous * sizeof(*old));
}

static void record(void *ptr, size_t size) {
    if (ptr == NULL) return;
    if (used >= capacity / 2) grow();
    put((struct allocation){ptr, size});
    used++;
    live += size;
}

static void forget(void *ptr) {
    if (ptr == NULL || capacity == 0) return;
    size_t hole = bucket(ptr, capacity), mask = capacity - 1;
    while (allocations[hole].ptr != ptr) {
        if (allocations[hole].ptr == NULL) return;
        hole = next(hole);
    }
    live -= allocations[hole].size;
    used--;
    for (size_t scan = next(hole); allocations[scan].ptr != NULL; scan = next(scan)) {
        size_t home = bucket(allocations[scan].ptr, capacity);
        if (((hole - home) & mask) < ((scan - home) & mask)) {
            allocations[hole] = allocations[scan];
            hole = scan;
        }
    }
    allocations[hole] = (struct allocation){0};
}

static void *count_malloc(size_t size) {
    void *ptr = malloc(size);
    pthread_mutex_lock(&lock);
    record(ptr, size);
    pthread_mutex_unlock(&lock);
    return ptr;
}

static void *count_calloc(size_t count, size_t size) {
    void *ptr = calloc(count, size);
    pthread_mutex_lock(&lock);
    record(ptr, count * size);
    pthread_mutex_unlock(&lock);
    return ptr;
}

static void count_free(void *ptr) {
    pthread_mutex_lock(&lock);
    forget(ptr);
    pthread_mutex_unlock(&lock);
    free(ptr);
}

static void *count_realloc(void *ptr, size_t size) {
    pthread_mutex_lock(&lock);
    void *replacement = realloc(ptr, size);
    if (replacement != NULL) {
        forget(ptr);
        record(replacement, size);
    }
    pthread_mutex_unlock(&lock);
    return replacement;
}

static int count_posix_memalign(void **ptr, size_t align, size_t size) {
    int status = posix_memalign(ptr, align, size);
    if (status == 0) {
        pthread_mutex_lock(&lock);
        record(*ptr, size);
        pthread_mutex_unlock(&lock);
    }
    return status;
}

static char *sample_live(const char *name) {
    if (strcmp(name, "FELAN_STORE_ALLOCATOR_BYTES") != 0) return getenv(name);
    static _Thread_local char result[32];
    pthread_mutex_lock(&lock);
    size_t sample = live;
    pthread_mutex_unlock(&lock);
    snprintf(result, sizeof(result), "%zu", sample);
    return result;
}

#define INTERPOSE(hook, original) \
    __attribute__((used, section("__DATA,__interpose"))) \
    static const void *const interpose_##original[2] = {(const void *)&hook, (const void *)&original};

INTERPOSE(count_malloc, malloc)
INTERPOSE(count_calloc, calloc)
INTERPOSE(count_free, free)
INTERPOSE(count_realloc, realloc)
INTERPOSE(count_posix_memalign, posix_memalign)
INTERPOSE(sample_live, getenv)
