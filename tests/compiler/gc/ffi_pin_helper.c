#include "vaca_gc.h"

#include <stddef.h>
#include <stdint.h>

static const char *held;

void native_pin(const char *text) {
    held = text;
    vaca_gc_pin(held);
}

void native_pin_at(const char *text, int64_t offset) {
    held = text + offset;
    vaca_gc_pin(held);
}

const char *native_held(void) {
    return held;
}

void native_unpin(void) {
    vaca_gc_unpin(held);
    held = NULL;
}
