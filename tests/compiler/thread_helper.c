#define _POSIX_C_SOURCE 200809L
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>

static pthread_barrier_t vca_thread_barrier;
static pthread_once_t once = PTHREAD_ONCE_INIT;

static void initialize_barrier(void) {
    (void)pthread_barrier_init(&vca_thread_barrier, NULL, 2);
}

void thread_test_barrier(void) {
    (void)pthread_once(&once, initialize_barrier);
    (void)pthread_barrier_wait(&vca_thread_barrier);
}

/* -1 = not started, 0 = still looping, 1 = completed and waiting for release. */
static atomic_int loop_state = -1;
static atomic_int loop_release;

void thread_test_loop_start(void) {
    atomic_store(&loop_state, 0);
}

void thread_test_loop_finish(void) {
    atomic_store(&loop_state, 1);
    while (!atomic_load(&loop_release)) {
    }
}

int64_t thread_test_loop_state(void) {
    return atomic_load(&loop_state);
}

void thread_test_loop_release(void) {
    atomic_store(&loop_release, 1);
}
