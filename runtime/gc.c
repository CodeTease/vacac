/* Single-mutator tracing. Only allocation and growth can collect. The LLVM
 * backend emits the typed scanners and links this file in --gc=precise mode. */
#include <assert.h>
#include <inttypes.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "vaca_gc.h"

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

/* Native code may register C-owned aggregates whose fields point into the
 * managed heap. The scanner callback marks each managed field. */
struct vaca_gc_root {
    struct vaca_gc_root *next;
    const void *address;
    vaca_gc_scan_fn scan;
};

/* The mark bit shares the pin word so the header stays 48 bytes: list link,
 * scanner, payload size, element count, element stride, and pins/flags. */
typedef struct Object {
    struct Object *next;
    Scanner scan;
    size_t size, count, stride;
    size_t pins_and_flags;
    _Alignas(max_align_t) unsigned char data[];
} Object;

_Static_assert(offsetof(Object, data) % _Alignof(max_align_t) == 0,
               "GC object payload must preserve maximum alignment");

#define OBJECT_MARKED ((size_t)1)
#define OBJECT_PIN_UNIT ((size_t)2)
#define OBJECT_PIN_MAX (SIZE_MAX / OBJECT_PIN_UNIT)

static size_t object_pin_count(const Object *object) {
    return object->pins_and_flags >> 1;
}

/* The first three fields are also read directly by generated LLVM code. */
typedef struct {
    unsigned char *data;
    uint64_t length, capacity;
    Scanner scan_element;
} Vector;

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
#define SLAB_BYTES (32 * 1024)

typedef struct Slab {
    struct Slab *next;
    size_t class_index;
} Slab;

_Static_assert(sizeof(Slab) % _Alignof(max_align_t) == 0,
               "GC slab header must preserve object alignment");

/* Base-address hash table: most string and raw-pointer marks point at the
 * start of an allocation, so exact lookups avoid the interior-address index. */
#define BASE_TOMBSTONE ((Object *)(uintptr_t)1)

static Frame *frames;
static vaca_gc_root *native_roots;
static Scanner scan_globals;
static Object *objects;
static Object **base_index;
static size_t base_capacity, base_count, base_tombstones;
static Slab *slabs;
static Object *free_lists[SIZE_CLASS_COUNT];

/* The mark worklist is a reusable metadata buffer rather than an intrusive
 * object field, which keeps the per-object header small. No managed allocation
 * can happen during marking, so one entry per object is enough. */
static Object **mark_stack;
static size_t mark_capacity, mark_count;

/* Interior-address index: a treap keyed by each allocation's base address.
 * It is built lazily on the first interior lookup and then updated on every
 * allocation and sweep, so a collection never rebuilds or sorts it. */
typedef struct AddressNode {
    Object *object;
    struct AddressNode *left, *right;
    uint64_t priority;
} AddressNode;

static AddressNode *address_root, *address_spare;
static size_t pinned_objects;
static int address_ready, stress, stats, trace, collecting, finished;
static int adaptive_growth = 1, soft_armed = 1;
static size_t minimum_budget = 256 * 1024, budget, debt, live_bytes, peak_bytes;
static size_t growth_percent = 100, growth_scale_percent = 100;
static size_t maximum_heap = SIZE_MAX, soft_limit = SIZE_MAX;
static size_t object_count;
static uint64_t allocations, growths, collections, reclaimed, roots_scanned;
static uint64_t minor_collections, major_collections, promoted_objects;
static uint64_t incremental_slices;
static uint64_t pause_nanoseconds, max_pause_nanoseconds;

static uint64_t now_nanoseconds(void) {
    struct timespec timestamp;
    if (timespec_get(&timestamp, TIME_UTC) != TIME_UTC) {
        return 0;
    }
    return (uint64_t)timestamp.tv_sec * 1000000000u + (uint64_t)timestamp.tv_nsec;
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

/* Round a total object footprint (header plus payload) up to a size class. */
static size_t size_class_index(size_t bytes) {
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
    while (base_index[slot] && base_index[slot] != BASE_TOMBSTONE) {
        slot = (slot + 1) & mask;
    }
    base_index[slot] = object;
    ++base_count;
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
    for (Object *object = objects; object; object = object->next) {
        base_place(object);
    }
}

static Object *base_find(const void *pointer) {
    if (!base_capacity) {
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
    if (!base_capacity || !base_count) {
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

/* Register a C-owned aggregate. The scanner runs at every collection with the
 * same address and must mark each managed field with vaca_gc_mark_address.
 * Registration itself does not pin the contents; the callback keeps them
 * reachable while the root remains registered. */
vaca_gc_root *vaca_gc_root_register(const void *address, vaca_gc_scan_fn scan) {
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
    return root;
}

void vaca_gc_root_unregister(vaca_gc_root *root) {
    if (!root || finished) {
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
}

static void destroy(Object *object) {
    size_t bytes = offsetof(Object, data) + object->size;
    size_t class_index = size_class_index(bytes);
    size_t footprint = class_index == SIZE_CLASS_NONE ? bytes : size_classes[class_index];
    live_bytes -= footprint;
    --object_count;
    ++reclaimed;
    base_remove(object);
    if (address_ready) {
        address_root = address_erase(address_root, object);
    }
    object->pins_and_flags = 0;
    if (class_index == SIZE_CLASS_NONE) {
        free(object);
    } else {
        object->next = free_lists[class_index];
        free_lists[class_index] = object;
    }
}

void vaca_gc_finish(void) {
    assert(!frames);
    finished = 1;
    collecting = 0;
    uint64_t pre_exit_reclaimed = reclaimed;
    size_t objects_at_exit = object_count;
    while (objects) {
        Object *object = objects;
        objects = object->next;
        destroy(object);
    }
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
    free(base_index);
    base_index = NULL;
    base_capacity = 0;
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
                minor_collections, major_collections, promoted_objects, (size_t)0,
                (size_t)0, live_bytes, incremental_slices);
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
    trace = getenv("VACA_GC_TRACE") != NULL;
    stress = getenv("VACA_GC_STRESS") != NULL;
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
    budget = heap_budget(0);
    update_soft_arming();
}

static void ensure_mark_capacity(size_t capacity) {
    if (capacity <= mark_capacity) {
        return;
    }
    if (capacity > SIZE_MAX / sizeof(*mark_stack)) {
        gc_fatal("mark_stack", "GC mark stack is too large");
    }
    size_t bytes = capacity * sizeof(*mark_stack);
    Object **stack = realloc(mark_stack, bytes);
    if (!stack) {
        gc_alloc_fatal("mark_stack", "cannot allocate the GC mark stack", bytes);
    }
    mark_stack = stack;
    mark_capacity = capacity;
}

static void mark(Object *object) {
    if (object && !(object->pins_and_flags & OBJECT_MARKED)) {
        object->pins_and_flags |= OBJECT_MARKED;
        if (mark_count == mark_capacity) {
            size_t capacity = mark_capacity ? mark_capacity * 2 : 64;
            if (capacity < mark_capacity) {
                gc_fatal("mark_stack", "GC mark stack is too large");
            }
            ensure_mark_capacity(capacity);
        }
        mark_stack[mark_count++] = object;
    }
}

/* Vectors and closure environments always contain a managed base or NULL. */
void vaca_gc_mark(const void *base) {
    if (!collecting) {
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
    for (Object *object = objects; object; object = object->next) {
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
    if (!collecting) {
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
void vaca_gc_pin(const void *pointer) {
    Object *object = find_owner(pointer);
    if (object) {
        if (object_pin_count(object) == OBJECT_PIN_MAX) {
            gc_fatal("pin", "managed allocation pin count overflow");
        }
        if (!object_pin_count(object)) {
            ++pinned_objects;
        }
        object->pins_and_flags += OBJECT_PIN_UNIT;
    }
}

void vaca_gc_unpin(const void *pointer) {
    Object *object = find_owner(pointer);
    if (object) {
        assert(object_pin_count(object));
        if (object_pin_count(object) == 1) {
            --pinned_objects;
        }
        object->pins_and_flags -= OBJECT_PIN_UNIT;
    }
}

typedef enum {
    GC_REASON_EXPLICIT,
    GC_REASON_BUDGET,
    GC_REASON_STRESS,
    GC_REASON_LIMIT,
    GC_REASON_SOFT
} CollectionReason;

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
static void adapt_pacing(size_t live_before, size_t live_after,
                         CollectionReason reason) {
    if (!adaptive_growth || !live_before
        || reason == GC_REASON_STRESS || reason == GC_REASON_LIMIT) {
        return;
    }
    size_t reclaimed_bytes = live_before - live_after;
    if (reclaimed_bytes >= live_before / 3) {
        size_t step = growth_scale_percent / 4;
        if (!step) {
            step = 1;
        }
        growth_scale_percent += step;
        if (growth_scale_percent > 400) {
            growth_scale_percent = 400;
        }
    } else if (reclaimed_bytes <= live_before / 8
               && growth_scale_percent > 100) {
        size_t step = growth_scale_percent / 8;
        if (!step) {
            step = 1;
        }
        growth_scale_percent = growth_scale_percent > 100 + step
            ? growth_scale_percent - step : 100;
    }
}

static void collect(CollectionReason reason, Object *protected) {
    uint64_t started = now_nanoseconds();
    size_t live_before = live_bytes;
    size_t objects_before = object_count;
    uint64_t reclaimed_before = reclaimed;
    ++collections;
    ++major_collections;
    ensure_mark_capacity(object_count);
    mark_count = 0;
    collecting = 1;
    mark(protected);
    if (scan_globals) {
        scan_globals(NULL);
    }
    if (pinned_objects) {
        for (Object *object = objects; object; object = object->next) {
            if (object_pin_count(object)) {
                mark(object);
            }
        }
    }
    for (vaca_gc_root *root = native_roots; root; root = root->next) {
        ++roots_scanned;
        root->scan(root->address);
    }
    for (const Frame *frame = frames; frame; frame = frame->previous) {
        roots_scanned += frame->count;
        for (uint64_t i = 0; i < frame->count; ++i) {
            frame->roots[i].scan(frame->roots[i].address);
        }
    }
    while (mark_count) {
        Object *object = mark_stack[--mark_count];
        if (object->scan) {
            for (size_t i = 0; i < object->count; ++i) {
                object->scan(object->data + i * object->stride);
            }
        }
    }
    for (Object **link = &objects; *link;) {
        Object *object = *link;
        if (object->pins_and_flags & OBJECT_MARKED) {
            object->pins_and_flags &= ~OBJECT_MARKED;
            link = &object->next;
        } else {
            *link = object->next;
            destroy(object);
        }
    }
    collecting = 0;
    adapt_pacing(live_before, live_bytes, reason);
    budget = heap_budget(live_bytes);
    debt = 0;
    update_soft_arming();
    uint64_t elapsed = now_nanoseconds() - started;
    pause_nanoseconds += elapsed;
    if (elapsed > max_pause_nanoseconds) {
        max_pause_nanoseconds = elapsed;
    }
    if (trace) {
        fprintf(stderr, "vaca_gc collection=%" PRIu64 " reason=%s"
                        " live_bytes_before=%zu live_bytes_after=%zu"
                        " objects_before=%zu objects_after=%zu"
                        " reclaimed=%" PRIu64 " budget_bytes=%zu"
                        " growth_percent=%zu pause_ms=%.3f\n",
                collections, reason_name(reason), live_before, live_bytes,
                objects_before, object_count, reclaimed - reclaimed_before,
                budget, scaled_growth_percent(), (double)elapsed / 1000000.0);
    }
}

/* Explicit collection is safe from generated code and native code that runs
 * on the single mutator thread while a root frame is active. */
void vaca_gc_collect(void) {
    collect(GC_REASON_EXPLICIT, NULL);
}

int64_t vaca_gc_stat(int64_t field) {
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
        return 0;
    case VACA_GC_STAT_YOUNG_BYTES:
        return 0;
    case VACA_GC_STAT_OLD_BYTES:
        return (int64_t)live_bytes;
    case VACA_GC_STAT_INCREMENTAL_SLICES:
        return (int64_t)incremental_slices;
    default:
        return 0;
    }
}

/* `protected` marks an allocation that the caller holds only in native storage
 * while this allocation may collect. Generated Vaca callers root their
 * arguments in a frame; C runtime helpers use this hook when growing a buffer
 * that is not otherwise reachable. */
static Object *allocate(uint64_t size, Scanner scan, Object *protected) {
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
    int over_limit = exceeds_heap_limit(footprint);
    int over_soft = exceeds_soft_limit(footprint);
    if (stress || debt >= budget || footprint >= budget - debt
        || over_limit || over_soft) {
        CollectionReason reason = GC_REASON_BUDGET;
        if (stress) {
            reason = GC_REASON_STRESS;
        } else if (over_limit) {
            reason = GC_REASON_LIMIT;
        } else if (over_soft) {
            reason = GC_REASON_SOFT;
        }
        collect(reason, protected);
        if (exceeds_heap_limit(footprint)) {
            heap_limit_exceeded(footprint);
        }
    }
    if (footprint > SIZE_MAX - live_bytes || footprint > SIZE_MAX - debt) {
        gc_alloc_fatal("allocate", "managed heap accounting overflow", footprint);
    }
    Object *object = class_index == SIZE_CLASS_NONE ? malloc(bytes) : allocate_small(class_index);
    if (!object) {
        gc_alloc_fatal("allocate", "managed heap allocation failed", bytes);
    }
    *object = (Object){.next = objects, .scan = scan, .size = (size_t)size, .count = 1};
    objects = object;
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
    return object;
}

void *vaca_gc_alloc(uint64_t size, Scanner scan) {
    return allocate(size, scan, NULL)->data;
}

/* Grow a byte buffer. `previous` is the managed allocation being replaced; the
 * allocator marks it for the duration of the collection because generated
 * standard-library helpers keep it only in native stack slots, then copies its
 * bytes into the replacement. */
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
            gc_fatal("vec_push", "vector capacity overflow");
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
        gc_fatal("vec_truncate", "vector truncation length is invalid");
    }
    vector->length = length;
    if (vector->data) {
        header(vector->data)->count = (size_t)length;
    }
}
