/*
 * Native write into a managed vector element. The collector must rescan the
 * containing old object before the next minor collection.
 */
#include "vaca_gc.h"

void native_store(const char **slot, const char *value) {
    *slot = value;
    vaca_gc_write_barrier(slot);
}
