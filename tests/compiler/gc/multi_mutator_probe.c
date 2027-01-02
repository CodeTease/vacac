/* Two registered native mutators share the precise heap. The worker allocates
 * while main reaches safepoints, then main collects with both native roots
 * visible. After the worker detaches, only main's allocation may survive. */
#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>
#include <pthread.h>

#include "vaca_gc.h"

void vaca_gc_init(void (*globals)(const void *), int finalize);
void *vaca_gc_alloc(uint64_t size, void (*scan)(const void *));
_Noreturn void vaca_gc_exit(int status);

static _Atomic uintptr_t main_value;
static _Atomic uintptr_t worker_value;
static atomic_int phase;

static void scan_values(const void *address) {
    (void)address;
    vaca_gc_mark_address((const void *)atomic_load(&main_value));
    vaca_gc_mark_address((const void *)atomic_load(&worker_value));
}

static void *worker_main(void *argument) {
    (void)argument;
    vaca_gc_mutator_attach();
    atomic_store(&worker_value, (uintptr_t)vaca_gc_alloc(32, NULL));
    atomic_store(&phase, 1);
    while (atomic_load(&phase) == 1) {
        vaca_gc_safepoint();
    }
    atomic_store(&worker_value, (uintptr_t)vaca_gc_alloc(32, NULL));
    atomic_store(&phase, 2);
    vaca_gc_mutator_detach();
    return NULL;
}

int main(void) {
    vaca_gc_init(NULL, 1);
    vaca_gc_root *root = vaca_gc_root_register(&phase, scan_values);
    atomic_store(&main_value, (uintptr_t)vaca_gc_alloc(32, NULL));

    pthread_t worker;
    if (pthread_create(&worker, NULL, worker_main, NULL) != 0) {
        return 1;
    }
    while (atomic_load(&phase) == 0) {
        vaca_gc_safepoint();
    }
    vaca_gc_collect();
    if (vaca_gc_stat(VACA_GC_STAT_OBJECT_COUNT) != 2) {
        return 2;
    }

    atomic_store(&phase, 2);
    /* Exercise the same blocked state used by thread::join. A plain phase-2
     * store above also releases the worker from its safepoint loop. */
    while (atomic_load(&phase) != 2) {
        vaca_gc_safepoint();
    }
    vaca_gc_blocked_enter();
    pthread_join(worker, NULL);
    vaca_gc_blocked_exit();

    atomic_store(&worker_value, 0);
    vaca_gc_collect();
    if (vaca_gc_stat(VACA_GC_STAT_OBJECT_COUNT) != 1) {
        return 3;
    }
    atomic_store(&main_value, 0);
    vaca_gc_root_unregister(root);
    vaca_gc_collect();
    if (vaca_gc_stat(VACA_GC_STAT_OBJECT_COUNT) != 0) {
        return 4;
    }
    vaca_gc_exit(0);
}
