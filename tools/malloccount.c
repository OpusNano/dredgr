/* Live heap against what glibc keeps, every 0.5 s, for telling data from memory kept (D-319).
 * A preload for a dredgr binary (glibc builds only):
 *   mkdir -p .scratch/mc && gcc -O2 -shared -fPIC -o .scratch/mc/libmc.so tools/malloccount.c -lpthread
 * and a wrapper script handed to `cargo xtask ab` in place of the binary:
 *   #!/bin/sh
 *   LD_PRELOAD=$PWD/.scratch/mc/libmc.so MALLOCCOUNT_OUT=$PWD/.scratch/mc/out-A exec <binary> "$@"
 * Writes <MALLOCCOUNT_OUT>.<pid>: unix time, live (bytes handed out and not freed, by
 * malloc_usable_size), ipeak (the highest live since the last line), peak, allocations so far,
 * and mallinfo2's arena (heap obtained from the system, every arena), in use, free and mmapped.
 * Live level and arena growing: memory kept (fragmentation, another thread's arena); live
 * growing too: data. Adds a thread and an atomic add per call: not for timing. */
#define _GNU_SOURCE
#include <malloc.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdatomic.h>
#include <unistd.h>
#include <time.h>
#include <errno.h>
extern void *__libc_malloc(size_t);
extern void __libc_free(void *);
extern void *__libc_calloc(size_t, size_t);
extern void *__libc_realloc(void *, size_t);
extern void *__libc_memalign(size_t, size_t);
static _Atomic long live, peak, ipeak, nallocs;
static inline void add(void *p) {
    if (!p) return;
    long s = malloc_usable_size(p);
    long l = atomic_fetch_add(&live, s) + s;
    atomic_fetch_add(&nallocs, 1);
    long q = atomic_load(&peak);
    while (l > q && !atomic_compare_exchange_weak(&peak, &q, l)) {}
    q = atomic_load(&ipeak);
    while (l > q && !atomic_compare_exchange_weak(&ipeak, &q, l)) {}
}
static inline void sub(void *p) { if (p) atomic_fetch_sub(&live, (long)malloc_usable_size(p)); }
void *malloc(size_t n) { void *p = __libc_malloc(n); add(p); return p; }
void free(void *p) { sub(p); __libc_free(p); }
void *calloc(size_t a, size_t b) { void *p = __libc_calloc(a, b); add(p); return p; }
void *realloc(void *o, size_t n) {
    long os = o ? (long)malloc_usable_size(o) : 0;
    void *p = __libc_realloc(o, n);
    if (p || n == 0) { atomic_fetch_sub(&live, os); add(p); }
    return p;
}
void *memalign(size_t a, size_t n) { void *p = __libc_memalign(a, n); add(p); return p; }
void *aligned_alloc(size_t a, size_t n) { return memalign(a, n); }
int posix_memalign(void **r, size_t a, size_t n) { void *p = __libc_memalign(a, n); if (!p) return ENOMEM; add(p); *r = p; return 0; }
static void *report(void *arg) {
    char path[512];
    const char *dir = getenv("MALLOCCOUNT_OUT");
    snprintf(path, sizeof path, "%s.%d", dir ? dir : "malloccount", getpid());
    FILE *f = fopen(path, "w");
    if (!f) return 0;
    for (;;) {
        struct timespec ts; clock_gettime(CLOCK_REALTIME, &ts);
        struct mallinfo2 m = mallinfo2();
        long ip = atomic_exchange(&ipeak, atomic_load(&live));
        fprintf(f, "%ld.%03ld live %ld ipeak %ld peak %ld n %ld arena %zu inuse %zu free %zu mmap %zu\n", (long)ts.tv_sec, ts.tv_nsec / 1000000, atomic_load(&live), ip, atomic_load(&peak), atomic_load(&nallocs), m.arena, m.uordblks, m.fordblks, m.hblkhd);
        fflush(f);
        usleep(500000);
    }
}
__attribute__((constructor)) static void start(void) {
    pthread_t t; pthread_attr_t at; pthread_attr_init(&at); pthread_attr_setdetachstate(&at, PTHREAD_CREATE_DETACHED);
    pthread_create(&t, &at, report, 0);
}
