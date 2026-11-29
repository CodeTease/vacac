/* Single-mutator tracing. Only allocation and growth can collect. The LLVM
 * backend emits the typed scanners and links this file in --gc=precise mode. */
#include <assert.h>
#include <inttypes.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef void (*Scanner)(const void *);

typedef struct {
    const void *address;
    Scanner scan;
} Root;

typedef struct Frame {
    struct Frame *previous;
    const Root *roots;
    uint64_t count;
} Frame;

typedef struct Object {
    struct Object *next, *work_next;
    Scanner scan;
    size_t size, count, stride;
    size_t pins;
    int marked;
    _Alignas(max_align_t) unsigned char data[];
} Object;

/* The first three fields are also read directly by generated LLVM code. */
typedef struct {
    unsigned char *data;
    uint64_t length, capacity;
    Scanner scan_element;
} Vector;

static Frame *frames;
static Scanner scan_globals;
static Object *objects, *work;
static Object **address_index;
static size_t index_capacity, pinned_objects;
static int index_ready, stress, stats;
static size_t minimum_budget = 256 * 1024, budget, debt, live_bytes, peak_bytes;
static size_t object_count;
static uint64_t allocations, growths, collections, reclaimed, roots_scanned;

static Object *header(const void *data) {
    return (Object *)((const unsigned char *)data - offsetof(Object, data));
}

void vaca_gc_enter(Frame *frame, const Root *roots, uint64_t count) {
    *frame = (Frame){frames, roots, count};
    frames = frame;
}

void vaca_gc_leave(Frame *frame) {
    assert(frames == frame);
    frames = frame->previous;
}

static void destroy(Object *object) {
    live_bytes -= offsetof(Object, data) + object->size;
    --object_count;
    ++reclaimed;
    free(object);
}

void vaca_gc_finish(void) {
    assert(!frames);
    uint64_t pre_exit_reclaimed = reclaimed;
    while (objects) {
        Object *object = objects;
        objects = object->next;
        destroy(object);
    }
    free(address_index);
    assert(!object_count && !live_bytes);
    if (stats) {
        fprintf(stderr, "vaca_gc allocations=%" PRIu64 " growths=%" PRIu64
                        " collections=%" PRIu64 " reclaimed=%" PRIu64
                        " pre_exit_reclaimed=%" PRIu64 " roots_scanned=%" PRIu64
                        " managed_peak_bytes=%zu objects_at_exit=%zu\n",
                allocations, growths, collections, reclaimed, pre_exit_reclaimed,
                roots_scanned, peak_bytes, object_count);
    }
}

_Noreturn void vaca_gc_exit(int status) {
    /* Process exit and traps abandon the generated stack. No scanner runs. */
    frames = NULL;
    vaca_gc_finish();
    exit(status);
}

void vaca_gc_init(Scanner globals) {
    scan_globals = globals;
    stats = getenv("VACA_GC_STATS") != NULL;
    stress = getenv("VACA_GC_STRESS") != NULL;
    const char *setting = getenv("VACA_GC_THRESHOLD");
    if (setting && *setting) {
        size_t value = 0;
        for (; *setting; ++setting) {
            if (*setting < '0' || *setting > '9' || value > (SIZE_MAX - 9) / 10) {
                break;
            }
            value = value * 10 + (size_t)(*setting - '0');
        }
        if (!*setting && value) {
            minimum_budget = value;
        }
    }
    budget = minimum_budget;
}

static void mark(Object *object) {
    if (object && !object->marked) {
        object->marked = 1;
        object->work_next = work;
        work = object;
    }
}

/* Vectors and closure environments always contain a managed base or NULL. */
void vaca_gc_mark(const void *base) {
    if (base) {
        mark(header(base));
    }
}

static int compare_addresses(const void *left, const void *right) {
    uintptr_t a = (uintptr_t)(*(Object *const *)left)->data;
    uintptr_t b = (uintptr_t)(*(Object *const *)right)->data;
    return (a > b) - (a < b);
}

static void build_address_index(void) {
    if (index_capacity < object_count) {
        if (object_count > SIZE_MAX / sizeof(*address_index)) {
            vaca_gc_exit(1);
        }
        Object **index = realloc(address_index, object_count * sizeof(*index));
        if (!index) {
            vaca_gc_exit(1);
        }
        address_index = index;
        index_capacity = object_count;
    }
    size_t i = 0;
    for (Object *object = objects; object; object = object->next) {
        address_index[i++] = object;
    }
    qsort(address_index, object_count, sizeof(*address_index), compare_addresses);
    index_ready = 1;
}

static int contains(const Object *object, uintptr_t address) {
    return address - (uintptr_t)object->data < object->size;
}

/* Only typed string and raw-pointer slots take this path. A literal, argv,
 * native pointer or stack address is ignored unless it is in the managed heap. */
void vaca_gc_mark_address(const void *pointer) {
    if (!pointer || !object_count) {
        return;
    }
    if (!index_ready) {
        build_address_index();
    }
    uintptr_t address = (uintptr_t)pointer;
    size_t lo = 0, hi = object_count;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if ((uintptr_t)address_index[mid]->data <= address) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if (lo && contains(address_index[lo - 1], address)) {
        mark(address_index[lo - 1]);
    }
}

static Object *find_owner(const void *pointer) {
    if (pointer) {
        for (Object *object = objects; object; object = object->next) {
            if (contains(object, (uintptr_t)pointer)) {
                return object;
            }
        }
    }
    return NULL;
}

/* Native code may pin an address it retains beyond a synchronous call. */
void vaca_gc_pin(const void *pointer) {
    Object *object = find_owner(pointer);
    if (object) {
        if (object->pins == SIZE_MAX) {
            vaca_gc_exit(1);
        }
        if (!object->pins++) {
            ++pinned_objects;
        }
    }
}

void vaca_gc_unpin(const void *pointer) {
    Object *object = find_owner(pointer);
    if (object) {
        assert(object->pins);
        if (!--object->pins) {
            --pinned_objects;
        }
    }
}

static void collect(Object *protected) {
    ++collections;
    index_ready = 0;
    mark(protected);
    if (scan_globals) {
        scan_globals(NULL);
    }
    if (pinned_objects) {
        for (Object *object = objects; object; object = object->next) {
            if (object->pins) {
                mark(object);
            }
        }
    }
    for (const Frame *frame = frames; frame; frame = frame->previous) {
        roots_scanned += frame->count;
        for (uint64_t i = 0; i < frame->count; ++i) {
            frame->roots[i].scan(frame->roots[i].address);
        }
    }
    while (work) {
        Object *object = work;
        work = object->work_next;
        if (object->scan) {
            for (size_t i = 0; i < object->count; ++i) {
                object->scan(object->data + i * object->stride);
            }
        }
    }
    for (Object **link = &objects; *link;) {
        Object *object = *link;
        if (object->marked) {
            object->marked = 0;
            link = &object->next;
        } else {
            *link = object->next;
            destroy(object);
        }
    }
}

static Object *allocate(uint64_t size, Scanner scan, Object *protected) {
    if (!size) {
        size = 1;
    }
    if (size > SIZE_MAX - offsetof(Object, data)) {
        vaca_gc_exit(1);
    }
    size_t bytes = offsetof(Object, data) + (size_t)size;
    if (stress || debt >= budget || bytes >= budget - debt) {
        collect(protected);
        budget = live_bytes > minimum_budget ? live_bytes : minimum_budget;
        debt = 0;
    }
    if (bytes > SIZE_MAX - live_bytes || bytes > SIZE_MAX - debt) {
        vaca_gc_exit(1);
    }
    Object *object = malloc(bytes);
    if (!object) {
        vaca_gc_exit(1);
    }
    *object = (Object){.next = objects, .scan = scan, .size = (size_t)size, .count = 1};
    objects = object;
    ++allocations;
    ++object_count;
    debt += bytes;
    live_bytes += bytes;
    if (live_bytes > peak_bytes) {
        peak_bytes = live_bytes;
    }
    return object;
}

void *vaca_gc_alloc(uint64_t size, Scanner scan) {
    return allocate(size, scan, NULL)->data;
}

void *vaca_gc_bytes(void *previous, uint64_t size) {
    Object *old = previous ? header(previous) : NULL;
    Object *buffer = allocate(size, NULL, old);
    if (old) {
        ++growths;
        memcpy(buffer->data, previous, old->size < size ? old->size : (size_t)size);
    }
    return buffer->data;
}

static void scan_vector(const void *address) {
    const Vector *vector = address;
    vaca_gc_mark(vector->data);
}

Vector *vaca_gc_vec_new(Scanner element) {
    Vector *vector = vaca_gc_alloc(sizeof(*vector), scan_vector);
    *vector = (Vector){.scan_element = element};
    return vector;
}

void vaca_gc_vec_push(Vector *vector, const void *element, uint64_t stride, uint64_t size) {
    if (vector->length == vector->capacity) {
        uint64_t capacity = vector->capacity ? vector->capacity * 2 : 4;
        uint64_t width = stride ? stride : 1;
        if (capacity < vector->capacity || capacity > SIZE_MAX / width) {
            vaca_gc_exit(1);
        }
        Object *buffer = allocate(capacity * width, vector->scan_element, header(vector));
        buffer->count = (size_t)vector->length;
        buffer->stride = (size_t)stride;
        if (stride && vector->length) {
            memcpy(buffer->data, vector->data, (size_t)(vector->length * stride));
        }
        vector->data = buffer->data;
        vector->capacity = capacity;
        ++growths;
    }
    if (size) {
        memcpy(vector->data + vector->length * stride, element, (size_t)size);
    }
    header(vector->data)->count = (size_t)++vector->length;
}

void vaca_gc_vec_truncate(Vector *vector, uint64_t length) {
    if (length > vector->length) {
        vaca_gc_exit(1);
    }
    vector->length = length;
    if (vector->data) {
        header(vector->data)->count = (size_t)length;
    }
}
