/*
 * Native retention hooks for executables built with `vacac --gc=precise`.
 *
 * A precise-GC build moves neither managed allocations nor their addresses.
 * Native code may keep a managed address after a synchronous Vaca call only
 * after pinning the allocation that contains it, and must unpin it when done.
 *
 * These functions exist only in precise-GC binaries. Pin and unpin calls are
 * balanced and must run on the single Vaca mutator thread. Pinning has no
 * effect on stack addresses, literals, or native allocations. The header is
 * C11 and C++ compatible.
 */
#ifndef VACA_GC_H
#define VACA_GC_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Fields accepted by vaca_gc_stat(). Values are process-lifetime counters
 * except for the live size and object count. */
enum {
    VACA_GC_STAT_LIVE_BYTES = 0,
    VACA_GC_STAT_OBJECT_COUNT = 1,
    VACA_GC_STAT_ALLOCATIONS = 2,
    VACA_GC_STAT_GROWTHS = 3,
    VACA_GC_STAT_COLLECTIONS = 4,
    VACA_GC_STAT_RECLAIMED = 5,
    VACA_GC_STAT_PEAK_BYTES = 6,
    VACA_GC_STAT_PAUSE_NANOSECONDS = 7,
    VACA_GC_STAT_MAX_PAUSE_NANOSECONDS = 8
};

void vaca_gc_pin(const void *address);
void vaca_gc_unpin(const void *address);
void vaca_gc_collect(void);
int64_t vaca_gc_stat(int64_t field);

#ifdef __cplusplus
}
#endif

#endif /* VACA_GC_H */
