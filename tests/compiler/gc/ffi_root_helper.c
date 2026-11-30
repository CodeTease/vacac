#include "vaca_gc.h"

#include <stddef.h>

/* The Vaca side passes a pointer to a local vector handle; the helper copies
 * the handle itself into the C-owned aggregate before returning. */
typedef struct {
    const char *label;
    const void *vector;
} Held;

static Held held;
static vaca_gc_root *held_root;

static void scan_held(const void *address) {
    const Held *value = address;
    vaca_gc_mark_address(value->label);
    vaca_gc_mark_address(value->vector);
}

void native_root_hold(const char *label, const void *vector_slot) {
    held.label = label;
    held.vector = vector_slot ? *(const void *const *)vector_slot : NULL;
    held_root = vaca_gc_root_register(&held, scan_held);
}

const char *native_root_label(void) {
    return held.label;
}

const void *native_root_vector_slot(void) {
    return &held.vector;
}

void native_root_release(void) {
    vaca_gc_root_unregister(held_root);
    held_root = NULL;
    held.label = NULL;
    held.vector = NULL;
}
