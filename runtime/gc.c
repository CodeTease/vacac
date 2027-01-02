/* Multi-mutator tracing with cooperative stop-the-world collections. Allocation,
 * growth, and explicit collection can collect. The LLVM backend emits typed
 * scanners and links this file in --gc=precise mode. The heap is non-moving:
 * generational promotion only relabels objects. */
#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <inttypes.h>
#include <pthread.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "vaca_gc.h"

typedef void (*Scanner)(const void *);
typedef void (*Finalizer)(void *);

typedef struct {
    const void *address;
    Scanner scan;
} Root;

typedef struct Frame {
    struct Frame *previous;
    const Root *roots;
    uint64_t count;
} Frame;

/* Growable native buffers and managed values returned by the allocator must
 * remain visible while another mutator stops this thread. */
typedef struct RootScope {
    struct RootScope *previous;
    const void **slot;
} RootScope;

typedef enum {
    MUTATOR_RUNNING,
    MUTATOR_SAFEPOINT,
    MUTATOR_BLOCKED,
    MUTATOR_EXITING
} MutatorState;

typedef struct Object Object;

typedef struct Mutator {
    pthread_t thread;
    struct Mutator *next;
    Frame **frames_slot;
    RootScope **root_scopes_slot;
    MutatorState state;
    unsigned heap_depth, barrier_depth, world_depth;
    Object *allocation_result;
    Object *protected[2];
} Mutator;

/* Native code may register C-owned aggregates whose fields point into the
 * managed heap. The scanner callback marks each managed field. */
struct vaca_gc_root {
    struct vaca_gc_root *next;
    const void *address;
    vaca_gc_scan_fn scan;
};

/* The mark bit shares the pin word so the header stays 48 bytes: list link,
 * scanner, payload size, element count (inline-vector pin metadata for vector
 * headers), element stride or native finalizer for finalizable objects, and
 * pins/flags. */
struct Object {
    struct Object *next;
    Scanner scan;
    size_t size, count, stride;
    size_t pins_and_flags;
    _Alignas(max_align_t) unsigned char data[];
};

_Static_assert(offsetof(Object, data) % _Alignof(max_align_t) == 0,
               "GC object payload must preserve maximum alignment");

#define OBJECT_MARKED ((size_t)1 << 0)
#define OBJECT_OLD ((size_t)1 << 1)
#define OBJECT_GRAY ((size_t)1 << 2)
#define OBJECT_ELEMENT_SCAN ((size_t)1 << 3)
#define OBJECT_DIRTY ((size_t)1 << 4)
#define OBJECT_RESCAN ((size_t)1 << 5)
#define OBJECT_WEAK_SLOT ((size_t)1 << 6)
/* Old objects on the live list carry the current sweep epoch. Flipping
 * it when detaching that list identifies pending objects in constant time. */
#define OBJECT_SWEEP_EPOCH ((size_t)1 << 7)
#define OBJECT_VECTOR ((size_t)1 << 8)
#define OBJECT_FINALIZER ((size_t)1 << 9)
#define OBJECT_PIN_UNIT ((size_t)1 << 10)
#define OBJECT_PIN_SHIFT 10
#define OBJECT_PIN_MAX (SIZE_MAX / OBJECT_PIN_UNIT)
#define OBJECT_FLAG_MASK \
    (OBJECT_MARKED | OBJECT_OLD | OBJECT_GRAY | OBJECT_ELEMENT_SCAN \
     | OBJECT_DIRTY | OBJECT_RESCAN | OBJECT_WEAK_SLOT | OBJECT_SWEEP_EPOCH \
     | OBJECT_VECTOR | OBJECT_FINALIZER)

static size_t object_pin_count(const Object *object) {
    return object->pins_and_flags >> OBJECT_PIN_SHIFT;
}

#define VECTOR_INLINE_BYTES 32
#define VECTOR_INLINE_CAPACITY(stride) \
    ((stride) && (stride) <= VECTOR_INLINE_BYTES \
         ? VECTOR_INLINE_BYTES / (stride) : 0)
/* Vector headers reuse Object.count for inline-pin metadata: the low byte
 * holds the frozen inline slot count and the remaining bits hold the number
 * of native pins into the inline generation. */
#define VECTOR_FROZEN_BITS 8
#define VECTOR_FROZEN_MASK (((size_t)1 << VECTOR_FROZEN_BITS) - 1)
#define VECTOR_PIN_UNIT ((size_t)1 << VECTOR_FROZEN_BITS)
#define VECTOR_PIN_MAX (SIZE_MAX / VECTOR_PIN_UNIT)

_Static_assert(VECTOR_INLINE_BYTES <= VECTOR_FROZEN_MASK,
               "frozen inline slot count must fit in its metadata field");

/* The first three fields are also read directly by generated LLVM code.
 * The owning Object's stride field holds the vector element stride. */
typedef struct {
    unsigned char *data;
    uint64_t length, capacity;
    Scanner scan_element;
} Vector;

/* Only vectors whose elements fit inline carry this extension. Wide-element
 * vectors allocate just the base Vector header. The owning Object's count
 * field keeps a detached inline generation alive when native code pins an
 * element across growth or truncation. */
typedef struct {
    Vector base;
    _Alignas(max_align_t) unsigned char inline_data[VECTOR_INLINE_BYTES];
} InlineVector;

_Static_assert(sizeof(InlineVector) == sizeof(Vector) + VECTOR_INLINE_BYTES,
               "inline vector header must not carry additional metadata");
_Static_assert(offsetof(InlineVector, inline_data) % _Alignof(max_align_t) == 0,
               "inline vector storage must preserve maximum alignment");

/* A weak handle points at a managed WeakSlot. The slot is traced strongly by
 * the Weak<T> scanner, but its target pointer is never marked. When a target is
 * reclaimed, every slot that referred to it is cleared. */
typedef struct WeakSlot {
    Object *target;
    struct WeakSlot *next;
    struct WeakSlot *previous;
    size_t offset;
} WeakSlot;

static WeakSlot *weak_slots;
static size_t weak_slot_count;

/* Small managed objects are rounded up to a size class, carved from aligned
 * slabs, and recycled through per-class free lists. Larger objects continue to
 * use malloc/free directly. Class sizes are multiples of the maximum object
 * alignment so every payload stays correctly aligned. */
static const size_t size_classes[] = {
    64,  80,  96,  112, 128, 160, 192, 224, 256, 320, 384, 448, 512,
    640, 768, 896, 1024, 1280, 1536, 1792, 2048, 2560, 3072, 3584, 4096,
};
#define SIZE_CLASS_COUNT (sizeof(size_classes) / sizeof(size_classes[0]))
#define SIZE_CLASS_NONE SIZE_MAX
#define SIZE_CLASS_MAX 4096
#define SIZE_CLASS_GRANULARITY 16
#define SIZE_CLASS_TABLE_NONE 255
#define SIZE_CLASS_TABLE_COUNT (SIZE_CLASS_MAX / SIZE_CLASS_GRANULARITY + 1)
/* Direct lookup for nearly all allocations, indexed by a footprint rounded up
 * to the 16-byte granularity shared by every class in size_classes[]. Keep the
 * entries in sync with that table; larger footprints use the binary search. */
static const unsigned char size_class_table[SIZE_CLASS_TABLE_COUNT] = {
    /* up to    0.. 240 bytes */
    0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 5, 6, 6, 7, 7, 8,
    /* up to  256.. 496 bytes */
    8, 9, 9, 9, 9, 10, 10, 10, 10, 11, 11, 11, 11, 12, 12, 12,
    /* up to  512.. 752 bytes */
    12, 13, 13, 13, 13, 13, 13, 13, 13, 14, 14, 14, 14, 14, 14, 14,
    /* up to  768..1008 bytes */
    14, 15, 15, 15, 15, 15, 15, 15, 15, 16, 16, 16, 16, 16, 16, 16,
    /* up to 1024..1264 bytes */
    16, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17,
    /* up to 1280..1520 bytes */
    17, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18,
    /* up to 1536..1776 bytes */
    18, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19,
    /* up to 1792..2032 bytes */
    19, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20,
    /* up to 2048..2288 bytes */
    20, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21,
    /* up to 2304..2544 bytes */
    21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21, 21,
    /* up to 2560..2800 bytes */
    21, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22,
    /* up to 2816..3056 bytes */
    22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22, 22,
    /* up to 3072..3312 bytes */
    22, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23,
    /* up to 3328..3568 bytes */
    23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23, 23,
    /* up to 3584..3824 bytes */
    23, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24,
    /* up to 3840..4080 bytes */
    24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 24,
    /* up to 4096..4096 bytes */
    24,
};
_Static_assert(SIZE_CLASS_TABLE_COUNT == 257,
               "size-class lookup table must cover 0..4096 bytes");
#define SLAB_BYTES (32 * 1024)
#define MINOR_WORK_LIMIT 4096

typedef struct Slab {
    struct Slab *next;
    size_t class_index;
} Slab;

_Static_assert(sizeof(Slab) % _Alignof(max_align_t) == 0,
               "GC slab header must preserve object alignment");

/* Base-address hash table: most string and raw-pointer marks point at the
 * start of an allocation, so exact lookups avoid the interior-address index. */
#define BASE_TOMBSTONE ((Object *)(uintptr_t)1)

static _Thread_local Frame *frames;
static _Thread_local RootScope *root_scopes;
static _Thread_local Mutator *current_mutator;
static Mutator main_mutator;
static int main_mutator_in_use;
static Mutator *mutators;
static pthread_mutex_t mutator_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t mutator_changed = PTHREAD_COND_INITIALIZER;
static pthread_cond_t mutator_resumed = PTHREAD_COND_INITIALIZER;
static pthread_mutex_t collection_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t heap_mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t barrier_mutex = PTHREAD_MUTEX_INITIALIZER;
static int stop_requested;
static vaca_gc_root *native_roots;
static Scanner scan_globals;
static Object *young_objects, *old_objects, *sweep_old;
static size_t sweep_epoch;
static Object **base_index;
static size_t base_capacity, base_count, base_tombstones;
static Slab *slabs;
static Object *free_lists[SIZE_CLASS_COUNT];

/* The mark worklist is a reusable metadata buffer rather than an intrusive
 * object field, which keeps the per-object header small. The offset resumes a
 * vector-buffer scan after a bounded slice. */
typedef struct {
    Object *object;
    size_t offset;
} MarkEntry;

static MarkEntry *mark_stack;
static size_t mark_capacity, mark_count;

typedef enum {
    GC_REASON_EXPLICIT,
    GC_REASON_BUDGET,
    GC_REASON_STRESS,
    GC_REASON_LIMIT,
    GC_REASON_SOFT
} CollectionReason;

typedef enum {
    GC_IDLE,
    GC_MARK,
    GC_SWEEP
} GcPhase;

static GcPhase phase;
static CollectionReason major_reason;
static int suppress_completion;
static size_t major_live_before, major_objects_before;
static size_t major_freed_bytes;
static size_t major_young_before, major_old_before;
static uint64_t major_reclaimed_before, major_promoted_before;
static size_t major_remembered_before;
static uint64_t major_work_nanoseconds, major_max_slice_nanoseconds;
static uint64_t major_slices;
static size_t slice_countdown;

/* Interior-address index: a treap keyed by each allocation's base address.
 * It is built lazily on the first interior lookup and then updated on every
 * allocation and sweep, so a collection never rebuilds or sorts it. */
typedef struct AddressNode {
    Object *object;
    struct AddressNode *left, *right;
    uint64_t priority;
} AddressNode;

static AddressNode *address_root, *address_spare;
static uintptr_t heap_low = UINTPTR_MAX, heap_high;
static int base_ready;
static size_t pinned_objects;
static int address_ready, stress, stress_minor, stress_slice, verify, stats, trace;
static int trace_slices, collecting;
static int finalize_on_exit;
static int finished, minor_marking, verify_marking, barrier_marking;
static int generational = 1, incremental = 1;
static int adaptive_growth = 1, soft_armed = 1;
static size_t minimum_budget = 256 * 1024, budget, debt, live_bytes, peak_bytes;
static size_t growth_percent = 100, growth_scale_percent = 100;
static size_t maximum_heap = SIZE_MAX, soft_limit = SIZE_MAX;
static size_t nursery_budget = 1024 * 1024, large_threshold = 32 * 1024;
static size_t slice_objects = 256, slice_microseconds = 250;
static size_t young_bytes, old_bytes, young_count, old_count;
static size_t object_count;
static uint64_t allocations, growths, collections, reclaimed, roots_scanned;
static uint64_t minor_collections, major_collections, promoted_objects;
static uint64_t incremental_slices;
static uint64_t address_index_builds, base_index_builds;
static uint64_t pause_nanoseconds, max_pause_nanoseconds;

/* Old-to-young remembered slots. A slot stays valid until its containing old
 * object is collected, and the table is cleared after every minor. */
typedef struct {
    const void *slot;
    Scanner scan;
} RememberedSlot;

static RememberedSlot *remembered;
static size_t remembered_capacity, remembered_count;

/* Objects explicitly pinned by native code. Iterating the set avoids a
 * full-heap pin scan on every minor collection. */
#define PIN_TOMBSTONE ((Object *)(uintptr_t)1)
static Object **pin_set;
static size_t pin_capacity, pin_tombstones;

/* Native code that mutates a managed object payload cannot describe the slot.
 * Its object is scanned in full before the next minor sweep. */
static Object **dirty_objects;
static size_t dirty_count, dirty_capacity;

/* Growable standard-library buffers live only in native stack slots. A root
 * scope keeps such a slot visible for the whole helper call, including any
 * incremental major cycle that runs between two growths. Each mutator owns
 * its root-scope stack. */

static uint64_t now_nanoseconds(void) {
    struct timespec timestamp;
    if (clock_gettime(CLOCK_MONOTONIC, &timestamp) != 0) {
        return 0;
    }
    return (uint64_t)timestamp.tv_sec * 1000000000u + (uint64_t)timestamp.tv_nsec;
}

/* A zero start or a failed later read disables elapsed-time accounting; the
 * object/work budget still bounds incremental slices in that case. */
static uint64_t elapsed_nanoseconds(uint64_t started) {
    if (!started) {
        return 0;
    }
    uint64_t now = now_nanoseconds();
    return now >= started ? now - started : 0;
}

static Object *header(const void *data) {
    return (Object *)((const unsigned char *)data - offsetof(Object, data));
}

_Noreturn void vaca_gc_exit(int status);

/* Collector failures identify the operation that failed and the heap state at
 * the time so an exhausted heap is distinguishable from an ordinary trap. */
static _Noreturn void gc_fatal(const char *site, const char *message) {
    fprintf(stderr, "vaca: %s: site=%s live_bytes=%zu objects=%zu\n",
            message, site, live_bytes, object_count);
    vaca_gc_exit(1);
}

static _Noreturn void gc_alloc_fatal(const char *site, const char *message,
                                     uint64_t requested) {
    fprintf(stderr, "vaca: %s: site=%s requested_bytes=%" PRIu64
                    " live_bytes=%zu objects=%zu\n",
            message, site, requested, live_bytes, object_count);
    vaca_gc_exit(1);
}

void vaca_gc_mutator_attach(void) {
    if (current_mutator) {
        return;
    }
    if (finished) {
        gc_fatal("mutator_attach", "cannot attach a mutator after finalization");
    }
    Mutator *mutator;
    if (!main_mutator_in_use) {
        mutator = &main_mutator;
        memset(mutator, 0, sizeof(*mutator));
        main_mutator_in_use = 1;
    } else {
        mutator = calloc(1, sizeof(*mutator));
        if (!mutator) {
            gc_alloc_fatal("mutator_attach", "cannot allocate a mutator record",
                           sizeof(*mutator));
        }
    }
    mutator->thread = pthread_self();
    mutator->frames_slot = &frames;
    mutator->root_scopes_slot = &root_scopes;
    mutator->state = MUTATOR_RUNNING;
    pthread_mutex_lock(&mutator_lock);
    while (stop_requested) {
        pthread_cond_wait(&mutator_resumed, &mutator_lock);
    }
    mutator->next = mutators;
    mutators = mutator;
    current_mutator = mutator;
    pthread_cond_broadcast(&mutator_changed);
    pthread_mutex_unlock(&mutator_lock);
}

static void ensure_mutator(void) {
    if (!current_mutator) {
        vaca_gc_mutator_attach();
    }
}

void vaca_gc_mutator_detach(void) {
    Mutator *mutator = current_mutator;
    if (!mutator) {
        return;
    }
    assert(!frames && !root_scopes);
    /* Fatal process exits may abandon metadata critical sections. Orderly
     * thread shutdown has zero depths, but detaching here must not recurse into
     * another fatal diagnostic while process termination is already underway. */
    frames = NULL;
    root_scopes = NULL;
    mutator->allocation_result = NULL;
    mutator->protected[0] = NULL;
    mutator->protected[1] = NULL;
    pthread_mutex_lock(&mutator_lock);
    mutator->state = MUTATOR_EXITING;
    pthread_cond_broadcast(&mutator_changed);
    while (stop_requested) {
        pthread_cond_wait(&mutator_resumed, &mutator_lock);
    }
    Mutator **link = &mutators;
    while (*link && *link != mutator) {
        link = &(*link)->next;
    }
    assert(*link == mutator);
    *link = mutator->next;
    current_mutator = NULL;
    pthread_cond_broadcast(&mutator_changed);
    pthread_mutex_unlock(&mutator_lock);
    if (mutator == &main_mutator) {
        main_mutator_in_use = 0;
    } else {
        free(mutator);
    }
}

void vaca_gc_safepoint(void) {
    Mutator *mutator = current_mutator;
    if (!mutator) {
        return;
    }
    pthread_mutex_lock(&mutator_lock);
    if (stop_requested && mutator->state == MUTATOR_RUNNING) {
        mutator->state = MUTATOR_SAFEPOINT;
        pthread_cond_broadcast(&mutator_changed);
        while (stop_requested) {
            pthread_cond_wait(&mutator_resumed, &mutator_lock);
        }
        mutator->state = MUTATOR_RUNNING;
    }
    pthread_mutex_unlock(&mutator_lock);
}

void vaca_gc_blocked_enter(void) {
    ensure_mutator();
    pthread_mutex_lock(&mutator_lock);
    assert(current_mutator->state == MUTATOR_RUNNING);
    current_mutator->state = MUTATOR_BLOCKED;
    pthread_cond_broadcast(&mutator_changed);
    pthread_mutex_unlock(&mutator_lock);
}

void vaca_gc_blocked_exit(void) {
    ensure_mutator();
    pthread_mutex_lock(&mutator_lock);
    assert(current_mutator->state == MUTATOR_BLOCKED);
    current_mutator->state = MUTATOR_RUNNING;
    pthread_mutex_unlock(&mutator_lock);
    vaca_gc_safepoint();
}

static void native_lock(pthread_mutex_t *mutex) {
    vaca_gc_blocked_enter();
    pthread_mutex_lock(mutex);
    vaca_gc_blocked_exit();
}

static void heap_acquire(void) {
    ensure_mutator();
    if (current_mutator->heap_depth) {
        ++current_mutator->heap_depth;
        return;
    }
    native_lock(&heap_mutex);
    current_mutator->heap_depth = 1;
}

static void heap_release(void) {
    assert(current_mutator && current_mutator->heap_depth);
    if (--current_mutator->heap_depth == 0) {
        pthread_mutex_unlock(&heap_mutex);
    }
}

static void barrier_acquire(void) {
    ensure_mutator();
    if (current_mutator->barrier_depth) {
        ++current_mutator->barrier_depth;
        return;
    }
    native_lock(&barrier_mutex);
    current_mutator->barrier_depth = 1;
}

static void barrier_release(void) {
    assert(current_mutator && current_mutator->barrier_depth);
    if (--current_mutator->barrier_depth == 0) {
        pthread_mutex_unlock(&barrier_mutex);
    }
}

static void stop_world(void) {
    ensure_mutator();
    Mutator *mutator = current_mutator;
    if (mutator->world_depth++) {
        return;
    }
    native_lock(&collection_lock);
    pthread_mutex_lock(&mutator_lock);
    stop_requested = 1;
    assert(mutator->state == MUTATOR_RUNNING);
    mutator->state = MUTATOR_SAFEPOINT;
    for (;;) {
        int waiting = 0;
        for (Mutator *other = mutators; other; other = other->next) {
            if (other != mutator && other->state == MUTATOR_RUNNING) {
                waiting = 1;
                break;
            }
        }
        if (!waiting) {
            break;
        }
        pthread_cond_wait(&mutator_changed, &mutator_lock);
    }
    pthread_mutex_unlock(&mutator_lock);
}

static void resume_world(void) {
    Mutator *mutator = current_mutator;
    assert(mutator && mutator->world_depth);
    if (--mutator->world_depth) {
        return;
    }
    pthread_mutex_lock(&mutator_lock);
    stop_requested = 0;
    mutator->state = MUTATOR_RUNNING;
    pthread_cond_broadcast(&mutator_resumed);
    pthread_cond_broadcast(&mutator_changed);
    pthread_mutex_unlock(&mutator_lock);
    pthread_mutex_unlock(&collection_lock);
}

static _Noreturn void invalid_setting(const char *name, const char *value, const char *expected) {
    fprintf(stderr, "vaca: invalid %s value '%s': expected %s\n",
            name, value ? value : "", expected);
    vaca_gc_exit(1);
}

static int parse_decimal(const char *text, size_t *result) {
    if (!text || !*text) {
        return 0;
    }
    size_t value = 0;
    for (const char *cursor = text; *cursor; ++cursor) {
        if (*cursor < '0' || *cursor > '9') {
            return 0;
        }
        unsigned digit = (unsigned)(*cursor - '0');
        if (value > (SIZE_MAX - digit) / 10) {
            return 0;
        }
        value = value * 10 + digit;
    }
    *result = value;
    return 1;
}

/* Headroom is the number of managed bytes that may be allocated before the
 * next collection. `VACA_GC_GROWTH` supplies the base percentage of the
 * surviving heap; adaptive pacing scales it up while collections keep finding
 * mostly garbage, so a churn-heavy workload does not collect once per live-heap
 * byte. The scale is bounded so a hard limit or soft limit remains meaningful. */
static size_t scaled_growth_percent(void) {
    size_t percent = growth_percent;
    if (!adaptive_growth || !percent) {
        return percent;
    }
    if (percent > SIZE_MAX / growth_scale_percent) {
        return SIZE_MAX;
    }
    percent = percent * growth_scale_percent / 100;
    return percent;
}

static size_t heap_budget(size_t live) {
    size_t headroom;
    size_t percent = scaled_growth_percent();
    if (!percent) {
        headroom = 0;
    } else if (live > SIZE_MAX / percent) {
        headroom = SIZE_MAX;
    } else {
        headroom = live * percent / 100;
    }
    if (headroom < minimum_budget) {
        headroom = minimum_budget;
    }
    if (maximum_heap != SIZE_MAX) {
        if (live >= maximum_heap) {
            return 0;
        }
        size_t remaining = maximum_heap - live;
        if (headroom > remaining) {
            headroom = remaining;
        }
    }
    return headroom;
}

static int exceeds_heap_limit(size_t bytes) {
    return maximum_heap != SIZE_MAX
        && (live_bytes > maximum_heap || bytes > maximum_heap - live_bytes);
}

/* The soft limit is an early collection trigger, not a cap. It re-arms after a
 * collection only when the surviving heap is below the limit; otherwise later
 * budget or hard-limit checks remain in control instead of collecting before
 * every allocation. */
static int exceeds_soft_limit(size_t bytes) {
    return soft_limit != SIZE_MAX && soft_armed
        && (live_bytes >= soft_limit || bytes > soft_limit - live_bytes);
}

static void update_soft_arming(void) {
    soft_armed = soft_limit == SIZE_MAX || live_bytes < soft_limit;
}

static _Noreturn void heap_limit_exceeded(size_t requested) {
    fprintf(stderr, "vaca: managed heap limit exceeded: site=allocate"
                    " VACA_GC_MAX_HEAP=%zu requested_bytes=%zu"
                    " live_bytes=%zu objects=%zu\n",
            maximum_heap, requested, live_bytes, object_count);
    vaca_gc_exit(1);
}

static size_t size_class_index_large(size_t bytes) {
    size_t low = 0, high = SIZE_CLASS_COUNT;
    while (low < high) {
        size_t middle = low + (high - low) / 2;
        if (bytes <= size_classes[middle]) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    return low < SIZE_CLASS_COUNT ? low : SIZE_CLASS_NONE;
}

/* Round a total object footprint (header plus payload) up to a size class. */
static inline size_t size_class_index(size_t bytes) {
    if (bytes <= SIZE_CLASS_MAX) {
        unsigned char entry = size_class_table[
            (bytes + SIZE_CLASS_GRANULARITY - 1) / SIZE_CLASS_GRANULARITY];
        return entry == SIZE_CLASS_TABLE_NONE ? SIZE_CLASS_NONE : entry;
    }
    return size_class_index_large(bytes);
}

typedef struct {
    size_t footprint;
    size_t class_index;
} ObjectLayout;

static ObjectLayout object_layout(const Object *object) {
    size_t bytes = offsetof(Object, data) + object->size;
    size_t class_index = size_class_index(bytes);
    ObjectLayout layout = {
        .footprint = class_index == SIZE_CLASS_NONE
            ? bytes : size_classes[class_index],
        .class_index = class_index,
    };
    return layout;
}

static void note_heap_range(const void *start, size_t bytes) {
    uintptr_t low = (uintptr_t)start;
    uintptr_t high = low + bytes;
    if (low < heap_low) {
        heap_low = low;
    }
    if (high > heap_high) {
        heap_high = high;
    }
}

static Object *allocate_small(size_t class_index) {
    Object *object = free_lists[class_index];
    if (object) {
        free_lists[class_index] = object->next;
        return object;
    }
    size_t block = size_classes[class_index];
    size_t count = SLAB_BYTES / block;
    if (count < 1) {
        count = 1;
    }
    if (count > (SIZE_MAX - sizeof(Slab)) / block) {
        gc_fatal("allocate", "managed slab size overflow");
    }
    size_t bytes = sizeof(Slab) + count * block;
    Slab *slab = malloc(bytes);
    if (!slab) {
        gc_alloc_fatal("allocate", "managed heap allocation failed", bytes);
    }
    slab->next = slabs;
    slab->class_index = class_index;
    slabs = slab;
    note_heap_range(slab, bytes);
    unsigned char *blocks = (unsigned char *)(slab + 1);
    for (size_t i = 0; i < count; ++i) {
        Object *item = (Object *)(blocks + i * block);
        item->next = i + 1 < count ? (Object *)(blocks + (i + 1) * block) : NULL;
    }
    object = (Object *)blocks;
    free_lists[class_index] = object->next;
    return object;
}

static size_t base_hash(uintptr_t address) {
    uint64_t value = (uint64_t)address;
    value ^= value >> 33;
    value *= 0xff51afd7ed558ccdULL;
    value ^= value >> 33;
    value *= 0xc4ceb9fe1a85ec53ULL;
    value ^= value >> 33;
    return (size_t)value;
}

static void base_place(Object *object) {
    size_t mask = base_capacity - 1;
    size_t slot = base_hash((uintptr_t)object->data) & mask;
    for (size_t probe = 0; probe < base_capacity; ++probe) {
        if (!base_index[slot] || base_index[slot] == BASE_TOMBSTONE) {
            if (base_index[slot] == BASE_TOMBSTONE) {
                --base_tombstones;
            }
            base_index[slot] = object;
            ++base_count;
            return;
        }
        slot = (slot + 1) & mask;
    }
    gc_fatal("base_place", "GC metadata table is full");
}

static void base_rehash(size_t capacity) {
    if (capacity < 64) {
        capacity = 64;
    }
    if (capacity > SIZE_MAX / sizeof(*base_index)) {
        gc_fatal("base_rehash", "GC metadata table is too large");
    }
    Object **table = calloc(capacity, sizeof(*table));
    if (!table) {
        gc_alloc_fatal("base_rehash", "cannot allocate the GC metadata table",
                       (uint64_t)capacity * sizeof(*table));
    }
    free(base_index);
    base_index = table;
    base_capacity = capacity;
    base_count = 0;
    base_tombstones = 0;
    for (Object *object = young_objects; object; object = object->next) {
        base_place(object);
    }
    for (Object *object = old_objects; object; object = object->next) {
        base_place(object);
    }
    for (Object *object = sweep_old; object; object = object->next) {
        base_place(object);
    }
}

/* Most scalar-only programs never take an interior address. Build the exact
 * base table on the first lookup that might need it instead of inserting every
 * allocation eagerly. */
static void build_base_index(void) {
    if (base_ready) {
        return;
    }
    base_ready = 1;
    ++base_index_builds;
    /* base_rehash() does not grow the table while placing objects, so size it
     * for the whole live set up front. Keep at least a 2x load margin, matching
     * the growth policy in base_insert(). */
    size_t needed = object_count <= SIZE_MAX / 2 ? object_count * 2 : object_count;
    size_t capacity = 64;
    while (capacity < needed) {
        if (capacity > SIZE_MAX / 2) {
            gc_fatal("build_base_index", "GC metadata table is too large");
        }
        capacity *= 2;
    }
    base_rehash(capacity);
}

static Object *base_find(const void *pointer) {
    if (!base_ready || !base_capacity) {
        return NULL;
    }
    size_t mask = base_capacity - 1;
    size_t slot = base_hash((uintptr_t)pointer) & mask;
    for (size_t probe = 0; probe < base_capacity; ++probe) {
        Object *candidate = base_index[slot];
        if (!candidate) {
            return NULL;
        }
        if (candidate != BASE_TOMBSTONE && candidate->data == pointer) {
            return candidate;
        }
        slot = (slot + 1) & mask;
    }
    return NULL;
}

static void base_remove(Object *object) {
    if (!base_ready || !base_capacity || !base_count) {
        return;
    }
    size_t mask = base_capacity - 1;
    size_t slot = base_hash((uintptr_t)object->data) & mask;
    for (size_t probe = 0; probe < base_capacity; ++probe) {
        Object *candidate = base_index[slot];
        if (!candidate) {
            return;
        }
        if (candidate == object) {
            base_index[slot] = BASE_TOMBSTONE;
            --base_count;
            ++base_tombstones;
            return;
        }
        slot = (slot + 1) & mask;
    }
}

static void base_insert(Object *object) {
    if (!base_ready) {
        return;
    }
    if (!base_capacity) {
        base_rehash(64);
        return;
    }
    if (base_tombstones > base_capacity / 4
        || (base_count + base_tombstones + 1) * 4 >= base_capacity * 3) {
        size_t capacity = base_capacity;
        if ((base_count + base_tombstones + 1) * 4 >= base_capacity * 3) {
            if (base_capacity > SIZE_MAX / 2) {
                gc_fatal("base_insert", "GC metadata table is too large");
            }
            capacity = base_capacity * 2;
        }
        base_rehash(capacity);
        return;
    }
    base_place(object);
}

static uint64_t address_priority(uintptr_t address) {
    uint64_t value = (uint64_t)address + 0x9e3779b97f4a7c15ULL;
    value = (value ^ (value >> 30)) * 0xbf58476d1ce4e5b9ULL;
    value = (value ^ (value >> 27)) * 0x94d049bb133111ebULL;
    return value ^ (value >> 31);
}

static AddressNode *address_node_acquire(Object *object) {
    AddressNode *node = address_spare;
    if (node) {
        address_spare = node->right;
    } else {
        node = malloc(sizeof(*node));
        if (!node) {
            gc_alloc_fatal("address_index", "cannot allocate the GC address index",
                           sizeof(*node));
        }
    }
    *node = (AddressNode){
        .object = object,
        .priority = address_priority((uintptr_t)object->data),
    };
    return node;
}

static void address_node_release(AddressNode *node) {
    node->right = address_spare;
    address_spare = node;
}

static AddressNode *address_rotate_left(AddressNode *root) {
    AddressNode *child = root->right;
    root->right = child->left;
    child->left = root;
    return child;
}

static AddressNode *address_rotate_right(AddressNode *root) {
    AddressNode *child = root->left;
    root->left = child->right;
    child->right = root;
    return child;
}

static AddressNode *address_insert(AddressNode *root, AddressNode *node) {
    if (!root) {
        return node;
    }
    if ((uintptr_t)node->object->data < (uintptr_t)root->object->data) {
        root->left = address_insert(root->left, node);
        if (root->left->priority > root->priority) {
            root = address_rotate_right(root);
        }
    } else {
        root->right = address_insert(root->right, node);
        if (root->right->priority > root->priority) {
            root = address_rotate_left(root);
        }
    }
    return root;
}

static AddressNode *address_merge(AddressNode *left, AddressNode *right) {
    if (!left) {
        return right;
    }
    if (!right) {
        return left;
    }
    if (left->priority > right->priority) {
        left->right = address_merge(left->right, right);
        return left;
    }
    right->left = address_merge(left, right->left);
    return right;
}

static AddressNode *address_erase(AddressNode *root, const Object *object) {
    if (!root) {
        return NULL;
    }
    uintptr_t key = (uintptr_t)object->data;
    uintptr_t base = (uintptr_t)root->object->data;
    if (key < base) {
        root->left = address_erase(root->left, object);
        return root;
    }
    if (key > base) {
        root->right = address_erase(root->right, object);
        return root;
    }
    AddressNode *left = root->left;
    AddressNode *right = root->right;
    address_node_release(root);
    return address_merge(left, right);
}

void vaca_gc_enter(Frame *frame, const Root *roots, uint64_t count) {
    *frame = (Frame){frames, roots, count};
    frames = frame;
}

void vaca_gc_leave(Frame *frame) {
    assert(frames == frame);
    frames = frame->previous;
}

/* Cooperative tasks never execute concurrently, but each suspended native stack
 * has its own root-frame chain. Save that chain before switching stacks and
 * restore the destination chain afterwards. The scheduler registers a stable
 * slot for every suspended chain, so collection scans all task stacks. */
void *vaca_gc_coroutine_suspend(void) {
    assert(!root_scopes);
    Frame *suspended = frames;
    frames = NULL;
    return suspended;
}

void vaca_gc_coroutine_resume(void *suspended) {
    assert(!frames);
    assert(!root_scopes);
    frames = suspended;
}

static void scan_coroutine_frames(const void *address) {
    const Frame *const *slot = address;
    for (const Frame *frame = *slot; frame; frame = frame->previous) {
        roots_scanned += frame->count;
        for (uint64_t i = 0; i < frame->count; ++i) {
            frame->roots[i].scan(frame->roots[i].address);
        }
    }
}

vaca_gc_root *vaca_gc_coroutine_register(void **frames_slot) {
    return vaca_gc_root_register(frames_slot, scan_coroutine_frames);
}

void vaca_gc_coroutine_unregister(vaca_gc_root *root) {
    vaca_gc_root_unregister(root);
}

/* Register a C-owned aggregate. The scanner runs at every collection with the
 * same address and must mark each managed field with vaca_gc_mark_address.
 * Registration itself does not pin the contents; the callback keeps them
 * reachable while the root remains registered. */
vaca_gc_root *vaca_gc_root_register(const void *address, vaca_gc_scan_fn scan) {
    ensure_mutator();
    heap_acquire();
    if (finished) {
        gc_fatal("root_register",
                 "cannot register a native GC root after finalization");
    }
    if (collecting) {
        gc_fatal("root_register",
                 "cannot register a native GC root during collection");
    }
    if (!address || !scan) {
        gc_fatal("root_register",
                 "native GC root registration requires an address and scanner");
    }
    vaca_gc_root *root = calloc(1, sizeof(*root));
    if (!root) {
        gc_alloc_fatal("root_register", "cannot allocate a native GC root",
                       sizeof(*root));
    }
    root->address = address;
    root->scan = scan;
    root->next = native_roots;
    native_roots = root;
    heap_release();
    return root;
}

void vaca_gc_root_unregister(vaca_gc_root *root) {
    ensure_mutator();
    heap_acquire();
    if (!root || finished) {
        heap_release();
        return;
    }
    if (collecting) {
        gc_fatal("root_unregister",
                 "cannot unregister a native GC root during collection");
    }
    vaca_gc_root **link = &native_roots;
    while (*link && *link != root) {
        link = &(*link)->next;
    }
    if (!*link) {
        gc_fatal("root_unregister", "native GC root is not registered");
    }
    *link = root->next;
    free(root);
    heap_release();
}

void vaca_gc_push_root(const void **slot) {
    if (finished) {
        gc_fatal("push_root", "cannot push a native GC root after finalization");
    }
    if (collecting) {
        gc_fatal("push_root", "cannot push a native GC root during collection");
    }
    if (!slot) {
        gc_fatal("push_root", "native GC root slot must not be null");
    }
    RootScope *scope = malloc(sizeof(*scope));
    if (!scope) {
        gc_alloc_fatal("push_root", "cannot allocate a native GC root scope",
                       sizeof(*scope));
    }
    scope->slot = slot;
    scope->previous = root_scopes;
    root_scopes = scope;
}

void vaca_gc_pop_root(void) {
    if (!root_scopes) {
        gc_fatal("pop_root", "native GC root stack is empty");
    }
    RootScope *scope = root_scopes;
    root_scopes = scope->previous;
    free(scope);
}

static void weak_slot_remove(WeakSlot *slot) {
    if (slot->previous) {
        slot->previous->next = slot->next;
    } else {
        weak_slots = slot->next;
    }
    if (slot->next) {
        slot->next->previous = slot->previous;
    }
    slot->next = NULL;
    slot->previous = NULL;
}

/* Clear slots whose targets are about to be reclaimed. A major clears every
 * unmarked target before entering sweep; a minor clears only unmarked nursery
 * targets, leaving old targets alone. Slots are visited once per collection
 * rather than once per destroyed object. */
static void weak_slots_clear_targets(int major) {
    for (WeakSlot *slot = weak_slots; slot; slot = slot->next) {
        Object *target = slot->target;
        if (!target || (target->pins_and_flags & OBJECT_MARKED)) {
            continue;
        }
        if (major || !(target->pins_and_flags & OBJECT_OLD)) {
            slot->target = NULL;
        }
    }
}

static void destroy(Object *object, ObjectLayout layout) {
    if (object->pins_and_flags & OBJECT_FINALIZER) {
        Finalizer finalize = (Finalizer)(uintptr_t)object->stride;
        object->stride = 0;
        object->pins_and_flags &= ~OBJECT_FINALIZER;
        finalize(object->data);
    }
    if (object->pins_and_flags & OBJECT_WEAK_SLOT) {
        /* The slot itself is unreachable. */
        weak_slot_remove((WeakSlot *)object->data);
        --weak_slot_count;
    }
    live_bytes -= layout.footprint;
    --object_count;
    ++reclaimed;
    base_remove(object);
    if (address_ready) {
        address_root = address_erase(address_root, object);
    }
    object->pins_and_flags = 0;
    if (layout.class_index == SIZE_CLASS_NONE) {
        free(object);
    } else {
        object->next = free_lists[layout.class_index];
        free_lists[layout.class_index] = object;
    }
}

static void finish_list(Object **list) {
    while (*list) {
        Object *object = *list;
        *list = object->next;
        destroy(object, object_layout(object));
    }
}

void vaca_gc_finish(void) {
    assert(!frames);
    ensure_mutator();
    /* Thread shutdown publishes native completion before the final mutator
     * detach. Wait for that last step before freeing global heap metadata. */
    vaca_gc_blocked_enter();
    pthread_mutex_lock(&mutator_lock);
    while (mutators != current_mutator || current_mutator->next) {
        pthread_cond_wait(&mutator_changed, &mutator_lock);
    }
    pthread_mutex_unlock(&mutator_lock);
    /* blocked_exit polls the same registry mutex when a stop is pending. */
    vaca_gc_blocked_exit();
    assert(mutators == current_mutator && current_mutator->next == NULL);
    heap_acquire();
    finished = 1;
    collecting = 0;
    /* The OS reclaims the heap when the process terminates. Diagnostics still
     * inspect the drained heap, and --gc-finalize requests cleanup explicitly. */
    if (!finalize_on_exit
        && !stats && !trace && !trace_slices
        && !stress && !stress_minor && !stress_slice && !verify) {
        heap_release();
        root_scopes = NULL;
        vaca_gc_mutator_detach();
        return;
    }
    uint64_t pre_exit_reclaimed = reclaimed;
    size_t objects_at_exit = object_count;
    finish_list(&young_objects);
    finish_list(&old_objects);
    finish_list(&sweep_old);
    young_bytes = 0;
    old_bytes = 0;
    young_count = 0;
    old_count = 0;
    while (slabs) {
        Slab *slab = slabs;
        slabs = slab->next;
        free(slab);
    }
    for (size_t i = 0; i < SIZE_CLASS_COUNT; ++i) {
        free_lists[i] = NULL;
    }
    while (native_roots) {
        vaca_gc_root *root = native_roots;
        native_roots = root->next;
        free(root);
    }
    while (root_scopes) {
        RootScope *scope = root_scopes;
        root_scopes = scope->previous;
        free(scope);
    }
    free(base_index);
    base_index = NULL;
    base_capacity = 0;
    base_ready = 0;
    assert(!address_root);
    address_ready = 0;
    while (address_spare) {
        AddressNode *node = address_spare;
        address_spare = node->right;
        free(node);
    }
    free(mark_stack);
    mark_stack = NULL;
    mark_capacity = 0;
    mark_count = 0;
    free(remembered);
    remembered = NULL;
    remembered_capacity = 0;
    remembered_count = 0;
    free(pin_set);
    pin_set = NULL;
    pin_capacity = 0;
    pin_tombstones = 0;
    pinned_objects = 0;
    free(dirty_objects);
    dirty_objects = NULL;
    dirty_count = 0;
    dirty_capacity = 0;
    assert(!object_count && !live_bytes);
    if (stats) {
        fprintf(stderr, "vaca_gc allocations=%" PRIu64 " growths=%" PRIu64
                        " collections=%" PRIu64 " reclaimed=%" PRIu64
                        " pre_exit_reclaimed=%" PRIu64 " roots_scanned=%" PRIu64
                        " pause_ms=%.3f max_pause_ms=%.3f"
                        " managed_peak_bytes=%zu objects_at_exit=%zu"
                        " minor_collections=%" PRIu64 " major_collections=%" PRIu64
                        " promoted_objects=%" PRIu64 " remembered_slots=%zu"
                        " young_bytes=%zu old_bytes=%zu"
                        " incremental_slices=%" PRIu64 "\n",
                allocations, growths, collections, reclaimed, pre_exit_reclaimed,
                roots_scanned, (double)pause_nanoseconds / 1000000.0,
                (double)max_pause_nanoseconds / 1000000.0, peak_bytes, objects_at_exit,
                minor_collections, major_collections, promoted_objects,
                remembered_count, young_bytes, old_bytes, incremental_slices);
    }
    heap_release();
    root_scopes = NULL;
    vaca_gc_mutator_detach();
}

_Noreturn void vaca_gc_exit(int status) {
    /* Process exit and traps abandon the generated stack. No scanner runs. A
     * worker cannot drain the shared heap while main or another mutator might
     * still be joining or executing; the OS reclaims it after process exit. */
    frames = NULL;
    pthread_mutex_lock(&mutator_lock);
    int multiple_mutators = 0;
    for (Mutator *mutator = mutators; mutator; mutator = mutator->next) {
        if (mutator != current_mutator) {
            multiple_mutators = 1;
            break;
        }
    }
    pthread_mutex_unlock(&mutator_lock);
    if (multiple_mutators) {
        exit(status);
    }
    vaca_gc_finish();
    exit(status);
}

void vaca_gc_init(Scanner globals, int finalize) {
    scan_globals = globals;
    finalize_on_exit = finalize;
    stats = getenv("VACA_GC_STATS") != NULL;
    trace = getenv("VACA_GC_TRACE") != NULL;
    stress = getenv("VACA_GC_STRESS") != NULL;
    stress_minor = getenv("VACA_GC_STRESS_MINOR") != NULL;
    stress_slice = getenv("VACA_GC_STRESS_SLICE") != NULL;
    verify = getenv("VACA_GC_VERIFY") != NULL;
    trace_slices = getenv("VACA_GC_TRACE_SLICES") != NULL;
    const char *setting;
    size_t value;
    if ((setting = getenv("VACA_GC_THRESHOLD")) != NULL) {
        if (!parse_decimal(setting, &value) || !value) {
            invalid_setting("VACA_GC_THRESHOLD", setting,
                            "a positive decimal byte count");
        }
        minimum_budget = value;
    }
    if ((setting = getenv("VACA_GC_GROWTH")) != NULL) {
        if (!parse_decimal(setting, &value)) {
            invalid_setting("VACA_GC_GROWTH", setting,
                            "a non-negative decimal percentage");
        }
        growth_percent = value;
    }
    if ((setting = getenv("VACA_GC_MAX_HEAP")) != NULL) {
        if (!parse_decimal(setting, &value) || !value) {
            invalid_setting("VACA_GC_MAX_HEAP", setting,
                            "a positive decimal byte count");
        }
        maximum_heap = value;
    }
    if ((setting = getenv("VACA_GC_ADAPTIVE")) != NULL) {
        if (!parse_decimal(setting, &value) || value > 1) {
            invalid_setting("VACA_GC_ADAPTIVE", setting, "0 or 1");
        }
        adaptive_growth = (int)value;
    }
    if ((setting = getenv("VACA_GC_SOFT_HEAP")) != NULL) {
        if (!parse_decimal(setting, &value) || !value) {
            invalid_setting("VACA_GC_SOFT_HEAP", setting,
                            "a positive decimal byte count");
        }
        soft_limit = value;
        if (soft_limit > maximum_heap) {
            soft_limit = maximum_heap;
        }
    }
    if ((setting = getenv("VACA_GC_GENERATIONAL")) != NULL) {
        if (!parse_decimal(setting, &value) || value > 1) {
            invalid_setting("VACA_GC_GENERATIONAL", setting, "0 or 1");
        }
        generational = (int)value;
    }
    if ((setting = getenv("VACA_GC_NURSERY")) != NULL) {
        if (!parse_decimal(setting, &value) || !value) {
            invalid_setting("VACA_GC_NURSERY", setting,
                            "a positive decimal byte count");
        }
        nursery_budget = value;
    }
    if ((setting = getenv("VACA_GC_LARGE")) != NULL) {
        if (!parse_decimal(setting, &value) || !value) {
            invalid_setting("VACA_GC_LARGE", setting,
                            "a positive decimal byte count");
        }
        large_threshold = value;
    }
    if ((setting = getenv("VACA_GC_INCREMENTAL")) != NULL) {
        if (!parse_decimal(setting, &value) || value > 1) {
            invalid_setting("VACA_GC_INCREMENTAL", setting, "0 or 1");
        }
        incremental = (int)value;
    }
    if ((setting = getenv("VACA_GC_SLICE_OBJECTS")) != NULL) {
        if (!parse_decimal(setting, &value) || !value) {
            invalid_setting("VACA_GC_SLICE_OBJECTS", setting,
                            "a positive decimal work count");
        }
        slice_objects = value;
    }
    if ((setting = getenv("VACA_GC_SLICE_US")) != NULL) {
        if (!parse_decimal(setting, &value) || !value) {
            invalid_setting("VACA_GC_SLICE_US", setting,
                            "a positive decimal microsecond count");
        }
        slice_microseconds = value;
    }
    budget = heap_budget(0);
    update_soft_arming();
    vaca_gc_mutator_attach();
}

static void ensure_mark_capacity(size_t capacity) {
    if (capacity <= mark_capacity) {
        return;
    }
    if (capacity > SIZE_MAX / sizeof(*mark_stack)) {
        gc_fatal("mark_stack", "GC mark stack is too large");
    }
    size_t bytes = capacity * sizeof(*mark_stack);
    MarkEntry *stack = realloc(mark_stack, bytes);
    if (!stack) {
        gc_alloc_fatal("mark_stack", "cannot allocate the GC mark stack", bytes);
    }
    mark_stack = stack;
    mark_capacity = capacity;
}

static void mark_push(Object *object, size_t offset) {
    if (mark_count == mark_capacity) {
        size_t capacity = mark_capacity ? mark_capacity * 2 : 64;
        if (capacity < mark_capacity) {
            gc_fatal("mark_stack", "GC mark stack is too large");
        }
        ensure_mark_capacity(capacity);
    }
    mark_stack[mark_count++] = (MarkEntry){object, offset};
}

static void mark(Object *object) {
    if (!object) {
        return;
    }
    if (verify_marking) {
        if (!(object->pins_and_flags & OBJECT_OLD)
            && !(object->pins_and_flags & OBJECT_MARKED)) {
            gc_fatal("verify",
                     "old object points at an unmarked young object");
        }
        return;
    }
    if (minor_marking && (object->pins_and_flags & OBJECT_OLD)) {
        return;
    }
    if (!(object->pins_and_flags & OBJECT_MARKED)) {
        object->pins_and_flags |= OBJECT_MARKED | OBJECT_GRAY;
        mark_push(object, 0);
    }
}

/* Re-gray an already black object after a native write. */
static void remark(Object *object) {
    if (!object) {
        return;
    }
    if (!(object->pins_and_flags & OBJECT_MARKED)) {
        mark(object);
    } else if (!(object->pins_and_flags & OBJECT_RESCAN)) {
        /* A partially scanned gray object may have passed the written slot.
         * Coalesce repeated requests for a restart until the offset-zero entry
         * has actually been consumed. */
        object->pins_and_flags |= OBJECT_GRAY | OBJECT_RESCAN;
        mark_push(object, 0);
    }
}

/* Vectors and closure environments always contain a managed base or NULL. */
void vaca_gc_mark(const void *base) {
    if (!collecting && !barrier_marking && !verify_marking) {
        gc_fatal("mark", "vaca_gc_mark called outside a collection");
    }
    if (base) {
        mark(header(base));
    }
}

static int contains(const Object *object, uintptr_t address) {
    return address - (uintptr_t)object->data < object->size;
}

static void build_address_index(void) {
    assert(!address_root);
    /* Mark the index active before inserting so the fatal-exit drain can erase
     * the subset that was already built. */
    address_ready = 1;
    ++address_index_builds;
    for (Object *object = young_objects; object; object = object->next) {
        address_root = address_insert(address_root, address_node_acquire(object));
    }
    for (Object *object = old_objects; object; object = object->next) {
        address_root = address_insert(address_root, address_node_acquire(object));
    }
    for (Object *object = sweep_old; object; object = object->next) {
        address_root = address_insert(address_root, address_node_acquire(object));
    }
}

static Object *address_predecessor(const void *pointer) {
    uintptr_t address = (uintptr_t)pointer;
    AddressNode *node = address_root;
    Object *best = NULL;
    while (node) {
        if ((uintptr_t)node->object->data <= address) {
            best = node->object;
            node = node->right;
        } else {
            node = node->left;
        }
    }
    return best && contains(best, address) ? best : NULL;
}

/* Only typed string and raw-pointer slots take this path. A literal, argv,
 * native pointer or stack address is ignored unless it is in the managed heap. */
static Object *find_indexed(const void *pointer) {
    if (!pointer || !object_count) {
        return NULL;
    }
    /* Reject addresses outside the range covered by managed slabs and large
     * objects before touching any index. String literals, argv, and native
     * pointers are common here; without this check the first such pointer would
     * build the interior-address treap and every later allocation would pay to
     * maintain it. */
    uintptr_t address = (uintptr_t)pointer;
    if (address < heap_low || address >= heap_high) {
        return NULL;
    }
    if (!base_ready) {
        build_base_index();
    }
    Object *exact = base_find(pointer);
    if (exact) {
        return exact;
    }
    if (!address_ready) {
        build_address_index();
    }
    return address_predecessor(pointer);
}

void vaca_gc_mark_address(const void *pointer) {
    if (!collecting && !barrier_marking && !verify_marking) {
        gc_fatal("mark_address",
                 "vaca_gc_mark_address called outside a collection");
    }
    Object *object = find_indexed(pointer);
    if (object) {
        mark(object);
    }
}

static Object *find_owner(const void *pointer) {
    return find_indexed(pointer);
}

/* Native code may pin an address it retains beyond a synchronous call. */
static void pin_set_place(Object *object, size_t slot) {
    pin_set[slot] = object;
}

static void pin_set_rehash(size_t capacity) {
    if (capacity < 64) {
        capacity = 64;
    }
    if (capacity > SIZE_MAX / sizeof(*pin_set)) {
        gc_fatal("pin", "GC pin set is too large");
    }
    Object **table = calloc(capacity, sizeof(*table));
    if (!table) {
        gc_alloc_fatal("pin", "cannot allocate the GC pin set",
                       (uint64_t)capacity * sizeof(*table));
    }
    for (size_t i = 0; i < pin_capacity; ++i) {
        Object *object = pin_set[i];
        if (object && object != PIN_TOMBSTONE) {
            size_t mask = capacity - 1;
            size_t slot = base_hash((uintptr_t)object) & mask;
            while (table[slot]) {
                slot = (slot + 1) & mask;
            }
            table[slot] = object;
        }
    }
    free(pin_set);
    pin_set = table;
    pin_capacity = capacity;
    pin_tombstones = 0;
}

static void pin_set_insert(Object *object) {
    if (!pin_capacity
        || (pinned_objects + pin_tombstones + 1) * 4 >= pin_capacity * 3
        || pin_tombstones > pin_capacity / 4) {
        size_t capacity = pin_capacity ? pin_capacity : 64;
        if (pin_capacity
            && (pinned_objects + pin_tombstones + 1) * 4 >= pin_capacity * 3) {
            capacity = pin_capacity * 2;
        }
        pin_set_rehash(capacity);
    }
    size_t mask = pin_capacity - 1;
    size_t slot = base_hash((uintptr_t)object) & mask;
    while (pin_set[slot] && pin_set[slot] != PIN_TOMBSTONE
           && pin_set[slot] != object) {
        slot = (slot + 1) & mask;
    }
    pin_set_place(object, slot);
}

static void pin_set_remove(Object *object) {
    if (!pin_capacity) {
        return;
    }
    size_t mask = pin_capacity - 1;
    size_t slot = base_hash((uintptr_t)object) & mask;
    for (size_t probe = 0; probe < pin_capacity; ++probe) {
        Object *candidate = pin_set[slot];
        if (!candidate) {
            return;
        }
        if (candidate == object) {
            pin_set[slot] = PIN_TOMBSTONE;
            ++pin_tombstones;
            return;
        }
        slot = (slot + 1) & mask;
    }
}

static uint64_t vector_stride(const Vector *vector) {
    return (uint64_t)header(vector)->stride;
}

static uint64_t vector_inline_frozen(const Object *object) {
    return (uint64_t)(object->count & VECTOR_FROZEN_MASK);
}

static size_t vector_inline_pins(const Object *object) {
    return object->count >> VECTOR_FROZEN_BITS;
}

static void vector_set_inline_frozen(Object *object, uint64_t frozen) {
    assert(frozen <= VECTOR_INLINE_BYTES);
    object->count = (object->count & ~VECTOR_FROZEN_MASK) | (size_t)frozen;
}

static void vector_add_inline_pin(Object *object) {
    if (vector_inline_pins(object) == VECTOR_PIN_MAX) {
        gc_fatal("pin", "inline vector pin count overflow");
    }
    object->count += VECTOR_PIN_UNIT;
}

static void vector_remove_inline_pin(Object *object) {
    assert(vector_inline_pins(object));
    object->count -= VECTOR_PIN_UNIT;
}

static int vector_uses_inline_storage(const Vector *vector) {
    const Object *object = header(vector);
    if (!VECTOR_INLINE_CAPACITY(object->stride)) {
        return 0;
    }
    const InlineVector *inline_vector = (const InlineVector *)vector;
    return vector->data == inline_vector->inline_data;
}

static int vector_pointer_is_inline(const Object *object, const void *pointer) {
    if (!(object->pins_and_flags & OBJECT_VECTOR)
        || !VECTOR_INLINE_CAPACITY(object->stride)) {
        return 0;
    }
    const InlineVector *vector = (const InlineVector *)object->data;
    uintptr_t address = (uintptr_t)pointer;
    uintptr_t start = (uintptr_t)vector->inline_data;
    return address >= start && address - start < sizeof(vector->inline_data);
}

static void vector_clear_inline(InlineVector *vector, uint64_t stride,
                                uint64_t start, uint64_t end) {
    if (end <= start || !stride) {
        return;
    }
    uint64_t capacity = VECTOR_INLINE_CAPACITY(stride);
    assert(end <= capacity);
    memset(vector->inline_data + start * stride, 0,
           (size_t)((end - start) * stride));
}

void vaca_gc_pin(const void *pointer) {
    ensure_mutator();
    heap_acquire();
    Object *object = find_owner(pointer);
    if (object) {
        if (object_pin_count(object) == OBJECT_PIN_MAX) {
            gc_fatal("pin", "managed allocation pin count overflow");
        }
        if (!object_pin_count(object)) {
            pin_set_insert(object);
            ++pinned_objects;
        }
        object->pins_and_flags += OBJECT_PIN_UNIT;
        if (vector_pointer_is_inline(object, pointer)) {
            const InlineVector *vector = (const InlineVector *)object->data;
            /* A pointer into an inline generation is valid either while it is
             * current or while a detached snapshot is already retained. A
             * stale pointer after the snapshot was cleared gets only the
             * usual allocation pin. */
            if (vector->base.data == vector->inline_data
                || vector_inline_frozen(object)) {
                vector_add_inline_pin(object);
            }
        }
    }
    heap_release();
}

void vaca_gc_unpin(const void *pointer) {
    ensure_mutator();
    heap_acquire();
    Object *object = find_owner(pointer);
    if (object) {
        assert(object_pin_count(object));
        if (vector_pointer_is_inline(object, pointer)) {
            InlineVector *vector = (InlineVector *)object->data;
            if (vector_inline_pins(object)) {
                vector_remove_inline_pin(object);
                if (!vector_inline_pins(object)) {
                    uint64_t frozen = vector_inline_frozen(object);
                    if (frozen) {
                        uint64_t keep = vector->base.data == vector->inline_data
                            ? vector->base.length : 0;
                        vector_clear_inline(vector, object->stride, keep, frozen);
                        vector_set_inline_frozen(object, 0);
                    }
                }
            }
        }
        if (object_pin_count(object) == 1) {
            pin_set_remove(object);
            --pinned_objects;
        }
        object->pins_and_flags -= OBJECT_PIN_UNIT;
    }
    heap_release();
}

static size_t remembered_slot_hash(const void *slot) {
    return base_hash((uintptr_t)slot);
}

static void remembered_rehash(size_t capacity) {
    if (capacity < 64) {
        capacity = 64;
    }
    if (capacity > SIZE_MAX / sizeof(*remembered)) {
        gc_fatal("remembered_slots", "GC remembered-slot table is too large");
    }
    RememberedSlot *table = calloc(capacity, sizeof(*table));
    if (!table) {
        gc_alloc_fatal("remembered_slots",
                       "cannot allocate the GC remembered-slot table",
                       (uint64_t)capacity * sizeof(*table));
    }
    for (size_t i = 0; i < remembered_capacity; ++i) {
        RememberedSlot entry = remembered[i];
        if (entry.slot) {
            size_t mask = capacity - 1;
            size_t slot = remembered_slot_hash(entry.slot) & mask;
            while (table[slot].slot) {
                slot = (slot + 1) & mask;
            }
            table[slot] = entry;
        }
    }
    free(remembered);
    remembered = table;
    remembered_capacity = capacity;
}

static void remember_slot(const void *slot, Scanner scan) {
    if (!slot || !scan) {
        return;
    }
    barrier_acquire();
    if (!remembered_capacity
        || (remembered_count + 1) * 3 >= remembered_capacity * 2) {
        size_t capacity = remembered_capacity ? remembered_capacity * 2 : 64;
        if (capacity < remembered_capacity) {
            gc_fatal("remembered_slots", "GC remembered-slot table is too large");
        }
        remembered_rehash(capacity);
    }
    size_t mask = remembered_capacity - 1;
    size_t index = remembered_slot_hash(slot) & mask;
    while (remembered[index].slot && remembered[index].slot != slot) {
        index = (index + 1) & mask;
    }
    if (!remembered[index].slot) {
        ++remembered_count;
    }
    remembered[index].slot = slot;
    remembered[index].scan = scan;
    barrier_release();
}

static void remembered_clear(void) {
    if (remembered_capacity) {
        memset(remembered, 0, remembered_capacity * sizeof(*remembered));
    }
    remembered_count = 0;
}

static void dirty_add(Object *object) {
    if (object->pins_and_flags & OBJECT_DIRTY) {
        return;
    }
    if (dirty_count == dirty_capacity) {
        size_t capacity = dirty_capacity ? dirty_capacity * 2 : 64;
        if (capacity < dirty_capacity) {
            gc_fatal("write_barrier", "GC dirty-object list is too large");
        }
        size_t bytes = capacity * sizeof(*dirty_objects);
        Object **objects = realloc(dirty_objects, bytes);
        if (!objects) {
            gc_alloc_fatal("write_barrier",
                           "cannot allocate the GC dirty-object list", bytes);
        }
        dirty_objects = objects;
        dirty_capacity = capacity;
    }
    object->pins_and_flags |= OBJECT_DIRTY;
    dirty_objects[dirty_count++] = object;
}

static void dirty_clear(void) {
    for (size_t i = 0; i < dirty_count; ++i) {
        dirty_objects[i]->pins_and_flags &= ~OBJECT_DIRTY;
    }
    dirty_count = 0;
}

/* Called after a managed value is stored into a possibly managed owner. */
static void barrier_owner(Object *owner, const void *slot, Scanner scan) {
    if (!owner || !scan) {
        return;
    }
    barrier_acquire();
    if (phase == GC_MARK) {
        if (owner->pins_and_flags & OBJECT_MARKED) {
            /* Black owners need insertion shading. Gray owners may have
             * already passed this slot in a resumed chunk scan, so shade the
             * new value directly instead of relying on a later rescan. */
            barrier_marking = 1;
            scan(slot);
            barrier_marking = 0;
        }
        barrier_release();
        return;
    }
    if (phase != GC_IDLE) {
        barrier_release();
        return;
    }
    if (generational && !collecting
        && (owner->pins_and_flags & OBJECT_OLD)) {
        remember_slot(slot, scan);
    }
    barrier_release();
}

void vaca_gc_slot_barrier(const void *slot, Scanner scan) {
    if (finished || (!generational && !incremental && phase == GC_IDLE)) {
        return;
    }
    ensure_mutator();
    heap_acquire();
    barrier_owner(find_owner(slot), slot, scan);
    heap_release();
}

/* Fast paths for stores whose containing object is already known. Generated
 * vector elements and closure environments take these paths so a normal heap
 * store never has to build or maintain the interior-address index. */
void vaca_gc_owner_slot_barrier(const void *owner_data, const void *slot,
                                Scanner scan) {
    if (!owner_data
        || (finished || (!generational && !incremental && phase == GC_IDLE))) {
        return;
    }
    barrier_owner(header(owner_data), slot, scan);
}

void vaca_gc_vec_slot_barrier(void *vector_address, const void *slot,
                              Scanner scan) {
    Vector *vector = vector_address;
    if (!vector || !vector->data || finished
        || (!generational && !incremental && phase == GC_IDLE)) {
        return;
    }
    Object *owner = vector_uses_inline_storage(vector)
        ? header(vector) : header(vector->data);
    barrier_owner(owner, slot, scan);
}

/* Native code that writes into a managed object payload cannot name the slot.
 * Re-gray the object during marking, or scan it in full before a minor. */
void vaca_gc_write_barrier(const void *address) {
    if (finished || (!generational && !incremental && phase == GC_IDLE)) {
        return;
    }
    ensure_mutator();
    heap_acquire();
    barrier_acquire();
    if (collecting) {
        gc_fatal("write_barrier",
                 "vaca_gc_write_barrier called during collection");
    }
    Object *owner = find_owner(address);
    if (owner) {
        if (phase == GC_MARK) {
            remark(owner);
        } else if (phase == GC_IDLE && (owner->pins_and_flags & OBJECT_OLD)) {
            dirty_add(owner);
        }
    }
    barrier_release();
    heap_release();
}

static const char *reason_name(CollectionReason reason) {
    switch (reason) {
    case GC_REASON_EXPLICIT:
        return "explicit";
    case GC_REASON_STRESS:
        return "stress";
    case GC_REASON_LIMIT:
        return "limit";
    case GC_REASON_SOFT:
        return "soft";
    case GC_REASON_BUDGET:
    default:
        return "budget";
    }
}

/* A collection that frees at least a third of the heap was mostly garbage, so
 * allow more headroom next time. One that frees almost nothing is mostly live
 * data; decay back toward the configured growth percentage. Stress and limit
 * collections are artificial and do not tune the factor. */
static void adapt_pacing(size_t live_before, size_t freed_bytes,
                         CollectionReason reason) {
    if (!adaptive_growth || !live_before
        || reason == GC_REASON_STRESS || reason == GC_REASON_LIMIT) {
        return;
    }
    if (freed_bytes >= live_before / 3) {
        size_t step = growth_scale_percent / 4;
        if (!step) {
            step = 1;
        }
        growth_scale_percent += step;
        if (growth_scale_percent > 400) {
            growth_scale_percent = 400;
        }
    } else if (freed_bytes <= live_before / 8
               && growth_scale_percent > 100) {
        size_t step = growth_scale_percent / 8;
        if (!step) {
            step = 1;
        }
        growth_scale_percent = growth_scale_percent > 100 + step
            ? growth_scale_percent - step : 100;
    }
}

static void scan_object(Object *object) {
    if (!object->scan) {
        return;
    }
    if (object->pins_and_flags & OBJECT_VECTOR) {
        /* Vector headers store inline-pin metadata in count instead of a
         * scanner element count. The header scanner walks the vector once. */
        object->scan(object->data);
        return;
    }
    for (size_t i = 0; i < object->count; ++i) {
        object->scan(object->data + i * object->stride);
    }
}

static void scan_roots(void) {
    if (scan_globals) {
        scan_globals(NULL);
    }
    for (size_t i = 0; i < pin_capacity; ++i) {
        Object *object = pin_set[i];
        if (object && object != PIN_TOMBSTONE) {
            mark(object);
        }
    }
    for (vaca_gc_root *root = native_roots; root; root = root->next) {
        ++roots_scanned;
        root->scan(root->address);
    }
    for (Mutator *mutator = mutators; mutator; mutator = mutator->next) {
        mark(mutator->allocation_result);
        mark(mutator->protected[0]);
        mark(mutator->protected[1]);
        for (RootScope *scope = *mutator->root_scopes_slot; scope;
             scope = scope->previous) {
            if (scope->slot && *scope->slot) {
                Object *object = find_indexed(*scope->slot);
                if (object) {
                    mark(object);
                }
            }
        }
        for (const Frame *frame = *mutator->frames_slot; frame;
             frame = frame->previous) {
            roots_scanned += frame->count;
            for (uint64_t i = 0; i < frame->count; ++i) {
                frame->roots[i].scan(frame->roots[i].address);
            }
        }
    }
}

static void scan_protected(Object *protected, Object *protected_second,
                           int major) {
    for (int index = 0; index < 2; ++index) {
        Object *object = index ? protected_second : protected;
        if (!object) {
            continue;
        }
        if (major || !(object->pins_and_flags & OBJECT_OLD)) {
            mark(object);
        } else {
            scan_object(object);
        }
    }
}

static void link_old_object(Object *object) {
    object->pins_and_flags = (object->pins_and_flags & ~OBJECT_SWEEP_EPOCH)
        | OBJECT_OLD | sweep_epoch;
    object->next = old_objects;
    old_objects = object;
}

static void promote_all_young(void) {
    Object *object = young_objects;
    while (object) {
        Object *next = object->next;
        ObjectLayout layout = object_layout(object);
        link_old_object(object);
        old_bytes += layout.footprint;
        ++old_count;
        ++promoted_objects;
        object = next;
    }
    young_objects = NULL;
    young_bytes = 0;
    young_count = 0;
}

static void drain_mark_stack(void) {
    while (mark_count) {
        Object *object = mark_stack[--mark_count].object;
        scan_object(object);
    }
}

/* Keep a protected object alive even if an incremental sweep already started.
 * This is a rare safety path for a native-held object that was not marked. */
static void sweep_rescue(Object *object) {
    if (!object || !(object->pins_and_flags & OBJECT_OLD)
        || (object->pins_and_flags & OBJECT_MARKED)
        || (object->pins_and_flags & OBJECT_SWEEP_EPOCH) == sweep_epoch) {
        return;
    }
    Object **link = &sweep_old;
    while (*link && *link != object) {
        link = &(*link)->next;
    }
    if (*link) {
        *link = object->next;
        object->pins_and_flags &= ~(OBJECT_MARKED | OBJECT_GRAY);
        link_old_object(object);
    }
}

static void protect_objects(Object *protected, Object *protected_second) {
    for (int index = 0; index < 2; ++index) {
        Object *object = index ? protected_second : protected;
        if (!object) {
            continue;
        }
        if (phase == GC_MARK) {
            if (!(object->pins_and_flags & OBJECT_MARKED)) {
                mark(object);
            }
        }
        /* During sweeping, a protected object is either a marked survivor,
         * freshly allocated in the live list, or already unreachable. Avoid a
         * linear sweep-list search on every allocation; synchronous cycle
         * completion performs the rescue explicitly. */
    }
}

static void begin_major(CollectionReason reason, Object *protected,
                        Object *protected_second) {
    assert(phase == GC_IDLE);
    uint64_t started = now_nanoseconds();
    major_live_before = live_bytes;
    major_objects_before = object_count;
    major_freed_bytes = 0;
    major_young_before = young_bytes;
    major_old_before = old_bytes;
    major_reclaimed_before = reclaimed;
    major_promoted_before = promoted_objects;
    major_remembered_before = remembered_count;
    promote_all_young();
    remembered_clear();
    dirty_clear();
    ensure_mark_capacity(object_count + 1);
    mark_count = 0;
    major_reason = reason;
    major_work_nanoseconds = 0;
    major_max_slice_nanoseconds = 0;
    major_slices = 0;
    slice_countdown = 0;
    phase = GC_MARK;
    collecting = 1;
    minor_marking = 0;
    protect_objects(protected, protected_second);
    collecting = 0;
    uint64_t elapsed = elapsed_nanoseconds(started);
    pause_nanoseconds += elapsed;
    if (elapsed > max_pause_nanoseconds) {
        max_pause_nanoseconds = elapsed;
    }
    major_work_nanoseconds += elapsed;
    if (elapsed > major_max_slice_nanoseconds) {
        major_max_slice_nanoseconds = elapsed;
    }
}

static void record_major_slice(uint64_t started, const char *kind, size_t work,
                               int counted) {
    uint64_t elapsed = elapsed_nanoseconds(started);
    pause_nanoseconds += elapsed;
    if (elapsed > max_pause_nanoseconds) {
        max_pause_nanoseconds = elapsed;
    }
    major_work_nanoseconds += elapsed;
    if (elapsed > major_max_slice_nanoseconds) {
        major_max_slice_nanoseconds = elapsed;
    }
    if (counted) {
        ++major_slices;
        ++incremental_slices;
    }
    if (trace_slices && counted) {
        fprintf(stderr, "vaca_gc slice=%" PRIu64 " phase=%s work=%zu"
                        " gray=%zu pause_ms=%.3f\n",
                incremental_slices, kind, work, mark_count,
                (double)elapsed / 1000000.0);
    }
}

static void transition_sweep(void) {
    assert(phase == GC_MARK);
    weak_slots_clear_targets(1);
    sweep_old = old_objects;
    sweep_epoch ^= OBJECT_SWEEP_EPOCH;
    old_objects = NULL;
    phase = GC_SWEEP;
}

static void major_mark_slice(size_t budget, int complete) {
    if (phase != GC_MARK) {
        return;
    }
    uint64_t started = now_nanoseconds();
    uint64_t deadline = complete || !started ? 0
        : started + (uint64_t)slice_microseconds * 1000u;
    size_t work = 0;
    collecting = 1;
    scan_roots();
    while (mark_count) {
        if (!complete && work >= budget) {
            break;
        }
        if (deadline && work && now_nanoseconds() >= deadline) {
            break;
        }
        MarkEntry entry = mark_stack[--mark_count];
        Object *object = entry.object;
        if (entry.offset == 0) {
            object->pins_and_flags &= ~OBJECT_RESCAN;
        }
        if ((object->pins_and_flags & OBJECT_ELEMENT_SCAN) && object->scan) {
            if (entry.offset >= object->count) {
                object->pins_and_flags &= ~OBJECT_GRAY;
                continue;
            }
            size_t remaining = object->count - entry.offset;
            size_t allowance = complete ? remaining : budget - work;
            if (allowance > remaining) {
                allowance = remaining;
            }
            if (!allowance) {
                mark_push(object, entry.offset);
                break;
            }
            for (size_t i = 0; i < allowance; ++i) {
                object->scan(object->data + (entry.offset + i) * object->stride);
            }
            work += allowance;
            entry.offset += allowance;
            if (entry.offset < object->count) {
                mark_push(object, entry.offset);
            } else {
                object->pins_and_flags &= ~OBJECT_GRAY;
            }
        } else {
            scan_object(object);
            ++work;
            object->pins_and_flags &= ~OBJECT_GRAY;
        }
    }
    collecting = 0;
    record_major_slice(started, "mark", work, !complete);
    if (!mark_count) {
        transition_sweep();
    } else {
        size_t trigger = slice_objects / 4;
        slice_countdown = trigger ? trigger : 1;
    }
}

static void major_complete(void) {
    assert(phase == GC_SWEEP && !sweep_old);
    phase = GC_IDLE;
    collecting = 0;
    if (!suppress_completion) {
        ++collections;
        ++major_collections;
        adapt_pacing(major_live_before, major_freed_bytes, major_reason);
    }
    budget = heap_budget(old_bytes);
    debt = 0;
    update_soft_arming();
    if (trace && !suppress_completion) {
        fprintf(stderr, "vaca_gc collection=%" PRIu64 " reason=%s"
                        " live_bytes_before=%zu live_bytes_after=%zu"
                        " objects_before=%zu objects_after=%zu"
                        " reclaimed=%" PRIu64 " budget_bytes=%zu"
                        " growth_percent=%zu pause_ms=%.3f"
                        " kind=major young_before=%zu old_before=%zu"
                        " young_after=%zu old_after=%zu promoted=%" PRIu64
                        " remembered_slots=%zu slices=%" PRIu64
                        " max_slice_ms=%.3f\n",
                collections, reason_name(major_reason), major_live_before,
                live_bytes, major_objects_before, object_count,
                reclaimed - major_reclaimed_before, budget,
                scaled_growth_percent(),
                (double)major_work_nanoseconds / 1000000.0,
                major_young_before, major_old_before, young_bytes, old_bytes,
                promoted_objects - major_promoted_before, major_remembered_before,
                major_slices,
                (double)major_max_slice_nanoseconds / 1000000.0);
    }
}

static void major_sweep_slice(size_t budget, int complete) {
    if (phase != GC_SWEEP) {
        return;
    }
    uint64_t started = now_nanoseconds();
    uint64_t deadline = complete || !started ? 0
        : started + (uint64_t)slice_microseconds * 1000u;
    size_t work = 0;
    while (sweep_old) {
        if (!complete && work >= budget) {
            break;
        }
        if (deadline && work && now_nanoseconds() >= deadline) {
            break;
        }
        Object *object = sweep_old;
        sweep_old = object->next;
        if (object->pins_and_flags & OBJECT_MARKED) {
            object->pins_and_flags &= ~(OBJECT_MARKED | OBJECT_GRAY);
            link_old_object(object);
        } else {
            ObjectLayout layout = object_layout(object);
            old_bytes -= layout.footprint;
            major_freed_bytes += layout.footprint;
            --old_count;
            destroy(object, layout);
        }
        ++work;
    }
    record_major_slice(started, "sweep", work, !complete);
    if (!sweep_old) {
        major_complete();
    } else {
        size_t trigger = slice_objects / 4;
        slice_countdown = trigger ? trigger : 1;
    }
}

/* Finish an active major synchronously. Explicit collection attributes the
 * completed cycle to `reason`; automatic limits do the same. */
static void collect_major_complete_stopped(CollectionReason reason, Object *protected,
                                           Object *protected_second) {
    if (phase != GC_IDLE) {
        int restart = reason == GC_REASON_EXPLICIT
            || reason == GC_REASON_LIMIT || reason == GC_REASON_STRESS;
        if (restart) {
            major_reason = reason;
        }
        protect_objects(protected, protected_second);
        if (phase == GC_SWEEP && restart) {
            sweep_rescue(protected);
            sweep_rescue(protected_second);
        }
        suppress_completion = restart;
        while (phase == GC_MARK) {
            major_mark_slice(SIZE_MAX, 1);
        }
        while (phase == GC_SWEEP) {
            major_sweep_slice(SIZE_MAX, 1);
        }
        suppress_completion = 0;
        if (!restart) {
            return;
        }
    }
    begin_major(reason, protected, protected_second);
    while (phase == GC_MARK) {
        major_mark_slice(SIZE_MAX, 1);
    }
    while (phase == GC_SWEEP) {
        major_sweep_slice(SIZE_MAX, 1);
    }
}

static void collect_major_complete(CollectionReason reason, Object *protected,
                                   Object *protected_second) {
    stop_world();
    collect_major_complete_stopped(reason, protected, protected_second);
    resume_world();
}

static void collect_major_start_stopped(CollectionReason reason, Object *protected,
                                        Object *protected_second) {
    if (phase != GC_IDLE) {
        collect_major_complete_stopped(reason, protected, protected_second);
        return;
    }
    begin_major(reason, protected, protected_second);
    major_mark_slice(slice_objects, 0);
    size_t trigger = slice_objects / 4;
    slice_countdown = trigger ? trigger : 1;
}

static void collect_major_start(CollectionReason reason, Object *protected,
                                Object *protected_second) {
    stop_world();
    collect_major_start_stopped(reason, protected, protected_second);
    resume_world();
}

static void request_major(CollectionReason reason, Object *protected,
                          Object *protected_second) {
    if (incremental) {
        collect_major_start(reason, protected, protected_second);
    } else {
        collect_major_complete(reason, protected, protected_second);
    }
}

static void major_slice_if_due_stopped(int force) {
    if (phase == GC_IDLE) {
        return;
    }
    if (!force && slice_countdown) {
        --slice_countdown;
        return;
    }
    if (phase == GC_MARK) {
        major_mark_slice(slice_objects, 0);
    } else if (phase == GC_SWEEP) {
        major_sweep_slice(slice_objects, 0);
    }
    size_t trigger = slice_objects / 4;
    slice_countdown = trigger ? trigger : 1;
}

static void major_slice_if_due(int force) {
    if (phase == GC_IDLE || (!force && slice_countdown <= 1)) {
        /* The stopped body owns the exact countdown transition. Avoid a world
         * stop for countdown-only calls, including the final zero decrement. */
        if (phase != GC_IDLE && !force && slice_countdown) {
            --slice_countdown;
        }
        return;
    }
    stop_world();
    major_slice_if_due_stopped(force);
    resume_world();
}

/* A minor traces the nursery plus remembered old-to-young slots. Every
 * surviving young object is promoted in place; no old object is swept. */
static void collect_minor_stopped(CollectionReason reason, Object *protected,
                                  Object *protected_second) {
    if (!young_objects) {
        return;
    }
    uint64_t started = now_nanoseconds();
    size_t live_before = live_bytes;
    size_t objects_before = object_count;
    size_t young_before = young_bytes;
    size_t old_before = old_bytes;
    uint64_t reclaimed_before = reclaimed;
    uint64_t promoted_before = promoted_objects;
    size_t remembered_before = remembered_count;
    ++collections;
    ++minor_collections;
    ensure_mark_capacity(young_count + 1);
    mark_count = 0;
    collecting = 1;
    minor_marking = 1;
    scan_protected(protected, protected_second, 0);
    scan_roots();
    for (size_t i = 0; i < remembered_capacity; ++i) {
        RememberedSlot entry = remembered[i];
        if (entry.slot) {
            entry.scan(entry.slot);
        }
    }
    for (size_t i = 0; i < dirty_count; ++i) {
        Object *object = dirty_objects[i];
        if (object->pins_and_flags & OBJECT_OLD) {
            scan_object(object);
        } else if (!(object->pins_and_flags & OBJECT_MARKED)) {
            mark(object);
        }
    }
    drain_mark_stack();
    if (verify) {
        verify_marking = 1;
        for (Object *object = old_objects; object; object = object->next) {
            scan_object(object);
        }
        verify_marking = 0;
    }
    weak_slots_clear_targets(0);
    collecting = 0;
    minor_marking = 0;
    Object *object = young_objects;
    while (object) {
        Object *next = object->next;
        ObjectLayout layout = object_layout(object);
        if (object->pins_and_flags & OBJECT_MARKED) {
            object->pins_and_flags &= ~(OBJECT_MARKED | OBJECT_GRAY);
            link_old_object(object);
            old_bytes += layout.footprint;
            ++old_count;
            ++promoted_objects;
        } else {
            young_bytes -= layout.footprint;
            --young_count;
            destroy(object, layout);
        }
        object = next;
    }
    young_objects = NULL;
    young_bytes = 0;
    young_count = 0;
    remembered_clear();
    dirty_clear();
    size_t reclaimed_bytes = live_before - live_bytes;
    if (reclaimed_bytes >= debt) {
        debt = 0;
    } else {
        debt -= reclaimed_bytes;
    }
    update_soft_arming();
    uint64_t elapsed = elapsed_nanoseconds(started);
    pause_nanoseconds += elapsed;
    if (elapsed > max_pause_nanoseconds) {
        max_pause_nanoseconds = elapsed;
    }
    if (trace) {
        fprintf(stderr, "vaca_gc collection=%" PRIu64 " reason=%s"
                        " live_bytes_before=%zu live_bytes_after=%zu"
                        " objects_before=%zu objects_after=%zu"
                        " reclaimed=%" PRIu64 " budget_bytes=%zu"
                        " growth_percent=%zu pause_ms=%.3f"
                        " kind=minor young_before=%zu old_before=%zu"
                        " young_after=%zu old_after=%zu promoted=%" PRIu64
                        " remembered_slots=%zu slices=0 max_slice_ms=%.3f\n",
                collections, reason_name(reason), live_before, live_bytes,
                objects_before, object_count, reclaimed - reclaimed_before,
                budget, scaled_growth_percent(), (double)elapsed / 1000000.0,
                young_before, old_before, young_bytes, old_bytes,
                promoted_objects - promoted_before, remembered_before,
                (double)elapsed / 1000000.0);
    }
}

static void collect_minor(CollectionReason reason, Object *protected,
                          Object *protected_second) {
    if (!young_objects) {
        return;
    }
    stop_world();
    collect_minor_stopped(reason, protected, protected_second);
    resume_world();
}

static size_t minor_generation_work(void) {
    return young_count + remembered_count + dirty_count;
}

static int minor_work_is_bounded(void) {
    /* Large scan-expensive objects already bypass the nursery. Keep the minor
     * worklist, remembered set, dirty set, and weak-slot registry bounded as
     * well; every minor walks all weak slots, including old targets, so every
     * call site must gate collect_minor on this check. */
    return minor_generation_work() + weak_slot_count <= MINOR_WORK_LIMIT;
}

/* Trigger a minor when bounded work reaches the limit, before a large byte
 * budget can force the allocation path into a major collection. Require enough
 * fresh generation work so a nearly full persistent weak-slot registry cannot
 * make every allocation start another minor. */
static int minor_work_limit_due(void) {
    size_t generation = minor_generation_work();
    size_t total = generation + weak_slot_count;
    return generation >= MINOR_WORK_LIMIT / 2 && total >= MINOR_WORK_LIMIT
        && minor_work_is_bounded();
}

/* An operation that adds several work units at once can jump over the exact
 * limit and skip the trigger above. Collect the bounded minor before the
 * jump when it would cross the limit while the minor still fits the bound
 * before and after the jump, so the work does not overshoot past
 * MINOR_WORK_LIMIT. */
static void minor_work_jump_collect(size_t jump, Object *protected,
                                    Object *protected_second) {
    size_t generation = minor_generation_work();
    size_t total = generation + weak_slot_count;
    if (phase == GC_IDLE && generational && young_objects
        && generation >= MINOR_WORK_LIMIT / 2 && total < MINOR_WORK_LIMIT
        && total + jump > MINOR_WORK_LIMIT && minor_work_is_bounded()
        && weak_slot_count + jump <= MINOR_WORK_LIMIT) {
        collect_minor(GC_REASON_BUDGET, protected, protected_second);
    }
}

/* Explicit collection is safe from generated code and native code running on a
 * registered mutator thread while its root frames are active. */
void vaca_gc_collect(void) {
    ensure_mutator();
    current_mutator->allocation_result = NULL;
    current_mutator->protected[0] = NULL;
    current_mutator->protected[1] = NULL;
    heap_acquire();
    collect_major_complete(GC_REASON_EXPLICIT, NULL, NULL);
    heap_release();
}

static int64_t stat_unlocked(int64_t field) {
    switch (field) {
    case VACA_GC_STAT_LIVE_BYTES:
        return (int64_t)live_bytes;
    case VACA_GC_STAT_OBJECT_COUNT:
        return (int64_t)object_count;
    case VACA_GC_STAT_ALLOCATIONS:
        return (int64_t)allocations;
    case VACA_GC_STAT_GROWTHS:
        return (int64_t)growths;
    case VACA_GC_STAT_COLLECTIONS:
        return (int64_t)collections;
    case VACA_GC_STAT_RECLAIMED:
        return (int64_t)reclaimed;
    case VACA_GC_STAT_PEAK_BYTES:
        return (int64_t)peak_bytes;
    case VACA_GC_STAT_PAUSE_NANOSECONDS:
        return (int64_t)pause_nanoseconds;
    case VACA_GC_STAT_MAX_PAUSE_NANOSECONDS:
        return (int64_t)max_pause_nanoseconds;
    case VACA_GC_STAT_MINOR_COLLECTIONS:
        return (int64_t)minor_collections;
    case VACA_GC_STAT_MAJOR_COLLECTIONS:
        return (int64_t)major_collections;
    case VACA_GC_STAT_PROMOTED_OBJECTS:
        return (int64_t)promoted_objects;
    case VACA_GC_STAT_REMEMBERED_SLOTS:
        return (int64_t)remembered_count;
    case VACA_GC_STAT_YOUNG_BYTES:
        return (int64_t)young_bytes;
    case VACA_GC_STAT_OLD_BYTES:
        return (int64_t)old_bytes;
    case VACA_GC_STAT_INCREMENTAL_SLICES:
        return (int64_t)incremental_slices;
    case VACA_GC_STAT_ADDRESS_INDEX_BUILDS:
        return (int64_t)address_index_builds;
    case VACA_GC_STAT_BASE_INDEX_BUILDS:
        return (int64_t)base_index_builds;
    default:
        return 0;
    }
}

int64_t vaca_gc_stat(int64_t field) {
    if (finished && !current_mutator) {
        return stat_unlocked(field);
    }
    ensure_mutator();
    heap_acquire();
    int64_t result = stat_unlocked(field);
    heap_release();
    return result;
}

/* `protected` objects are held only in native storage while this allocation
 * may collect. Generated Vaca callers root their arguments in a frame; C
 * runtime helpers use these hooks when growing a buffer that is not otherwise
 * reachable. Vector growth supplies both the handle and the old buffer. */
static Object *allocate(uint64_t size, Scanner scan, Object *protected,
                        Object *protected_second, size_t flags) {
    ensure_mutator();
    /* A previous result live across this allocation is already in a generated
     * root. Native callers supply their unrooted inputs explicitly below. */
    current_mutator->allocation_result = NULL;
    current_mutator->protected[0] = protected;
    current_mutator->protected[1] = protected_second;
    heap_acquire();
    if (collecting) {
        gc_fatal("allocate", "managed allocation during collection");
    }
    if (!size) {
        size = 1;
    }
    if (size > SIZE_MAX - offsetof(Object, data)) {
        gc_alloc_fatal("allocate", "managed allocation size overflow", size);
    }
    size_t bytes = offsetof(Object, data) + (size_t)size;
    size_t class_index = size_class_index(bytes);
    size_t footprint = class_index == SIZE_CLASS_NONE ? bytes : size_classes[class_index];
    int large = generational && scan && bytes >= large_threshold;
    int stressed = 0;
    if (phase != GC_IDLE) {
        protect_objects(protected, protected_second);
        if (stress) {
            collect_major_complete(GC_REASON_STRESS, protected, protected_second);
            stressed = 1;
        } else {
            major_slice_if_due(stress_slice);
            if (phase != GC_IDLE && exceeds_heap_limit(footprint)) {
                collect_major_complete(GC_REASON_LIMIT, protected,
                                       protected_second);
            }
        }
    }
    if (!stressed && stress && phase == GC_IDLE) {
        collect_major_complete(GC_REASON_STRESS, protected, protected_second);
        stressed = 1;
    } else if (!stressed && stress_minor && generational && phase == GC_IDLE
               && young_objects && minor_work_is_bounded()) {
        collect_minor(GC_REASON_STRESS, protected, protected_second);
    }
    if (!stressed && phase == GC_IDLE) {
        if (generational) {
            /* Do not let a large byte budget turn small-object churn into a
             * synchronous major: trigger a minor when the bounded work limit
             * is reached, while the minor can still run within that bound. */
            int minor_due = 0;
            if (!large && young_objects) {
                int budget_due = young_bytes
                    && (young_bytes >= nursery_budget
                        || footprint > nursery_budget - young_bytes);
                minor_due = minor_work_limit_due() || budget_due;
            }
            if (minor_due) {
                if (minor_work_is_bounded()) {
                    collect_minor(GC_REASON_BUDGET, protected,
                                  protected_second);
                } else {
                    request_major(GC_REASON_BUDGET, protected,
                                  protected_second);
                }
            }
            if (exceeds_soft_limit(footprint)) {
                if (young_objects && minor_work_is_bounded()) {
                    collect_minor(GC_REASON_SOFT, protected, protected_second);
                }
                if (exceeds_soft_limit(footprint)) {
                    request_major(GC_REASON_SOFT, protected, protected_second);
                }
            }
            /* A nursery or soft-limit trigger above may already have started a
             * major cycle. Do not restart or synchronously finish it from the
             * ordinary budget path; let its bounded slices make progress. */
            if (phase == GC_IDLE
                && (debt >= budget || footprint >= budget - debt)) {
                if (!large && young_objects && minor_work_is_bounded()) {
                    collect_minor(GC_REASON_BUDGET, protected,
                                  protected_second);
                }
                if (debt >= budget || footprint >= budget - debt) {
                    request_major(GC_REASON_BUDGET, protected,
                                  protected_second);
                }
            }
        } else {
            int over_limit = exceeds_heap_limit(footprint);
            int over_soft = exceeds_soft_limit(footprint);
            if (debt >= budget || footprint >= budget - debt
                || over_limit || over_soft) {
                CollectionReason reason = GC_REASON_BUDGET;
                if (over_limit) {
                    reason = GC_REASON_LIMIT;
                } else if (over_soft) {
                    reason = GC_REASON_SOFT;
                }
                if (over_limit) {
                    collect_major_complete(reason, protected, protected_second);
                } else {
                    request_major(reason, protected, protected_second);
                }
            }
        }
    }
    if (exceeds_heap_limit(footprint)) {
        collect_major_complete(GC_REASON_LIMIT, protected, protected_second);
        if (exceeds_heap_limit(footprint)) {
            heap_limit_exceeded(footprint);
        }
    }
    if (footprint > SIZE_MAX - live_bytes || footprint > SIZE_MAX - debt) {
        gc_alloc_fatal("allocate", "managed heap accounting overflow", footprint);
    }
    int old = phase != GC_IDLE || !generational || large;
    Object *object = class_index == SIZE_CLASS_NONE ? malloc(bytes) : allocate_small(class_index);
    if (!object) {
        gc_alloc_fatal("allocate", "managed heap allocation failed", bytes);
    }
    if (class_index == SIZE_CLASS_NONE) {
        note_heap_range(object, bytes);
    }
    *object = (Object){
        .next = young_objects,
        .scan = scan,
        .size = (size_t)size,
        .count = 1,
        .pins_and_flags = flags,
    };
    if (old) {
        link_old_object(object);
        old_bytes += footprint;
        ++old_count;
    } else {
        young_objects = object;
        young_bytes += footprint;
        ++young_count;
    }
    ++allocations;
    ++object_count;
    debt += footprint;
    live_bytes += footprint;
    if (live_bytes > peak_bytes) {
        peak_bytes = live_bytes;
    }
    base_insert(object);
    if (address_ready) {
        address_root = address_insert(address_root, address_node_acquire(object));
    }
    current_mutator->allocation_result = object;
    heap_release();
    return object;
}

void *vaca_gc_alloc(uint64_t size, Scanner scan) {
    return allocate(size, scan, NULL, NULL, 0)->data;
}

/* Internal compiler hook: invoke finalize(data) when a non-vector managed
 * object is swept. Non-vector Object.stride is otherwise unused. The finalizer
 * must not allocate, collect, or mutate roots; it is called on the owner
 * thread from destroy(). */
void vaca_gc_set_finalizer(void *data, Finalizer finalize) {
    if (!data || !finalize) {
        return;
    }
    ensure_mutator();
    heap_acquire();
    Object *object = header(data);
    if (object->pins_and_flags & OBJECT_VECTOR) {
        gc_fatal("set_finalizer", "vector objects cannot register finalizers");
    }
    object->stride = (size_t)(uintptr_t)finalize;
    object->pins_and_flags |= OBJECT_FINALIZER;
    heap_release();
}

/* Create a non-owning weak handle for the managed allocation containing
 * `pointer`. Stack, literal, and native addresses have no weak referent. */
void *vaca_gc_weak_new(const void *pointer) {
    ensure_mutator();
    heap_acquire();
    if (finished || collecting) {
        heap_release();
        return NULL;
    }
    Object *target = find_indexed(pointer);
    if (!target) {
        heap_release();
        return NULL;
    }
    /* An unmarked target still on the sweep list can be reclaimed while the
     * slot allocation below runs. Rescue it once here instead of searching the
     * whole sweep list from every weak_get. */
    if (phase == GC_SWEEP) {
        sweep_rescue(target);
    }
    /* Keep the target alive if creating the slot triggers a collection. */
    minor_work_jump_collect(2, target, NULL);
    Object *object = allocate(sizeof(WeakSlot), NULL, target, NULL, 0);
    WeakSlot *slot = (WeakSlot *)object->data;
    size_t offset = (size_t)((const unsigned char *)pointer
                             - (const unsigned char *)target->data);
    assert(offset < target->size);
    slot->target = target;
    slot->offset = offset;
    slot->next = weak_slots;
    slot->previous = NULL;
    if (weak_slots) {
        weak_slots->previous = slot;
    }
    weak_slots = slot;
    ++weak_slot_count;
    /* Only mark the object as a registered weak slot once its payload and
     * list links are initialized. */
    object->pins_and_flags |= OBJECT_WEAK_SLOT;
    heap_release();
    return slot;
}

void *vaca_gc_weak_get(void *slot_address, void *fallback) {
    ensure_mutator();
    heap_acquire();
    WeakSlot *slot = slot_address;
    void *result = fallback;
    if (slot && slot->target) {
        Object *target = slot->target;
        /* Slots are cleared before each sweep, so a surviving target is either
         * marked in the pending sweep list or already back on the live list.
         * weak_new rescues targets that become reachable during a sweep. */
        result = (unsigned char *)target->data + slot->offset;
    }
    heap_release();
    return result;
}

int64_t vaca_gc_weak_is_alive(void *slot_address) {
    ensure_mutator();
    heap_acquire();
    WeakSlot *slot = slot_address;
    int64_t result = slot && slot->target ? 1 : 0;
    heap_release();
    return result;
}

/* Grow a byte buffer. `previous` is the managed allocation being replaced; the
 * allocator marks it for the duration of the collection because generated
 * standard-library helpers keep it only in native stack slots, then copies its
 * bytes into the replacement. */
void *vaca_gc_bytes(void *previous, uint64_t size) {
    Object *old = previous ? header(previous) : NULL;
    Object *buffer = allocate(size, NULL, old, NULL, 0);
    if (old) {
        ++growths;
        memcpy(buffer->data, previous, old->size < size ? old->size : (size_t)size);
    }
    return buffer->data;
}

static void scan_inline_vector(const InlineVector *inline_vector,
                               uint64_t count) {
    const Vector *vector = &inline_vector->base;
    if (!vector->scan_element) {
        return;
    }
    uint64_t stride = vector_stride(vector);
    for (uint64_t i = 0; i < count; ++i) {
        vector->scan_element(inline_vector->inline_data + i * stride);
    }
}

static void scan_vector(const void *address) {
    const Vector *vector = address;
    const Object *object = header(vector);
    const InlineVector *inline_vector = VECTOR_INLINE_CAPACITY(object->stride)
        ? (const InlineVector *)vector : NULL;
    uint64_t frozen = inline_vector ? vector_inline_frozen(object) : 0;
    if (inline_vector && vector->data == inline_vector->inline_data) {
        uint64_t count = vector->length;
        if (frozen > count) {
            count = frozen;
        }
        scan_inline_vector(inline_vector, count);
        return;
    }
    if (vector->data) {
        vaca_gc_mark(vector->data);
    }
    if (inline_vector && frozen) {
        scan_inline_vector(inline_vector, frozen);
    }
}

void vaca_gc_vec_push_commit(Vector *vector, const void *slot, Scanner scan,
                             uint64_t length) {
    if (!vector || !vector->data) {
        gc_fatal("vec_push_commit", "vector has no backing storage");
    }
    int inline_after = vector_uses_inline_storage(vector);
    Object *owner = inline_after ? header(vector) : header(vector->data);
    if (scan) {
        barrier_owner(owner, slot, scan);
    }
    vector->length = length;
    if (!inline_after) {
        header(vector->data)->count = (size_t)length;
    }
}

Vector *vaca_gc_vec_new(Scanner element, uint64_t stride) {
    uint64_t capacity = VECTOR_INLINE_CAPACITY(stride);
    size_t header_size = capacity ? sizeof(InlineVector) : sizeof(Vector);
    Object *object = allocate(header_size, scan_vector, NULL, NULL,
                              OBJECT_VECTOR);
    object->stride = (size_t)stride;
    object->count = 0;
    if (capacity) {
        InlineVector *vector = (InlineVector *)object->data;
        *vector = (InlineVector){
            .base = {.scan_element = element},
        };
        vector->base.data = vector->inline_data;
        vector->base.capacity = capacity;
        return &vector->base;
    }
    Vector *vector = (Vector *)object->data;
    *vector = (Vector){.scan_element = element};
    return vector;
}

/* Grow a vector until it can hold at least `required` elements. Push and
 * reserve share this path so inline pins, detached generations, and remembered
 * slots keep exactly the same behavior. */
static void vector_grow(Vector *vector, uint64_t required, const char *operation) {
    if (required <= vector->capacity) {
        return;
    }
    Object *handle = header(vector);
    uint64_t stride = (uint64_t)handle->stride;
    int inline_storage = vector_uses_inline_storage(vector);
    InlineVector *inline_vector = inline_storage
        ? (InlineVector *)vector : NULL;
    Object *old_buffer = inline_storage || !vector->data
        ? NULL : header(vector->data);
    uint64_t capacity = vector->capacity;
    do {
        if (capacity < 4) {
            capacity = 4;
        } else if (capacity > UINT64_MAX / 2) {
            gc_fatal(operation, "vector capacity overflow");
        } else {
            capacity *= 2;
        }
    } while (capacity < required);
    uint64_t width = stride ? stride : 1;
    if (capacity > SIZE_MAX / width) {
        gc_fatal(operation, "vector capacity overflow");
    }
    Object *buffer = allocate(capacity * width, vector->scan_element,
                              handle, old_buffer, OBJECT_ELEMENT_SCAN);
    buffer->count = (size_t)vector->length;
    buffer->stride = (size_t)stride;
    if (stride && vector->length) {
        memcpy(buffer->data, vector->data, (size_t)(vector->length * stride));
        if (generational && buffer->scan
            && (buffer->pins_and_flags & OBJECT_OLD)) {
            /* The copied elements may include young values. The old buffer
             * is protected for this collection; the replacement buffer is
             * new, so record its managed slots for the next minor. */
            minor_work_jump_collect(vector->length, handle, buffer);
            for (uint64_t i = 0; i < vector->length; ++i) {
                remember_slot(buffer->data + i * stride, buffer->scan);
            }
        }
    }
    if (inline_storage) {
        if (vector_inline_pins(handle)) {
            /* Native code still holds an address in this inline generation.
             * Treat it like a detached pinned buffer until the last inline
             * pin is released. */
            if (vector_inline_frozen(handle) < vector->length) {
                vector_set_inline_frozen(handle, vector->length);
            }
            if (generational && vector->scan_element
                && (handle->pins_and_flags & OBJECT_OLD)) {
                uint64_t frozen = vector_inline_frozen(handle);
                minor_work_jump_collect(frozen, handle, buffer);
                for (uint64_t i = 0; i < frozen; ++i) {
                    remember_slot(inline_vector->inline_data + i * stride,
                                  vector->scan_element);
                }
            }
        } else {
            if (vector->scan_element) {
                memset(inline_vector->inline_data, 0,
                       sizeof(inline_vector->inline_data));
            }
            vector_set_inline_frozen(handle, 0);
        }
    }
    vector->data = buffer->data;
    vector->capacity = capacity;
    barrier_owner(handle, &vector->data, scan_vector);
    ++growths;
}

void vaca_gc_vec_reserve(Vector *vector, uint64_t additional) {
    if (additional > (uint64_t)INT64_MAX
        || additional > UINT64_MAX - vector->length) {
        gc_fatal("vec_reserve", "vector capacity overflow");
    }
    vector_grow(vector, vector->length + additional, "vec_reserve");
}

void vaca_gc_vec_push(Vector *vector, const void *element, uint64_t stride, uint64_t size) {
    Object *handle = header(vector);
    if ((uint64_t)handle->stride != stride) {
        gc_fatal("vec_push", "vector element stride changed");
    }
    vector_grow(vector, vector->length + 1, "vec_push");
    unsigned char *slot = vector->data + vector->length * stride;
    if (size) {
        memcpy(slot, element, (size_t)size);
    }
    int inline_after = vector_uses_inline_storage(vector);
    if (vector->scan_element) {
        barrier_owner(inline_after ? handle : header(vector->data),
                      slot, vector->scan_element);
    }
    uint64_t length = ++vector->length;
    if (!inline_after) {
        header(vector->data)->count = (size_t)length;
    }
}

void vaca_gc_vec_truncate(Vector *vector, uint64_t length) {
    if (length > vector->length) {
        gc_fatal("vec_truncate", "vector truncation length is invalid");
    }
    Object *handle = header(vector);
    if (vector_uses_inline_storage(vector)) {
        InlineVector *inline_vector = (InlineVector *)vector;
        if (length < vector->length) {
            if (vector_inline_pins(handle)) {
                /* A native pin may still read a truncated inline slot. Keep
                 * the pre-truncation generation traced until the last pin is
                 * released instead of clearing slots under the pointer. */
                if (vector_inline_frozen(handle) < vector->length) {
                    vector_set_inline_frozen(handle, vector->length);
                }
            } else {
                if (vector->scan_element) {
                    vector_clear_inline(inline_vector, handle->stride, length,
                                        vector->length);
                }
                vector_set_inline_frozen(handle, 0);
            }
        }
    } else if (vector->data) {
        header(vector->data)->count = (size_t)length;
    }
    vector->length = length;
}
