/* POSIX Vaca threads with managed result retention and orderly process drain.
 * Native async workers remain a separate, non-Vaca facility. */
#define _POSIX_C_SOURCE 200809L
#include "vaca_threads.h"

#include <pthread.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>

/* Weak GC hooks keep --gc=off binaries independent of gc.o. */
typedef struct vaca_gc_root vaca_gc_root;
extern void vaca_gc_mutator_attach(void) __attribute__((weak));
extern void vaca_gc_mutator_detach(void) __attribute__((weak));
extern void vaca_gc_push_root(const void **slot) __attribute__((weak));
extern void vaca_gc_pop_root(void) __attribute__((weak));
extern void vaca_gc_blocked_enter(void) __attribute__((weak));
extern void vaca_gc_blocked_exit(void) __attribute__((weak));
extern vaca_gc_root *vaca_gc_root_register(const void *address,
                                           void (*scan)(const void *))
    __attribute__((weak));
extern void vaca_gc_root_unregister(vaca_gc_root *root) __attribute__((weak));
extern void vaca_gc_mark_address(const void *address) __attribute__((weak));
extern void vaca_gc_set_finalizer(void *data, void (*finalize)(void *))
    __attribute__((weak));

typedef struct ThreadState {
    pthread_mutex_t mutex;
    pthread_cond_t finished;
    VacaThread *control;
    vaca_gc_root *gc_root;
    struct ThreadState *next;
    int ready;
} ThreadState;

static pthread_mutex_t registry_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t registry_empty = PTHREAD_COND_INITIALIZER;
static ThreadState *running_threads;
static _Thread_local VacaThread *current_thread;
static size_t running_count;
static int accepting_threads = 1;

static int gc_api_complete(void) {
    return vaca_gc_mutator_attach && vaca_gc_mutator_detach &&
           vaca_gc_push_root && vaca_gc_pop_root && vaca_gc_blocked_enter &&
           vaca_gc_blocked_exit && vaca_gc_root_register &&
           vaca_gc_root_unregister && vaca_gc_mark_address &&
           vaca_gc_set_finalizer;
}

static void scan_running_thread(const void *address) {
    const ThreadState *state = address;
    VacaThread *control = state->control;
    vaca_gc_mark_address(control);
    if (control) {
        vaca_gc_mark_address(control->environment);
        vaca_gc_mark_address(control->result);
    }
}

static void finalize_thread(void *address) {
    VacaThread *control = address;
    ThreadState *state = control->native_state;
    if (!state) {
        return;
    }
    /* A running control is retained by the registry root, so finalization can
     * only happen after completion and root unregistration. */
    if (!state->ready) {
        return;
    }
    pthread_mutex_destroy(&state->mutex);
    pthread_cond_destroy(&state->finished);
    free(state);
    control->native_state = NULL;
}

static void state_lock(ThreadState *state) {
    if (vaca_gc_blocked_enter) {
        vaca_gc_blocked_enter();
    }
    pthread_mutex_lock(&state->mutex);
    if (vaca_gc_blocked_exit) {
        vaca_gc_blocked_exit();
    }
}

static void state_wait(ThreadState *state) {
    if (vaca_gc_blocked_enter) {
        vaca_gc_blocked_enter();
    }
    pthread_cond_wait(&state->finished, &state->mutex);
    if (vaca_gc_blocked_exit) {
        vaca_gc_blocked_exit();
    }
}

static void unregister_running(ThreadState *state) {
    pthread_mutex_lock(&registry_lock);
    ThreadState **link = &running_threads;
    while (*link && *link != state) {
        link = &(*link)->next;
    }
    if (*link == state) {
        *link = state->next;
        state->next = NULL;
        --running_count;
    }
    if (!running_count) {
        pthread_cond_broadcast(&registry_empty);
    }
    pthread_mutex_unlock(&registry_lock);
}

static void *thread_trampoline(void *argument) {
    ThreadState *state = argument;
    VacaThread *control = state->control;
    current_thread = control;
    if (gc_api_complete()) {
        vaca_gc_mutator_attach();
    }
    control->entry(control->environment, control, control->result);

    state_lock(state);
    state->ready = 1;
    pthread_cond_broadcast(&state->finished);
    pthread_mutex_unlock(&state->mutex);
    unregister_running(state);

    if (gc_api_complete()) {
        /* Once the registry root is removed, source handles are the only
         * long-lived owners. Keep local roots through the final unregister. */
        const void *control_root = control;
        const void *result_root = control->result;
        vaca_gc_push_root(&control_root);
        vaca_gc_push_root(&result_root);
        vaca_gc_root_unregister(state->gc_root);
        state->gc_root = NULL;
        vaca_gc_pop_root();
        vaca_gc_pop_root();
        vaca_gc_mutator_detach();
    }
    return NULL;
}

void vaca_thread_init(void) {
    pthread_mutex_lock(&registry_lock);
    accepting_threads = 1;
    pthread_mutex_unlock(&registry_lock);
}

int vaca_thread_start(VacaThread *control) {
    if (!control || !control->entry || !control->result) {
        return 1;
    }
    if (vaca_gc_root_register && !gc_api_complete()) {
        fputs("vaca_thread_start: incomplete precise GC thread API\n", stderr);
        return 1;
    }
    ThreadState *state = calloc(1, sizeof(*state));
    if (!state) {
        return 1;
    }
    state->control = control;
    if (pthread_mutex_init(&state->mutex, NULL) != 0) {
        free(state);
        return 1;
    }
    if (pthread_cond_init(&state->finished, NULL) != 0) {
        pthread_mutex_destroy(&state->mutex);
        free(state);
        return 1;
    }

    pthread_mutex_lock(&registry_lock);
    if (!accepting_threads) {
        pthread_mutex_unlock(&registry_lock);
        pthread_cond_destroy(&state->finished);
        pthread_mutex_destroy(&state->mutex);
        free(state);
        return 1;
    }
    state->next = running_threads;
    running_threads = state;
    ++running_count;
    pthread_mutex_unlock(&registry_lock);

    control->native_state = state;
    if (gc_api_complete()) {
        state->gc_root = vaca_gc_root_register(state, scan_running_thread);
        vaca_gc_set_finalizer(control, finalize_thread);
    }
    pthread_t thread;
    int status = pthread_create(&thread, NULL, thread_trampoline, state);
    if (status == 0) {
        (void)pthread_detach(thread);
        return 0;
    }

    unregister_running(state);
    if (state->gc_root) {
        vaca_gc_root_unregister(state->gc_root);
        state->gc_root = NULL;
    }
    control->native_state = NULL;
    pthread_cond_destroy(&state->finished);
    pthread_mutex_destroy(&state->mutex);
    free(state);
    return 1;
}

void *vaca_thread_join(VacaThread *control) {
    if (!control || !control->native_state) {
        return NULL;
    }
    ThreadState *state = control->native_state;
    if (current_thread == control) {
        fputs("vaca_thread_join: a thread cannot join itself\n", stderr);
        return NULL;
    }
    state_lock(state);
    while (!state->ready) {
        state_wait(state);
    }
    void *result = control->result;
    pthread_mutex_unlock(&state->mutex);
    return result;
}

void vaca_thread_yield(void) {
    (void)sched_yield();
}

void vaca_thread_shutdown(void) {
    if (vaca_gc_blocked_enter) {
        vaca_gc_blocked_enter();
    }
    pthread_mutex_lock(&registry_lock);
    if (vaca_gc_blocked_exit) {
        vaca_gc_blocked_exit();
    }
    accepting_threads = 0;
    while (running_count) {
        if (vaca_gc_blocked_enter) {
            vaca_gc_blocked_enter();
        }
        pthread_cond_wait(&registry_empty, &registry_lock);
        if (vaca_gc_blocked_exit) {
            vaca_gc_blocked_exit();
        }
    }
    pthread_mutex_unlock(&registry_lock);
}
