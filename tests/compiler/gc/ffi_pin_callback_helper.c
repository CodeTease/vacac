#include "vaca_gc.h"

#include <stddef.h>
#include <stdint.h>

/* Defined by the Vaca program. C calls it only on the Vaca mutator thread,
 * after pinning `held`, so the reentered code may collect. */
extern int64_t vaca_callback_allocations(int64_t rounds);

static const char *held;

void native_callback_hold(const char *text) {
    held = text;
    vaca_gc_pin(held);
}

int64_t native_callback_drive(int64_t rounds) {
    int64_t total = 0;
    for (int64_t round = 0; round < rounds; ++round) {
        total += vaca_callback_allocations(8);
        /* Collect from native code too, then re-check the pinned bytes. */
        vaca_gc_collect();
        if (!held || held[0] != 'c' || held[9] != 'p') {
            return -1;
        }
    }
    return total;
}

const char *native_callback_held(void) {
    return held;
}

void native_callback_release(void) {
    vaca_gc_unpin(held);
    held = NULL;
}
