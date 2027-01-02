#define _POSIX_C_SOURCE 200809L
#include <pthread.h>

static pthread_barrier_t vca_thread_barrier;
static pthread_once_t once = PTHREAD_ONCE_INIT;

static void initialize_barrier(void) {
    (void)pthread_barrier_init(&vca_thread_barrier, NULL, 2);
}

void thread_test_barrier(void) {
    (void)pthread_once(&once, initialize_barrier);
    (void)pthread_barrier_wait(&vca_thread_barrier);
}
