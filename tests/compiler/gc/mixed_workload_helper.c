#include "vaca_gc.h"

#include <stddef.h>
#include <stdint.h>
#include <string.h>

static const char *held;

void mixed_hold(const char *text) {
    held = text;
    vaca_gc_pin(held);
}

int64_t mixed_held_len(void) {
    return held ? (int64_t)strlen(held) : -1;
}

void mixed_unpin(void) {
    vaca_gc_unpin(held);
    held = NULL;
}
