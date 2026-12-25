#include <stdio.h>
#include <stdlib.h>

#include "vaca_gc.h"

static void report_live_objects(void) {
    printf("objects_at_exit_probe=%lld\n",
           (long long)vaca_gc_stat(VACA_GC_STAT_OBJECT_COUNT));
}

void register_exit_probe(void) {
    atexit(report_live_objects);
}
