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

#ifdef __cplusplus
extern "C" {
#endif

void vaca_gc_pin(const void *address);
void vaca_gc_unpin(const void *address);

#ifdef __cplusplus
}
#endif

#endif /* VACA_GC_H */
