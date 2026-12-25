/*
 * Verifies the precise-GC small-object free lists.
 *
 * A one-byte payload must fit in the first size class, a released allocation
 * must be reused by the next allocation of the same class, and a rooted batch
 * of allocations must be served from blocks released by an earlier collection.
 * The arrays are native roots so the same checks hold when VACA_GC_STRESS=1
 * collects before every allocation.
 */
#include <stddef.h>
#include <stdint.h>

#include "vaca_gc.h"

void vaca_gc_init(void (*globals)(const void *), int finalize);
void *vaca_gc_alloc(uint64_t size, void (*scan)(const void *));
_Noreturn void vaca_gc_exit(int status);

enum { COUNT = 64 };

typedef struct {
    uintptr_t *values;
    size_t count;
} AddressRoot;

static uintptr_t released[COUNT + 1];
static uintptr_t batch[COUNT];
static AddressRoot released_root = {released, COUNT + 1};
static AddressRoot batch_root = {batch, COUNT};

static void scan_addresses(const void *address) {
    const AddressRoot *root = address;
    for (size_t i = 0; i < root->count; ++i) {
        vaca_gc_mark_address((const void *)root->values[i]);
    }
}

static int contains(const uintptr_t *values, size_t count, uintptr_t value) {
    for (size_t i = 0; i < count; ++i) {
        if (values[i] == value) {
            return 1;
        }
    }
    return 0;
}

int main(void) {
    vaca_gc_init(NULL, 1);

    unsigned char *first = vaca_gc_alloc(1, NULL);
    int64_t short_live = vaca_gc_stat(VACA_GC_STAT_LIVE_BYTES);
    /* The 48-byte header plus a one-byte payload rounds into the 64-byte
     * class. A header of 64 bytes or more would overflow this bound. */
    if (short_live < 1 || short_live > 64) {
        return 1;
    }

    vaca_gc_collect();
    if (vaca_gc_stat(VACA_GC_STAT_OBJECT_COUNT) != 0) {
        return 2;
    }
    if (vaca_gc_stat(VACA_GC_STAT_LIVE_BYTES) != 0) {
        return 3;
    }

    unsigned char *reused = vaca_gc_alloc(1, NULL);
    if (reused != first) {
        return 4;
    }
    if (vaca_gc_stat(VACA_GC_STAT_LIVE_BYTES) != short_live) {
        return 5;
    }

    released[0] = (uintptr_t)reused;
    vaca_gc_root *released_handle = vaca_gc_root_register(&released_root, scan_addresses);
    for (size_t i = 1; i <= COUNT; ++i) {
        released[i] = (uintptr_t)vaca_gc_alloc(1, NULL);
    }
    vaca_gc_root_unregister(released_handle);
    vaca_gc_collect();
    if (vaca_gc_stat(VACA_GC_STAT_OBJECT_COUNT) != 0) {
        return 6;
    }

    vaca_gc_root *batch_handle = vaca_gc_root_register(&batch_root, scan_addresses);
    for (size_t i = 0; i < COUNT; ++i) {
        batch[i] = (uintptr_t)vaca_gc_alloc(1, NULL);
        if (!contains(released, COUNT + 1, batch[i])) {
            return 7;
        }
        if (contains(batch, i, batch[i])) {
            return 8;
        }
    }
    if (vaca_gc_stat(VACA_GC_STAT_LIVE_BYTES) != short_live * COUNT) {
        return 9;
    }
    vaca_gc_root_unregister(batch_handle);

    /* Drain the live batch and free every slab so leak checkers see a clean
     * process. The summary still reports the 64 objects that were live. */
    vaca_gc_exit(0);
}
