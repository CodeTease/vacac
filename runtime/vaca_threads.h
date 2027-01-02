/* General Vaca threads. The generated typed entry wrapper owns closure calling
 * and result layout; this runtime owns OS threads, completion synchronization,
 * and process shutdown. The prefix layout is shared with codegen. */
#ifndef VACA_THREADS_H
#define VACA_THREADS_H

#ifdef __cplusplus
extern "C" {
#endif

typedef struct VacaThread VacaThread;
typedef void (*VacaThreadEntry)(void *environment, VacaThread *thread,
                                void *result);

struct VacaThread {
    VacaThreadEntry entry;
    void *function;
    void *environment;
    void *native_state;
    void *result;
};

/* Initialize/shutdown the process-wide registry. Shutdown rejects new spawns,
 * waits for running threads, and returns only after their managed stacks have
 * been detached. It is called before collector finalization. */
void vaca_thread_init(int multithreaded);
void vaca_thread_shutdown(void);

/* Recursive managed-container guards emitted only in thread-using programs. */
void vaca_thread_data_lock(void);
void vaca_thread_data_unlock(void);

/* Start control->entry on a new registered Vaca mutator. Returns nonzero for
 * shutdown, allocation, root-registration, or pthread creation failure. */
int vaca_thread_start(VacaThread *control);

/* Wait for completion and return the stable typed result allocation. Repeated
 * and concurrent joins are valid. NULL reports self-join or invalid state. */
void *vaca_thread_join(VacaThread *control);
void vaca_thread_yield(void);

/* Managed opaque mutex controls. The control prefix is one native-state
 * pointer; result/value storage remains entirely in generated Vaca code. */
int vaca_mutex_init(void *control);
void vaca_mutex_lock(void *control);
void vaca_mutex_unlock(void *control);

#ifdef __cplusplus
}
#endif

#endif /* VACA_THREADS_H */
