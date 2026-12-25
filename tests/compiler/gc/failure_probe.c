/*
 * Deterministic allocator-failure probe for the precise-GC runtime.
 *
 * The runtime is compiled with -Dmalloc=test_malloc (and the same for calloc,
 * realloc, and free) so this file can fail one allocation and exercise the
 * collector's fatal-diagnostic paths without exhausting the test machine.
 */
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "vaca_gc.h"

static int malloc_fail_at = -1;
static int calloc_fail_at = -1;
static int realloc_fail_at = -1;
static int malloc_calls;
static int calloc_calls;
static int realloc_calls;

static int fail_now(int *calls, int fail_at) {
    ++*calls;
    return fail_at >= 0 && *calls == fail_at;
}

void *test_malloc(size_t size) {
    if (fail_now(&malloc_calls, malloc_fail_at)) {
        return NULL;
    }
    return malloc(size);
}

void *test_calloc(size_t count, size_t size) {
    if (fail_now(&calloc_calls, calloc_fail_at)) {
        return NULL;
    }
    return calloc(count, size);
}

void *test_realloc(void *pointer, size_t size) {
    if (fail_now(&realloc_calls, realloc_fail_at)) {
        return NULL;
    }
    return realloc(pointer, size);
}

void test_free(void *pointer) {
    free(pointer);
}

/* Only used to register a native root in the root-registration failure case. */
static void noop_scan(const void *address) {
    (void)address;
}

/* Declared by runtime/gc.c; the native public header only covers retention
 * hooks, not the compiler-generated allocation ABI. */
void vaca_gc_init(void (*globals)(const void *), int finalize);
void *vaca_gc_alloc(uint64_t size, void (*scan)(const void *));

int main(int argc, char **argv) {
    if (argc != 2) {
        return 2;
    }
    if (!strcmp(argv[1], "allocation")) {
        malloc_fail_at = 1;
    } else if (!strcmp(argv[1], "metadata")) {
        calloc_fail_at = 1;
    } else if (!strcmp(argv[1], "address-index")) {
        // The managed allocation consumes the first malloc; the lazily built
        // interior-address tree consumes the second.
        malloc_fail_at = 2;
    } else if (!strcmp(argv[1], "root")) {
        calloc_fail_at = 1;
    } else {
        return 2;
    }

    vaca_gc_init(NULL, 1);
    if (!strcmp(argv[1], "allocation")) {
        (void)vaca_gc_alloc(64, NULL);
    } else if (!strcmp(argv[1], "metadata")) {
        // The lazy base-address table is the first metadata table allocated
        // for this object; pinning it forces the build.
        unsigned char *object = vaca_gc_alloc(64, NULL);
        vaca_gc_pin(object);
    } else if (!strcmp(argv[1], "address-index")) {
        unsigned char *object = vaca_gc_alloc(64, NULL);
        vaca_gc_pin(object + 1);
    } else {
        static int root_storage;
        (void)vaca_gc_root_register(&root_storage, noop_scan);
    }
    return 0;
}
