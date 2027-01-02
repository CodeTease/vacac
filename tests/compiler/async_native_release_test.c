#include "../../runtime/vaca_concurrency.h"

#include <stddef.h>
#include <stdint.h>

typedef struct { int64_t value; } I64Payload;

void *gated_double(const void *input, size_t input_size,
                   size_t *output_size, int *status);
void release_gated_job(void);

typedef struct {
    void *job;
    int waiter_started;
    int waiter_finished;
    int ready_before_release;
    int released_with_parked_waiter;
} ReleaseContext;

static void waiter_entry(void *environment, void *future) {
    (void)future;
    ReleaseContext *context = environment;
    context->waiter_started = 1;
    vaca_task_await_native(context->job);
    context->waiter_finished = 1;
}

static void release_entry(void *environment, void *future) {
    (void)future;
    ReleaseContext *context = environment;
    if (!context->waiter_started || context->waiter_finished) {
        return;
    }

    release_gated_job();
    uint64_t deadline = vaca_task_now_millis() + UINT64_C(5000);
    while (!vaca_native_job_ready(context->job)) {
        if (vaca_task_now_millis() >= deadline) {
            return;
        }
        /* Polling must not re-enter the scheduler: the waiter has to remain
         * parked until release below. */
    }

    context->ready_before_release = 1;
    context->released_with_parked_waiter = !context->waiter_finished;
    if (vaca_native_job_status(context->job) != 0) {
        return;
    }
    vaca_native_job_release(context->job);
    context->job = NULL;
}

int main(void) {
    if (vaca_task_init_current() != 0) {
        return 1;
    }
    I64Payload input = {21};
    ReleaseContext context = {0};
    context.job = vaca_native_job_submit(gated_double, &input, sizeof(input));
    if (context.job == NULL) {
        return 2;
    }

    VacaFuture waiter = {waiter_entry, &context, NULL, NULL, VACA_TASK_COLD};
    VacaFuture releaser = {release_entry, &context, NULL, NULL, VACA_TASK_COLD};
    if (vaca_task_spawn(&waiter) != 0) {
        return 3;
    }
    if (vaca_task_spawn(&releaser) != 0) {
        return 4;
    }
    if (vaca_task_block_on(&releaser) != 0) {
        return 5;
    }
    if (!context.ready_before_release || !context.released_with_parked_waiter ||
        !context.waiter_finished || context.job != NULL) {
        return 6;
    }
    if (vaca_task_shutdown() != 0) {
        return 7;
    }
    return 0;
}
