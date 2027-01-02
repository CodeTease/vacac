#define _POSIX_C_SOURCE 200809L
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <time.h>

typedef struct { int64_t value; } I64Payload;
typedef struct __attribute__((packed)) { int64_t left; double right; _Bool flag; } MixedPayload;
static pthread_barrier_t barrier;
static pthread_once_t once = PTHREAD_ONCE_INIT;
static void initialize_barrier(void) { pthread_barrier_init(&barrier, NULL, 2); }

void *parallel_double(const void *input, size_t input_size,
                      size_t *output_size, int *status) {
    if (input_size != sizeof(I64Payload)) { *status = 2; return NULL; }
    pthread_once(&once, initialize_barrier);
    int64_t value = ((const I64Payload *)input)->value;
    pthread_barrier_wait(&barrier);
    I64Payload *output = malloc(sizeof(*output));
    if (output == NULL) { *status = 3; return NULL; }
    output->value = value * 2;
    *output_size = sizeof(*output);
    *status = 0;
    return output;
}

void *mixed_result(const void *input, size_t input_size,
                   size_t *output_size, int *status) {
    if (input_size != sizeof(MixedPayload)) { *status = 2; return NULL; }
    const MixedPayload *arguments = input;
    double *output = malloc(sizeof(*output));
    if (output == NULL) { *status = 3; return NULL; }
    *output = (double)arguments->left + arguments->right
              + (arguments->flag ? 0.5 : 0.0);
    *output_size = sizeof(*output);
    *status = 0;
    return output;
}

void *fail_job(const void *input, size_t input_size,
               size_t *output_size, int *status) {
    (void)input;
    (void)input_size;
    (void)output_size;
    *status = 9;
    return NULL;
}

static pthread_mutex_t gated_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t gated_cond = PTHREAD_COND_INITIALIZER;
static int gated_open;
static int gated_done;

void *gated_double(const void *input, size_t input_size,
                   size_t *output_size, int *status) {
    if (input_size != sizeof(I64Payload)) {
        *status = 2;
        return NULL;
    }
    int64_t value = ((const I64Payload *)input)->value;
    pthread_mutex_lock(&gated_lock);
    while (!gated_open) {
        pthread_cond_wait(&gated_cond, &gated_lock);
    }
    pthread_mutex_unlock(&gated_lock);
    I64Payload *output = malloc(sizeof(*output));
    if (output == NULL) {
        *status = 3;
        return NULL;
    }
    output->value = value * 2;
    *output_size = sizeof(*output);
    *status = 0;
    pthread_mutex_lock(&gated_lock);
    gated_done = 1;
    pthread_cond_broadcast(&gated_cond);
    pthread_mutex_unlock(&gated_lock);
    return output;
}

void release_gated_job(void) {
    pthread_mutex_lock(&gated_lock);
    gated_open = 1;
    pthread_cond_broadcast(&gated_cond);
    while (!gated_done) {
        pthread_cond_wait(&gated_cond, &gated_lock);
    }
    pthread_mutex_unlock(&gated_lock);
    /* Let the worker publish NATIVE_FINISHED after the callback returns. */
    struct timespec delay = {0, 50 * 1000 * 1000};
    nanosleep(&delay, NULL);
}
