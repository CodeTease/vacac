/*
 * One-thread ucontext executor and a separate pool for blocking native jobs.
 * No Vaca code executes on a worker and no GC hook runs off the owner thread.
 */
#define _DEFAULT_SOURCE
#define _XOPEN_SOURCE 700
#define _POSIX_C_SOURCE 200809L

#include "vaca_concurrency.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <ucontext.h>
#include <unistd.h>

/* Weak hooks keep --gc=off binaries independent of the collector. A partially
 * linked hook family is rejected rather than silently losing managed roots. */
typedef struct vaca_gc_root vaca_gc_root;
typedef void (*vaca_gc_scan_fn)(const void *address);

extern void *vaca_gc_coroutine_suspend(void) __attribute__((weak));
extern void vaca_gc_coroutine_resume(void *frames) __attribute__((weak));
extern vaca_gc_root *vaca_gc_coroutine_register(void **frames_slot)
    __attribute__((weak));
extern void vaca_gc_coroutine_unregister(vaca_gc_root *root)
    __attribute__((weak));
extern vaca_gc_root *vaca_gc_root_register(const void *address,
                                           vaca_gc_scan_fn scan)
    __attribute__((weak));
extern void vaca_gc_root_unregister(vaca_gc_root *root) __attribute__((weak));
extern void vaca_gc_mark_address(const void *address) __attribute__((weak));
extern void vaca_gc_blocked_enter(void) __attribute__((weak));
extern void vaca_gc_blocked_exit(void) __attribute__((weak));

#define VACA_TASK_STACK_BYTES ((size_t)256 * 1024)
/* Vaca stack frames can exceed one page; reserve a stack-sized guard below the
 * lowest usable stack page so large-frame overflows fault instead of jumping
 * a single page into adjacent mappings. Frames larger than the usable stack
 * plus this guard still require stack probing if Vaca later permits them. */
#define VACA_TASK_GUARD_BYTES ((size_t)256 * 1024)
#define VACA_NATIVE_WORKER_LIMIT 4

typedef enum {
    TASK_RUNNABLE,
    TASK_RUNNING,
    TASK_WAITING_FUTURE,
    TASK_WAITING_NATIVE,
    TASK_SLEEPING,
    TASK_FINISHED
} TaskState;

typedef enum {
    NATIVE_QUEUED,
    NATIVE_RUNNING,
    NATIVE_FINISHED
} NativeState;

typedef struct Task Task;
typedef struct NativeJob NativeJob;
typedef struct Executor Executor;

typedef struct Timer {
    Task *task;
    uint64_t deadline;
    struct Timer *next;
} Timer;

struct Task {
    Executor *owner;
    ucontext_t context;
    void *stack_mapping;
    size_t stack_mapping_size;
    unsigned char *stack;
    size_t stack_size;
    VacaFuture *future;
    TaskState state;
    int enqueued;
    int finished;
    Task *next_ready;
    Task *next_all;
    Task *prev_all;
    Task *first_waiter;
    Task *next_waiter;
    Timer timer;
    void *frames;
    vaca_gc_root *future_root;
    vaca_gc_root *frames_root;
};

struct NativeJob {
    Executor *owner;
    NativeJob *next_all;
    NativeJob *next_queue;
    vaca_native_job_fn callback;
    void *input;
    size_t input_size;
    void *output;
    size_t output_size;
    int status;
    int released;
    NativeState state;
    Task *waiters;
};

struct Executor {
    pthread_t owner;
    int scheduler_main_active;
    int in_scheduler;
    Task *running_task;
    Task *ready_head, *ready_tail;
    Task *all_tasks;
    size_t live_tasks;
    size_t waiting_native_tasks;
    ucontext_t scheduler_context;
    Timer *timers;
    /* While block_on runs coroutines, its main-context frame chain lives in
     * this registered slot. The scheduler executes with a NULL active chain. */
    void *scheduler_frames;
    vaca_gc_root *scheduler_frames_root;
};

static _Thread_local Executor *executor;
#define scheduler_main_active (executor->scheduler_main_active)
#define in_scheduler (executor->in_scheduler)
#define running_task (executor->running_task)
#define ready_head (executor->ready_head)
#define ready_tail (executor->ready_tail)
#define all_tasks (executor->all_tasks)
#define live_tasks (executor->live_tasks)
#define waiting_native_tasks (executor->waiting_native_tasks)
#define scheduler_context (executor->scheduler_context)
#define timers (executor->timers)
#define scheduler_frames (executor->scheduler_frames)
#define scheduler_frames_root (executor->scheduler_frames_root)

static pthread_mutex_t native_init_lock = PTHREAD_MUTEX_INITIALIZER;
static int native_runtime_initialized;
static pthread_mutex_t native_lock;
static pthread_cond_t native_work_available;
static pthread_cond_t native_job_finished;
static int native_accepting;
static int native_worker_target;
static int native_workers_created;
static NativeJob *native_queue_head, *native_queue_tail;
static NativeJob *native_all_jobs;
static pthread_t native_workers[VACA_NATIVE_WORKER_LIMIT];

static void *native_worker_main(void *argument);
static NativeJob *valid_native_job(void *handle);

static int gc_coroutine_api_complete(void) {
    return vaca_gc_coroutine_suspend != NULL &&
           vaca_gc_coroutine_resume != NULL &&
           vaca_gc_coroutine_register != NULL &&
           vaca_gc_coroutine_unregister != NULL;
}

static int gc_native_api_complete(void) {
    return vaca_gc_root_register != NULL &&
           vaca_gc_root_unregister != NULL && vaca_gc_mark_address != NULL;
}

static int gc_apis_consistent(void) {
    int coroutine_any = vaca_gc_coroutine_suspend != NULL ||
                        vaca_gc_coroutine_resume != NULL ||
                        vaca_gc_coroutine_register != NULL ||
                        vaca_gc_coroutine_unregister != NULL;
    int native_any = vaca_gc_root_register != NULL ||
                     vaca_gc_root_unregister != NULL ||
                     vaca_gc_mark_address != NULL;
    return (!coroutine_any || gc_coroutine_api_complete()) &&
           (!native_any || gc_native_api_complete());
}

static void scan_task_managed_slots(const void *address) {
    const Task *task = address;
    vaca_gc_mark_address(task->future);
    if (task->future != NULL) {
        vaca_gc_mark_address(task->future->environment);
    }
}

static int owner_is_current(void) {
    return executor != NULL && pthread_equal(pthread_self(), executor->owner);
}

static void enqueue_task(Task *task) {
    if (task->enqueued || task->finished) {
        return;
    }
    task->enqueued = 1;
    task->state = TASK_RUNNABLE;
    task->next_ready = NULL;
    if (ready_tail != NULL) {
        ready_tail->next_ready = task;
    } else {
        ready_head = task;
    }
    ready_tail = task;
}

static Task *dequeue_task(void) {
    Task *task = ready_head;
    if (task == NULL) {
        return NULL;
    }
    ready_head = task->next_ready;
    if (ready_head == NULL) {
        ready_tail = NULL;
    }
    task->next_ready = NULL;
    task->enqueued = 0;
    return task;
}

static void unregister_task_roots(Task *task) {
    if (gc_coroutine_api_complete() && task->frames_root != NULL) {
        vaca_gc_coroutine_unregister(task->frames_root);
        task->frames_root = NULL;
    }
    if (gc_native_api_complete() && task->future_root != NULL) {
        vaca_gc_root_unregister(task->future_root);
        task->future_root = NULL;
    }
}

static void release_task_stack(Task *task) {
    if (task->stack_mapping != NULL) {
        (void)munmap(task->stack_mapping, task->stack_mapping_size);
        task->stack_mapping = NULL;
        task->stack_mapping_size = 0;
        task->stack = NULL;
        task->stack_size = 0;
    }
}

static void unlink_all_task(Task *task) {
    if (task->prev_all != NULL) {
        task->prev_all->next_all = task->next_all;
    } else {
        all_tasks = task->next_all;
    }
    if (task->next_all != NULL) {
        task->next_all->prev_all = task->prev_all;
    }
    task->prev_all = NULL;
    task->next_all = NULL;
}

static void reap_task(Task *task) {
    /* Called on scheduler_context, never on the stack being released. */
    unlink_all_task(task);
    unregister_task_roots(task);
    release_task_stack(task);
    if (task->future != NULL) {
        task->future->native_task = NULL;
    }
    free(task);
    --live_tasks;
}

static void add_timer(Task *task, uint64_t deadline) {
    Timer *timer = &task->timer;
    timer->task = task;
    timer->deadline = deadline;
    Timer **link = &timers;
    while (*link != NULL && (*link)->deadline <= deadline) {
        link = &(*link)->next;
    }
    timer->next = *link;
    *link = timer;
}

static void wake_expired_timers(uint64_t now) {
    while (timers != NULL && timers->deadline <= now) {
        Timer *timer = timers;
        Task *task = timer->task;
        timers = timer->next;
        timer->task = NULL;
        timer->next = NULL;
        enqueue_task(task);
    }
}

static uint64_t saturating_deadline(int64_t milliseconds) {
    uint64_t now = vaca_task_now_millis();
    uint64_t delay = (uint64_t)milliseconds;
    /* `now` is truncated to milliseconds, so add one millisecond to preserve
     * the requested minimum delay instead of expiring up to 1 ms early. */
    if (UINT64_MAX - now <= delay) {
        return UINT64_MAX;
    }
    return now + delay + 1;
}

static void switch_to_scheduler(Task *task) {
    /* The scheduler saves this task's active GC chain immediately after the
     * swap. A completed task never resumes, so its stack is reaped later. */
    swapcontext(&task->context, &scheduler_context);
}

static void scheduler_resume_task(Task *task) {
    in_scheduler = 0;
    running_task = task;
    task->state = TASK_RUNNING;
    if (gc_coroutine_api_complete()) {
        vaca_gc_coroutine_resume(task->frames);
        task->frames = NULL;
    }
    swapcontext(&scheduler_context, &task->context);
    if (gc_coroutine_api_complete()) {
        task->frames = vaca_gc_coroutine_suspend();
    }
    running_task = NULL;
    in_scheduler = 1;
}

static void task_trampoline(uintptr_t address) {
    Task *task = (Task *)address;
    VacaFuture *future = task->future;
    future->entry(future->environment, future);

    /* Generated code owns result storage; only this wrapper publishes Ready. */
    future->state = VACA_TASK_READY;
    task->finished = 1;
    task->state = TASK_FINISHED;
    Task *waiter = task->first_waiter;
    task->first_waiter = NULL;
    while (waiter != NULL) {
        Task *next = waiter->next_waiter;
        waiter->next_waiter = NULL;
        enqueue_task(waiter);
        waiter = next;
    }

    /* uc_link is NULL: never return through a context on a reclaimed stack. */
    switch_to_scheduler(task);
    abort();
}

static int initialize_native_runtime(void) {
    pthread_mutex_lock(&native_init_lock);
    if (native_runtime_initialized) {
        pthread_mutex_unlock(&native_init_lock);
        return 0;
    }
    if (pthread_mutex_init(&native_lock, NULL) != 0) {
        fputs("vaca_task_init: pthread_mutex_init failed\n", stderr);
        pthread_mutex_unlock(&native_init_lock);
        return 1;
    }
    pthread_condattr_t cond_attributes;
    if (pthread_condattr_init(&cond_attributes) != 0) {
        fputs("vaca_task_init: pthread_condattr_init failed\n", stderr);
        pthread_mutex_destroy(&native_lock);
        pthread_mutex_unlock(&native_init_lock);
        return 1;
    }
    if (pthread_condattr_setclock(&cond_attributes, CLOCK_MONOTONIC) != 0) {
        fputs("vaca_task_init: pthread_condattr_setclock failed\n", stderr);
        pthread_condattr_destroy(&cond_attributes);
        pthread_mutex_destroy(&native_lock);
        pthread_mutex_unlock(&native_init_lock);
        return 1;
    }
    if (pthread_cond_init(&native_work_available, NULL) != 0) {
        fputs("vaca_task_init: pthread_cond_init(work) failed\n", stderr);
        pthread_condattr_destroy(&cond_attributes);
        pthread_mutex_destroy(&native_lock);
        pthread_mutex_unlock(&native_init_lock);
        return 1;
    }
    if (pthread_cond_init(&native_job_finished, &cond_attributes) != 0) {
        fputs("vaca_task_init: pthread_cond_init(completion) failed\n", stderr);
        pthread_cond_destroy(&native_work_available);
        pthread_condattr_destroy(&cond_attributes);
        pthread_mutex_destroy(&native_lock);
        pthread_mutex_unlock(&native_init_lock);
        return 1;
    }
    pthread_condattr_destroy(&cond_attributes);
    long online = sysconf(_SC_NPROCESSORS_ONLN);
    native_worker_target = online > 0 && online < VACA_NATIVE_WORKER_LIMIT
        ? (int)online : VACA_NATIVE_WORKER_LIMIT;
    native_accepting = 1;
    native_runtime_initialized = 1;
    pthread_mutex_unlock(&native_init_lock);
    return 0;
}

int vaca_task_init(pthread_t owner) {
    if (executor) {
        if (!pthread_equal(owner, executor->owner) ||
            !pthread_equal(pthread_self(), owner)) {
            fputs("vaca_task_init: owner mismatch\n", stderr);
            return 1;
        }
        return 0;
    }
    if (!pthread_equal(pthread_self(), owner)) {
        fputs("vaca_task_init: owner is not the calling thread\n", stderr);
        return 1;
    }
    if (!gc_apis_consistent()) {
        fputs("vaca_task_init: incomplete optional GC coroutine API\n", stderr);
        return 1;
    }
    if (initialize_native_runtime() != 0) {
        return 1;
    }
    Executor *created = calloc(1, sizeof(*created));
    if (!created) {
        fputs("vaca_task_init: cannot allocate executor\n", stderr);
        return 1;
    }
    created->owner = owner;
    executor = created;
    return 0;
}

int vaca_task_init_current(void) {
    return vaca_task_init(pthread_self());
}

void *vaca_task_owner(void) {
    return executor;
}

static int allocate_task_stack(Task *task) {
    long page_size = sysconf(_SC_PAGESIZE);
    size_t page = page_size > 0 ? (size_t)page_size : (size_t)4096;
    size_t guard = VACA_TASK_GUARD_BYTES;
    if (guard < page) {
        guard = page;
    }
    guard = ((guard + page - 1) / page) * page;
    size_t usable = VACA_TASK_STACK_BYTES;
    usable = ((usable + page - 1) / page) * page;
    if (guard > SIZE_MAX - usable) {
        return 0;
    }
    size_t total = guard + usable;
    void *mapping = mmap(NULL, total, PROT_READ | PROT_WRITE,
                         MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (mapping == MAP_FAILED) {
        return 0;
    }
    if (mprotect(mapping, guard, PROT_NONE) != 0) {
        (void)munmap(mapping, total);
        return 0;
    }
    task->stack_mapping = mapping;
    task->stack_mapping_size = total;
    task->stack = (unsigned char *)mapping + guard;
    task->stack_size = usable;
    return 1;
}

int vaca_task_spawn(VacaFuture *future) {
    if (!owner_is_current()) {
        fputs("vaca_task_spawn: executor is not initialized on this thread\n",
              stderr);
        return 1;
    }
    if (future == NULL || future->entry == NULL ||
        future->state != VACA_TASK_COLD || future->native_task != NULL) {
        fputs("vaca_task_spawn: future is not a fresh cold task\n", stderr);
        return 1;
    }
    if (future->owner == NULL) {
        /* Preserve the native C construction ABI; generated futures always
         * receive their creator's non-NULL executor token. */
        future->owner = executor;
    } else if (future->owner != executor) {
        fputs("vaca_task_spawn: future belongs to another executor\n", stderr);
        return 1;
    }
    if (gc_coroutine_api_complete() && !gc_native_api_complete()) {
        fputs("vaca_task_spawn: native future roots are unavailable\n", stderr);
        return 1;
    }

    Task *task = calloc(1, sizeof(*task));
    if (task == NULL) {
        fputs("vaca_task_spawn: cannot allocate native task\n", stderr);
        return 1;
    }
    if (!allocate_task_stack(task)) {
        fputs("vaca_task_spawn: cannot allocate coroutine stack\n", stderr);
        free(task);
        return 1;
    }
    if (getcontext(&task->context) != 0) {
        fputs("vaca_task_spawn: getcontext failed\n", stderr);
        release_task_stack(task);
        free(task);
        return 1;
    }
    task->context.uc_stack.ss_sp = task->stack;
    task->context.uc_stack.ss_size = task->stack_size;
    task->context.uc_link = NULL;
    task->owner = executor;
    task->future = future;
    task->state = TASK_RUNNABLE;

    /* Root registration allocates only native metadata. The current Vaca frame
     * chain is still active here, so it protects caller-owned future storage. */
    if (gc_native_api_complete()) {
        task->future_root = vaca_gc_root_register(task, scan_task_managed_slots);
        if (task->future_root == NULL) {
            fputs("vaca_task_spawn: cannot register future root\n", stderr);
            release_task_stack(task);
            free(task);
            return 1;
        }
    }
    if (gc_coroutine_api_complete()) {
        task->frames_root = vaca_gc_coroutine_register(&task->frames);
        if (task->frames_root == NULL) {
            unregister_task_roots(task);
            fputs("vaca_task_spawn: cannot register coroutine root\n", stderr);
            release_task_stack(task);
            free(task);
            return 1;
        }
    }

    uintptr_t address = (uintptr_t)task;
    makecontext(&task->context, (void (*)(void))task_trampoline, 1, address);
    future->native_task = task;
    future->state = VACA_TASK_ACTIVE;
    task->prev_all = NULL;
    task->next_all = all_tasks;
    if (all_tasks != NULL) {
        all_tasks->prev_all = task;
    }
    all_tasks = task;
    ++live_tasks;
    enqueue_task(task);
    return 0;
}

int vaca_task_ready(VacaFuture *future) {
    return owner_is_current() && future != NULL && future->owner == executor &&
           future->state == VACA_TASK_READY;
}

void vaca_task_await(VacaFuture *future) {
    Task *current = running_task;
    if (!owner_is_current() || current == NULL || future == NULL ||
        future->owner != executor) {
        return;
    }
    if (future->state == VACA_TASK_READY) {
        return;
    }
    if (future->state == VACA_TASK_COLD && vaca_task_spawn(future) != 0) {
        return;
    }
    if (future->state != VACA_TASK_ACTIVE || future->native_task == current) {
        return;
    }
    Task *child = future->native_task;
    if (child == NULL || child->finished) {
        return;
    }
    /* A coroutine can await only one child at a time, so its waiter link needs
     * no allocation and completion can wake every waiter without failing. */
    current->next_waiter = child->first_waiter;
    child->first_waiter = current;
    current->state = TASK_WAITING_FUTURE;
    switch_to_scheduler(current);
}

static int scheduler_enter_main(void) {
    if (!gc_coroutine_api_complete()) {
        return 1;
    }
    /* Registration itself may allocate and collect. Keep the main chain active
     * during that operation, then move it into the stable registered slot. */
    scheduler_frames = NULL;
    scheduler_frames_root = vaca_gc_coroutine_register(&scheduler_frames);
    if (scheduler_frames_root == NULL) {
        return 0;
    }
    scheduler_frames = vaca_gc_coroutine_suspend();
    return 1;
}

static void scheduler_leave_main(void) {
    if (!gc_coroutine_api_complete()) {
        return;
    }
    /* Restore before unregistering so a collection during unregistration sees
     * the main chain directly instead of only the scheduler-side slot. */
    vaca_gc_coroutine_resume(scheduler_frames);
    scheduler_frames = NULL;
    if (scheduler_frames_root != NULL) {
        vaca_gc_coroutine_unregister(scheduler_frames_root);
        scheduler_frames_root = NULL;
    }
}

static int has_finished_native_waiter_locked(void) {
    for (NativeJob *job = native_all_jobs; job != NULL; job = job->next_all) {
        if (job->state != NATIVE_FINISHED) {
            continue;
        }
        for (Task *waiter = job->waiters; waiter; waiter = waiter->next_waiter) {
            if (waiter->owner == executor) {
                return 1;
            }
        }
    }
    return 0;
}

static int wake_finished_native_waiters(void) {
    Task *woken_head = NULL;
    Task *woken_tail = NULL;
    pthread_mutex_lock(&native_lock);
    for (NativeJob *job = native_all_jobs; job != NULL; job = job->next_all) {
        if (job->state != NATIVE_FINISHED || job->waiters == NULL) {
            continue;
        }
        Task *waiter = job->waiters;
        job->waiters = NULL;
        Task *remaining_head = NULL, *remaining_tail = NULL;
        while (waiter != NULL) {
            Task *next = waiter->next_waiter;
            waiter->next_waiter = NULL;
            if (waiter->owner == executor) {
                if (woken_tail != NULL) {
                    woken_tail->next_waiter = waiter;
                } else {
                    woken_head = waiter;
                }
                woken_tail = waiter;
                --waiting_native_tasks;
            } else {
                if (remaining_tail != NULL) {
                    remaining_tail->next_waiter = waiter;
                } else {
                    remaining_head = waiter;
                }
                remaining_tail = waiter;
            }
            waiter = next;
        }
        job->waiters = remaining_head;
    }
    pthread_mutex_unlock(&native_lock);
    int woken = 0;
    while (woken_head != NULL) {
        Task *next = woken_head->next_waiter;
        woken_head->next_waiter = NULL;
        enqueue_task(woken_head);
        woken_head = next;
        ++woken;
    }
    return woken;
}

static int run_scheduler_until(VacaFuture *target, int require_target) {
    if (!owner_is_current()) {
        return 1;
    }
    if (running_task != NULL || scheduler_main_active) {
        fputs("vaca_task_block_on: nested block_on is not allowed\n", stderr);
        return 1;
    }
    if (require_target && target == NULL) {
        return 1;
    }
    if (require_target && target->owner != NULL && target->owner != executor) {
        fputs("vaca_task_block_on: future belongs to another executor\n", stderr);
        return 1;
    }
    if (require_target && target->state == VACA_TASK_COLD &&
        vaca_task_spawn(target) != 0) {
        return 1;
    }
    if (require_target && target->state != VACA_TASK_COLD &&
        target->state != VACA_TASK_ACTIVE && target->state != VACA_TASK_READY) {
        return 1;
    }
    if (live_tasks == 0) {
        return require_target && target->state != VACA_TASK_READY;
    }

    scheduler_main_active = 1;
    in_scheduler = 1;
    if (!scheduler_enter_main()) {
        in_scheduler = 0;
        scheduler_main_active = 0;
        fputs("vaca_task_block_on: cannot register executor roots\n", stderr);
        return 1;
    }

    int failed = 0;
    for (;;) {
        if (waiting_native_tasks != 0) {
            (void)wake_finished_native_waiters();
        }
        wake_expired_timers(vaca_task_now_millis());
        Task *task = dequeue_task();
        if (task != NULL) {
            scheduler_resume_task(task);
            if (task->finished) {
                reap_task(task);
            }
            if (live_tasks == 0) {
                break;
            }
            continue;
        }
        if (live_tasks == 0) {
            break;
        }
        wake_expired_timers(vaca_task_now_millis());
        if (ready_head != NULL) {
            continue;
        }
        if (waiting_native_tasks == 0 && timers == NULL) {
            failed = 1;
            fputs("vaca_task_block_on: coroutine dependency cycle cannot make progress\n",
                  stderr);
            break;
        }

        pthread_mutex_lock(&native_lock);
        if (has_finished_native_waiter_locked()) {
            pthread_mutex_unlock(&native_lock);
            continue;
        }
        if (timers != NULL) {
            uint64_t now = vaca_task_now_millis();
            uint64_t deadline = timers->deadline;
            if (deadline > now) {
                struct timespec until;
                until.tv_sec = (time_t)(deadline / 1000);
                until.tv_nsec = (long)(deadline % 1000) * 1000000L;
                if (vaca_gc_blocked_enter) {
                    vaca_gc_blocked_enter();
                }
                (void)pthread_cond_timedwait(&native_job_finished,
                                             &native_lock, &until);
                if (vaca_gc_blocked_exit) {
                    vaca_gc_blocked_exit();
                }
            }
        } else {
            if (vaca_gc_blocked_enter) {
                vaca_gc_blocked_enter();
            }
            (void)pthread_cond_wait(&native_job_finished, &native_lock);
            if (vaca_gc_blocked_exit) {
                vaca_gc_blocked_exit();
            }
        }
        pthread_mutex_unlock(&native_lock);
    }
    scheduler_leave_main();
    in_scheduler = 0;
    scheduler_main_active = 0;
    return failed || (require_target && target->state != VACA_TASK_READY) ||
                   live_tasks != 0;
}

int vaca_task_block_on(VacaFuture *future) {
    return run_scheduler_until(future, 1);
}

void vaca_task_yield_now(void) {
    Task *current = running_task;
    if (!owner_is_current() || current == NULL) {
        return;
    }
    enqueue_task(current);
    switch_to_scheduler(current);
}

void vaca_task_await_native(void *handle) {
    Task *current = running_task;
    if (!owner_is_current() || current == NULL || handle == NULL) {
        return;
    }
    NativeJob *job = valid_native_job(handle);
    if (job == NULL) {
        return;
    }
    pthread_mutex_lock(&native_lock);
    if (job->state == NATIVE_FINISHED) {
        pthread_mutex_unlock(&native_lock);
        return;
    }
    current->next_waiter = job->waiters;
    job->waiters = current;
    pthread_mutex_unlock(&native_lock);
    current->state = TASK_WAITING_NATIVE;
    ++waiting_native_tasks;
    switch_to_scheduler(current);
}

void vaca_task_sleep_millis(int64_t milliseconds) {
    Task *current = running_task;
    if (!owner_is_current() || current == NULL) {
        return;
    }
    if (milliseconds <= 0) {
        vaca_task_yield_now();
        return;
    }
    add_timer(current, saturating_deadline(milliseconds));
    current->state = TASK_SLEEPING;
    switch_to_scheduler(current);
}

int vaca_task_shutdown(void) {
    if (!owner_is_current() || running_task != NULL || in_scheduler) {
        return 0;
    }
    if (live_tasks != 0 && run_scheduler_until(NULL, 0) != 0) {
        fputs("vaca_task_shutdown: coroutines cannot be drained\n", stderr);
        return 1;
    }
    Executor *finished = executor;
    executor = NULL;
    free(finished);
    return 0;
}

int vaca_task_process_shutdown(void) {
    pthread_mutex_lock(&native_lock);
    native_accepting = 0;
    pthread_cond_broadcast(&native_work_available);
    pthread_mutex_unlock(&native_lock);
    for (int index = 0; index < native_workers_created; ++index) {
        if (vaca_gc_blocked_enter) {
            vaca_gc_blocked_enter();
        }
        (void)pthread_join(native_workers[index], NULL);
        if (vaca_gc_blocked_exit) {
            vaca_gc_blocked_exit();
        }
    }

    /* Workers drained every queue entry. Released-running jobs removed
     * themselves; all remaining handles and native buffers are reclaimed. */
    NativeJob *job = native_all_jobs;
    while (job != NULL) {
        NativeJob *next = job->next_all;
        free(job->input);
        free(job->output);
        free(job);
        job = next;
    }
    native_all_jobs = NULL;
    native_queue_head = NULL;
    native_queue_tail = NULL;
    native_workers_created = 0;

    pthread_cond_destroy(&native_job_finished);
    pthread_cond_destroy(&native_work_available);
    pthread_mutex_destroy(&native_lock);
    native_runtime_initialized = 0;
    return 0;
}

/* Native jobs have an independent all/list queue and one mutex/cond domain. */
static void unlink_native_job(NativeJob *job) {
    NativeJob **link = &native_all_jobs;
    while (*link != NULL && *link != job) {
        link = &(*link)->next_all;
    }
    if (*link == job) {
        *link = job->next_all;
    }
}

static void free_native_job(NativeJob *job) {
    unlink_native_job(job);
    free(job->input);
    free(job->output);
    free(job);
}

static void *native_worker_main(void *argument) {
    (void)argument;
    pthread_mutex_lock(&native_lock);
    for (;;) {
        while (native_queue_head == NULL && native_accepting) {
            pthread_cond_wait(&native_work_available, &native_lock);
        }
        if (native_queue_head == NULL) {
            break;
        }
        NativeJob *job = native_queue_head;
        native_queue_head = job->next_queue;
        if (native_queue_head == NULL) {
            native_queue_tail = NULL;
        }
        job->next_queue = NULL;
        job->state = NATIVE_RUNNING;
        vaca_native_job_fn callback = job->callback;
        const void *input = job->input;
        size_t input_size = job->input_size;
        pthread_mutex_unlock(&native_lock);

        size_t output_size = 0;
        int status = 0;
        void *output = callback(input, input_size, &output_size, &status);
        if (output == NULL && output_size != 0) {
            if (status == 0) {
                status = VACA_NATIVE_JOB_INVALID_RESULT;
            }
            output_size = 0;
        }

        pthread_mutex_lock(&native_lock);
        job->output = output;
        job->output_size = output_size;
        job->status = status;
        job->state = NATIVE_FINISHED;
        pthread_cond_broadcast(&native_job_finished);
        if (job->released) {
            free_native_job(job);
        }
    }
    pthread_mutex_unlock(&native_lock);
    return NULL;
}

void *vaca_native_job_submit(vaca_native_job_fn fn, const void *input,
                             size_t size) {
    if (!owner_is_current() || fn == NULL || (size != 0 && input == NULL)) {
        return NULL;
    }
    void *input_copy = NULL;
    if (size != 0) {
        input_copy = malloc(size);
        if (input_copy == NULL) {
            return NULL;
        }
        memcpy(input_copy, input, size);
    }
    NativeJob *job = calloc(1, sizeof(*job));
    if (job == NULL) {
        free(input_copy);
        return NULL;
    }
    job->owner = executor;
    job->callback = fn;
    job->input = input_copy;
    job->input_size = size;
    job->status = VACA_NATIVE_JOB_PENDING;
    job->state = NATIVE_QUEUED;

    pthread_mutex_lock(&native_lock);
    if (!native_accepting) {
        pthread_mutex_unlock(&native_lock);
        free(input_copy);
        free(job);
        return NULL;
    }
    if (native_workers_created == 0) {
        for (int attempt = 0; attempt < native_worker_target; ++attempt) {
            int status = pthread_create(&native_workers[native_workers_created],
                                        NULL, native_worker_main, NULL);
            if (status != 0) {
                break;
            }
            ++native_workers_created;
        }
        if (native_workers_created == 0) {
            pthread_mutex_unlock(&native_lock);
            free(input_copy);
            free(job);
            return NULL;
        }
    }
    job->next_all = native_all_jobs;
    native_all_jobs = job;
    if (native_queue_tail != NULL) {
        native_queue_tail->next_queue = job;
    } else {
        native_queue_head = job;
    }
    native_queue_tail = job;
    pthread_cond_signal(&native_work_available);
    pthread_mutex_unlock(&native_lock);
    return job;
}

static NativeJob *valid_native_job(void *handle) {
    if (!owner_is_current() || handle == NULL) {
        return NULL;
    }
    NativeJob *job = handle;
    /* Stable native allocation; use after release is excluded by the ABI. */
    return job->owner == executor ? job : NULL;
}

int vaca_native_job_ready(void *handle) {
    NativeJob *job = valid_native_job(handle);
    if (job == NULL) {
        return 0;
    }
    pthread_mutex_lock(&native_lock);
    int ready = job->state == NATIVE_FINISHED;
    pthread_mutex_unlock(&native_lock);
    return ready;
}

int vaca_native_job_status(void *handle) {
    NativeJob *job = valid_native_job(handle);
    if (job == NULL) {
        return VACA_NATIVE_JOB_INVALID;
    }
    pthread_mutex_lock(&native_lock);
    int status = job->state == NATIVE_FINISHED ? job->status
                                               : VACA_NATIVE_JOB_PENDING;
    pthread_mutex_unlock(&native_lock);
    return status;
}

const void *vaca_native_job_result(void *handle, size_t *output_size) {
    if (output_size != NULL) {
        *output_size = 0;
    }
    NativeJob *job = valid_native_job(handle);
    if (job == NULL) {
        return NULL;
    }
    pthread_mutex_lock(&native_lock);
    const void *result = NULL;
    if (job->state == NATIVE_FINISHED) {
        result = job->output;
        if (output_size != NULL) {
            *output_size = job->output_size;
        }
    }
    pthread_mutex_unlock(&native_lock);
    return result;
}

void *vaca_native_job_take_result(void *handle, size_t *output_size) {
    if (output_size != NULL) {
        *output_size = 0;
    }
    NativeJob *job = valid_native_job(handle);
    if (job == NULL) {
        return NULL;
    }
    pthread_mutex_lock(&native_lock);
    void *result = NULL;
    if (job->state == NATIVE_FINISHED) {
        result = job->output;
        job->output = NULL;
        if (output_size != NULL) {
            *output_size = job->output_size;
        }
        job->output_size = 0;
    }
    pthread_mutex_unlock(&native_lock);
    return result;
}

void vaca_native_job_release(void *handle) {
    NativeJob *job = valid_native_job(handle);
    if (job == NULL) {
        return;
    }
    Task *woken_head = NULL;
    Task *woken_tail = NULL;
    pthread_mutex_lock(&native_lock);
    job->released = 1;
    if (job->state == NATIVE_FINISHED) {
        Task *waiter = job->waiters;
        job->waiters = NULL;
        while (waiter != NULL) {
            Task *next = waiter->next_waiter;
            waiter->next_waiter = NULL;
            if (woken_tail != NULL) {
                woken_tail->next_waiter = waiter;
            } else {
                woken_head = waiter;
            }
            woken_tail = waiter;
            --waiting_native_tasks;
            waiter = next;
        }
        free_native_job(job);
    }
    pthread_mutex_unlock(&native_lock);
    while (woken_head != NULL) {
        Task *next = woken_head->next_waiter;
        woken_head->next_waiter = NULL;
        enqueue_task(woken_head);
        woken_head = next;
    }
}

void vaca_native_job_wait(void *handle) {
    NativeJob *job = valid_native_job(handle);
    if (job == NULL) {
        return;
    }
    pthread_mutex_lock(&native_lock);
    while (job->state != NATIVE_FINISHED) {
        if (vaca_gc_blocked_enter) {
            vaca_gc_blocked_enter();
        }
        pthread_cond_wait(&native_job_finished, &native_lock);
        if (vaca_gc_blocked_exit) {
            vaca_gc_blocked_exit();
        }
    }
    pthread_mutex_unlock(&native_lock);
}

uint64_t vaca_task_now_millis(void) {
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) {
        return 0;
    }
    return (uint64_t)now.tv_sec * UINT64_C(1000) +
           (uint64_t)now.tv_nsec / UINT64_C(1000000);
}
