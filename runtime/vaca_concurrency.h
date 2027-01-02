/*
 * Cooperative Vaca tasks and blocking native jobs.
 *
 * This Linux/POSIX runtime has two distinct facilities:
 *
 *   - vaca_task_* implements stackful coroutines with ucontext. Every Vaca
 *     thread owns an independent executor and its coroutines never migrate. A
 *     private 256 KiB native stack with a PROT_NONE guard region preserves
 *     generated Vaca frames at yields. Single stack frames larger than the
 *     guard region can still jump over it and are a known stack-size limit.
 *   - vaca_native_job_* runs blocking C callbacks on a bounded pthread pool
 *     whose workers are created lazily by the first submission.
 *     Workers transport only copied native bytes and malloc-owned results.
 *
 * Task and native-job handle operations are executor-local, including
 * submission, polling, result access, release, and per-executor shutdown.
 * Workers must not call back into Vaca or use any managed pointer, GC API, task
 * API, or native job API. vaca_task_now_millis() is the sole any-thread public
 * function. vaca_task_process_shutdown releases the shared native pool after
 * all Vaca executors have stopped.
 * The executor is cooperative: generated native awaits park until a job
 * completes; vaca_native_job_wait() is only a blocking fallback for native
 * owner code.
 *
 * The header is C11/C++ compatible and exposes no ucontext or GC layout. The
 * implementation uses weak GC hooks, so it links both with and without gc.o.
 */
#ifndef VACA_CONCURRENCY_H
#define VACA_CONCURRENCY_H

#include <pthread.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * Compiler-generated future prefix. A typed result may immediately follow
 * these fields; this runtime never reads, writes, allocates, or frees it.
 * Future storage and environment ownership remain with generated Vaca code.
 */
typedef struct VacaFuture {
    void (*entry)(void *environment, void *future);
    void *environment;
    void *native_task;
    void *owner;
    int64_t state;
} VacaFuture;

/* Public future states. State 1 covers queued, running, and waiting native
 * coroutine states; their detailed state lives in the private native task.
 * Generated code and native callers must not modify native_task, owner, or
 * state. */
enum {
    VACA_TASK_COLD = 0,
    VACA_TASK_ACTIVE = 1,
    VACA_TASK_READY = 2
};

/*
 * Initialize the executor state for the current Vaca thread. owner must be
 * pthread_self(), as tested by pthread_equal(), not another thread's identity.
 * Returns zero on success and nonzero on failure. Setup failures emit a
 * deterministic single-line diagnostic on stderr and never exit the process. A
 * same-owner repeated call is a successful no-op; after shutdown, initialization
 * may be performed again on any Vaca thread.
 *
 * The process-wide native pool has one to four workers, bounded by the online
 * CPU count, and creates them lazily on the first vaca_native_job_submit().
 * Coroutine stacks are allocated lazily by vaca_task_spawn(). Initialize each
 * Vaca thread before generated code, drain each executor before detaching it,
 * and call vaca_task_process_shutdown before collector finalization.
 */
int vaca_task_init(pthread_t owner);

/* Initialize the executor for the calling thread without exposing pthread_t to
 * generated code. Equivalent to vaca_task_init(pthread_self()). */
int vaca_task_init_current(void);

/* Opaque identity of the calling executor, used to reject cross-thread Future
 * scheduling and result access. NULL outside an initialized Vaca thread. */
void *vaca_task_owner(void);

/*
 * Allocate a 256 KiB stack with an mmap guard region and ucontext for a Cold
 * future, register its GC roots, and enqueue it. future and future->entry must
 * be non-NULL, state must be VACA_TASK_COLD, and native_task must be NULL. May
 * be called by the main executor or a running coroutine. Returns zero on success
 * and nonzero for invalid state, wrong-thread/uninitialized calls, or allocation
 * or context-setup failure. Failure invokes no user code, emits a deterministic
 * diagnostic, and leaves the future Cold with a NULL native_task. Setup is the
 * only task operation that reports its own failure; normal yields/polls do not
 * allocate or print. This keeps failures explicit without process termination.
 *
 * The future and its entry/environment must stay valid until completion. With
 * precise GC the runtime's weak native roots retain future and environment
 * while scheduled; with GC off, their lifetime follows native/generated rules.
 */
int vaca_task_spawn(VacaFuture *future);

/* Return one exactly when future is non-NULL and VACA_TASK_READY, otherwise
 * zero. This is an owner-thread query and never runs the scheduler. */
int vaca_task_ready(VacaFuture *future);

/*
 * Cooperatively await another future from inside a running coroutine. A Cold
 * child is spawned automatically. If it is not Ready, the current coroutine is
 * added to the child's waiter list and swaps to the scheduler; completion of
 * the child requeues every waiter. If already Ready, return immediately.
 *
 * This must not be called from the main executor context or a worker. Invalid
 * calls, self-await, malformed future states, and failure to auto-spawn return
 * without waiting; setup failures are reported by vaca_task_spawn(). Callers
 * can inspect state/readiness and must not assume that a failed await waited.
 */
void vaca_task_await(VacaFuture *future);

/*
 * Run the scheduler on the main owner context until future is Ready. A Cold
 * future is spawned automatically. The scheduler runs ready coroutines, wakes
 * expired monotonic timers, and parks waiting native-job awaits. It waits on a
 * condition variable only when no coroutine is ready and an existing timer or
 * pending native job must make progress.
 *
 * Scheduling is structured: before returning, block_on also drains all other
 * spawned descendants and reaps their stacks. Nested block_on, calls from a
 * coroutine/worker, wrong-thread calls, invalid futures, spawn failure, and a
 * wait cycle with neither runnable work, timers, nor pending native jobs return
 * nonzero rather than deadlocking. A normal fully drained return is zero. A
 * Ready future with no other outstanding tasks completes immediately.
 */
int vaca_task_block_on(VacaFuture *future);

/* Requeue the running coroutine and swap to the scheduler. No-op outside a
 * running coroutine. Generated code uses this for cooperative yielding; it
 * does not block the owner pthread. */
void vaca_task_yield_now(void);

/*
 * Cooperatively park the running coroutine on a pending native-job handle until
 * its callback completes. The scheduler waits on a condition variable when no
 * coroutine is runnable, so workers do not spin the executor. NULL, invalid,
 * already-completed, or non-coroutine calls return immediately. The handle must
 * remain valid until this call returns.
 */
void vaca_task_await_native(void *handle);

/* Suspend the running coroutine until a CLOCK_MONOTONIC deadline without
 * blocking other Vaca tasks. Nonpositive delays are equivalent to yield_now.
 * No-op outside a running coroutine. The delay is a minimum, not a real-time
 * guarantee. */
void vaca_task_sleep_millis(int64_t milliseconds);

/*
 * Drain and reap the current executor's coroutines and release its executor
 * record. Outstanding native-job handles and all coroutine handles owned by
 * this executor must be considered invalid; completed VacaFuture storage itself
 * is not freed. Native jobs remain valid for their other executors until the
 * final vaca_task_process_shutdown, which drains callbacks, joins workers, and
 * frees remaining native buffers.
 *
 * Executor-main-context-only and a no-op for an uninitialized/already shut down
 * executor. Returns nonzero if draining coroutines failed and leaves the
 * executor initialized for diagnosis/retry. A native callback that never
 * returns prevents process shutdown. If a coroutine wait cycle cannot be
 * drained, shutdown reports a diagnostic rather than freeing live stacks.
 */
int vaca_task_shutdown(void);

/* Shut down the process-wide native worker pool after every Vaca executor has
 * been drained. Called by the generated entry wrapper before GC finalization. */
int vaca_task_process_shutdown(void);

/* Native callback failure/sentinel values. A callback may itself return any
 * nonzero status, including these values; native_job_ready distinguishes a
 * completed failure from pending work. */
enum {
    VACA_NATIVE_JOB_PENDING = -1,
    VACA_NATIVE_JOB_INVALID = -2,
    VACA_NATIVE_JOB_INVALID_RESULT = -3
};

/*
 * Blocking native worker callback.
 *
 * input is an immutable native-memory copy valid only for this call, or NULL
 * when input_size is zero. Do not retain it. The callback runs on a worker and
 * must not access managed Vaca pointers/globals, call Vaca/GC/task/native-job
 * functions, or invoke foreign code that can re-enter Vaca. Synchronize any
 * additional native shared state in the callback itself.
 *
 * Before returning, store zero in *status for success or nonzero for failure.
 * The runtime initializes *status and *output_size to zero. Return a native
 * malloc-allocated result and store its byte length, or NULL for an empty
 * result. The runtime assumes ownership of non-NULL output on both success and
 * failure and eventually frees it unless take_result transfers ownership. Do
 * not free or reuse output after returning it. NULL output with nonzero size
 * is repaired to empty; reported success becomes INVALID_RESULT.
 *
 * Callbacks must eventually return: shutdown drains rather than cancels them.
 */
typedef void *(*vaca_native_job_fn)(const void *input, size_t input_size,
                                    size_t *output_size, int *status);

/*
 * Copy input and enqueue a native callback, returning a stable heap handle.
 * fn must be non-NULL; input must be readable for size bytes, or may be NULL
 * when size is zero. The caller can immediately reuse its original input.
 * Worker threads are created lazily on the first submission; partial creation
 * still runs with the workers that started, and submission fails only when no
 * worker could start. Returns NULL for invalid arguments, wrong thread,
 * uninitialized/shutting down runtime, no available worker, or allocation
 * failure. Submission failure never invokes fn, prints, or exits. Releasing a
 * handle does not cancel its job.
 */
void *vaca_native_job_submit(vaca_native_job_fn fn, const void *input,
                             size_t size);

/* Return zero while pending and one after success or failure. NULL and
 * wrong-thread/uninitialized calls return zero. A handle invalidated by
 * release or shutdown must not be passed to this or any other job function. */
int vaca_native_job_ready(void *handle);

/* Return the stored callback status after completion. Pending returns
 * VACA_NATIVE_JOB_PENDING; invalid/wrong-thread calls return INVALID. Use
 * native_job_ready before interpreting a callback status. */
int vaca_native_job_status(void *handle);

/* Borrow a completed native result and optionally store its byte length.
 * Pending/invalid, empty, and already-taken results return NULL with size zero.
 * The task retains ownership; the pointer stays stable until take_result,
 * release, or shutdown. Results from failed callbacks are exposed too. */
const void *vaca_native_job_result(void *handle, size_t *output_size);

/* Transfer a completed result buffer to the owner, optionally storing its
 * length. The job forgets it; caller must free non-NULL output with free().
 * Pending/invalid/empty results return NULL without changing ownership. */
void *vaca_native_job_take_result(void *handle, size_t *output_size);

/* Drop the owner's handle reference. The native job persists until both its
 * callback finishes and this reference is dropped. Pending release is safe;
 * its worker reclaims it after completion. Completed jobs/untaken outputs are
 * reclaimed immediately. Taken output is unaffected. Do not use the handle
 * after release. NULL is ignored. */
void vaca_native_job_release(void *handle);

/* Blocking fallback for native owner main-context code only: wait for
 * completion without consuming the result/reference. Calling this inside a
 * coroutine blocks the only executor pthread and is forbidden, just as it is
 * for generated async state machines and the cooperative scheduler. */
void vaca_native_job_wait(void *handle);

/* CLOCK_MONOTONIC milliseconds for deadline arithmetic. Safe on any native
 * thread. Returns zero on clock failure; zero can also be a valid epoch-near
 * reading. */
uint64_t vaca_task_now_millis(void);

#ifdef __cplusplus
}
#endif

#endif /* VACA_CONCURRENCY_H */
