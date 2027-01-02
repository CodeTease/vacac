/*
 * Native retention hooks for executables built with `vacac --gc=precise`.
 *
 * A precise-GC build moves neither managed allocations nor their addresses.
 * Native code may keep a managed address after a synchronous Vaca call only
 * after pinning the allocation that contains it, and must unpin it when done.
 * Native code that owns a struct or array of managed pointers can instead
 * register a root scanner and mark each field with vaca_gc_mark_address().
 * Pins prevent collection while Vaca runs; they do not preserve managed
 * addresses through Vaca's optional final heap drain. With --gc-finalize or GC
 * diagnostics the drain happens before libc process-exit handlers; otherwise
 * the heap is left for the OS to reclaim. Finish native cleanup before Vaca
 * shuts down rather than relying on either exit state.
 *
 * These functions exist only in precise-GC binaries. A --gc=off build does not
 * link them, so native code that references them must be rebuilt or
 * conditionally compiled to roll back to legacy mode. Pin, unpin, and root
 * registration calls are balanced and must run on registered Vaca mutator
 * threads, never on independent native or async-worker threads. Pinning has no
 * effect on stack addresses, literals, or native allocations. The header is C11
 * and C++ compatible.
 */
#ifndef VACA_GC_H
#define VACA_GC_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Opaque handle returned by vaca_gc_root_register(). */
typedef struct vaca_gc_root vaca_gc_root;

/* Called during each collection with the address passed to
 * vaca_gc_root_register(). The scanner must mark every managed pointer field
 * with vaca_gc_mark_address(). It must not allocate, collect, or change roots. */
typedef void (*vaca_gc_scan_fn)(const void *address);

/* Fields accepted by vaca_gc_stat(). Values are process-lifetime counters
 * except for the live size, object count, remembered-slot count, and young/old
 * byte counts, which are current gauges. */
enum {
    VACA_GC_STAT_LIVE_BYTES = 0,
    VACA_GC_STAT_OBJECT_COUNT = 1,
    VACA_GC_STAT_ALLOCATIONS = 2,
    VACA_GC_STAT_GROWTHS = 3,
    VACA_GC_STAT_COLLECTIONS = 4,
    VACA_GC_STAT_RECLAIMED = 5,
    VACA_GC_STAT_PEAK_BYTES = 6,
    VACA_GC_STAT_PAUSE_NANOSECONDS = 7,
    VACA_GC_STAT_MAX_PAUSE_NANOSECONDS = 8,
    VACA_GC_STAT_MINOR_COLLECTIONS = 9,
    VACA_GC_STAT_MAJOR_COLLECTIONS = 10,
    VACA_GC_STAT_PROMOTED_OBJECTS = 11,
    VACA_GC_STAT_REMEMBERED_SLOTS = 12,
    VACA_GC_STAT_YOUNG_BYTES = 13,
    VACA_GC_STAT_OLD_BYTES = 14,
    VACA_GC_STAT_INCREMENTAL_SLICES = 15,
    VACA_GC_STAT_ADDRESS_INDEX_BUILDS = 16,
    VACA_GC_STAT_BASE_INDEX_BUILDS = 17
};

void vaca_gc_pin(const void *address);
void vaca_gc_unpin(const void *address);
void vaca_gc_collect(void);
int64_t vaca_gc_stat(int64_t field);

/* Runtime mutator registration and cooperative collection protocol. The main
 * thread is attached by vaca_gc_init; spawned Vaca threads attach before any
 * generated code and detach with empty root stacks. Blocking runtime waits use
 * blocked_enter/exit so another mutator can collect while they are suspended. */
void vaca_gc_mutator_attach(void);
void vaca_gc_mutator_detach(void);
void vaca_gc_safepoint(void);
void vaca_gc_blocked_enter(void);
void vaca_gc_blocked_exit(void);

/* Register a C-owned aggregate as a GC root. The address and scanner must stay
 * valid until vaca_gc_root_unregister() is called, and the scanner must mark the
 * aggregate's managed fields with vaca_gc_mark_address(). Returns a handle used
 * to unregister the root; registration does not pin the marked allocations.
 * A NULL handle is ignored, so a release path may be called when no root is
 * registered and a re-registration may drop the previous handle first. */
vaca_gc_root *vaca_gc_root_register(const void *address, vaca_gc_scan_fn scan);
void vaca_gc_root_unregister(vaca_gc_root *root);

/* Mark the managed allocation containing address, if any, as reachable for the
 * current collection. This is only valid inside a root scanner. */
void vaca_gc_mark_address(const void *address);

/* Temporarily root the managed pointer stored in *slot for the duration of a
 * native helper call. Pushes and pops are balanced and must run on the mutator
 * thread. The slot address must stay valid until the matching pop. */
void vaca_gc_push_root(const void **slot);
void vaca_gc_pop_root(void);

/* Notify the collector after native code writes a managed pointer into a
 * managed object's payload. The argument may be any address inside the object;
 * the collector rescans that object before the next collection. Writes into
 * C-owned storage that has a registered scanner do not need this call. */
void vaca_gc_write_barrier(const void *address);

/* Cooperative-task hooks used by each Vaca thread's bundled executor. Suspended
 * frame chains remain valid on their private coroutine stacks and are registered
 * as roots until the task resumes or completes. Native root scopes must be empty
 * at a context switch. */
void *vaca_gc_coroutine_suspend(void);
void vaca_gc_coroutine_resume(void *suspended);
vaca_gc_root *vaca_gc_coroutine_register(void **frames_slot);
void vaca_gc_coroutine_unregister(vaca_gc_root *root);

#ifdef __cplusplus
}
#endif

#endif /* VACA_GC_H */
