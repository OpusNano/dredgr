/* Where a dredgr process allocates, call by call (MB-2f2b). A preload (glibc builds only)
 * logging every ALLOCSITES_EVERY-th allocation call of each thread (malloc, calloc, realloc,
 * memalign; default every one) with its time, size and return addresses to
 * <ALLOCSITES_OUT>.<pid>; the binary's mappings head the file. Build and wrap as
 * tools/malloccount.c says:
 *   mkdir -p .scratch/as && gcc -O1 -shared -fPIC -o .scratch/as/libas.so tools/allocsites.c -lpthread -ldl
 *   #!/bin/sh
 *   LD_PRELOAD=$PWD/.scratch/as/libas.so ALLOCSITES_OUT=$PWD/.scratch/as/out-A exec <binary> "$@"
 * then `python3 -I tools/allocsites.py <out file> <binary> <from> <to> <searches>` (unix
 * seconds; `tools/fan.py` prints its timed window as t0 and t1): calls per search by site.
 * ALLOCSITES_COPIES=<n>: also every memcpy and memmove of n bytes or more (kind 'm', the bytes
 * as the size; only calls through the PLT: copies the compiler inlined are not seen).
 * Not for timing (a backtrace per call logged). */
#define _GNU_SOURCE
#include <execinfo.h>
#include <malloc.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <fcntl.h>
#include <dlfcn.h>
extern void *__libc_malloc(size_t);
extern void __libc_free(void *);
extern void *__libc_calloc(size_t, size_t);
extern void *__libc_realloc(void *, size_t);
extern void *__libc_memalign(size_t, size_t);
static int fd = -1, every = 0;
static long copies = -1;
static __thread int busy;
static __thread unsigned long calls;
static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
static void open_out(void) {
    if (fd >= 0) return;
    const char *o = getenv("ALLOCSITES_OUT");
    if (!o) o = "allocsites";
    const char *e = getenv("ALLOCSITES_EVERY");
    every = e ? atoi(e) : 1;
    if (every < 1) every = 1;
    const char *c = getenv("ALLOCSITES_COPIES");
    copies = c ? atol(c) : 0;
    char p[512];
    snprintf(p, sizeof p, "%s.%d", o, getpid());
    fd = open(p, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    FILE *m = fopen("/proc/self/maps", "r");
    char line[600];
    while (m && fgets(line, sizeof line, m)) {
        if (strstr(line, "dredgr")) { if (write(fd, "# ", 2) < 0 || write(fd, line, strlen(line)) < 0) break; }
    }
    if (m) fclose(m);
    char h[64];
    int n = snprintf(h, sizeof h, "# every %d\n", every);
    if (write(fd, h, n) < 0) {}
}
static void logit(char kind, size_t n) {
    if (busy) return;
    busy = 1;
    if (every == 0) { pthread_mutex_lock(&mu); open_out(); pthread_mutex_unlock(&mu); }
    if (kind != 'm' && calls++ % every) { busy = 0; return; }
    void *bt[20];
    int k = backtrace(bt, 20);
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    char buf[1024];
    int len = snprintf(buf, sizeof buf, "%c %ld.%03ld %zu", kind, (long)ts.tv_sec, ts.tv_nsec / 1000000, n);
    for (int i = 2; i < k && len < (int)sizeof buf - 24; i++) len += snprintf(buf + len, sizeof buf - len, " %p", bt[i]);
    buf[len++] = '\n';
    pthread_mutex_lock(&mu);
    if (fd >= 0 && write(fd, buf, len) < 0) {}
    pthread_mutex_unlock(&mu);
    busy = 0;
}
void *malloc(size_t n) { void *p = __libc_malloc(n); logit('a', n); return p; }
void free(void *p) { __libc_free(p); }
void *calloc(size_t a, size_t b) { void *p = __libc_calloc(a, b); logit('c', a * b); return p; }
void *realloc(void *o, size_t n) { void *p = __libc_realloc(o, n); logit(o ? 'r' : 'a', n); return p; }
void *memalign(size_t a, size_t n) { void *p = __libc_memalign(a, n); logit('a', n); return p; }
void *aligned_alloc(size_t a, size_t n) { return memalign(a, n); }
int posix_memalign(void **r, size_t a, size_t n) { void *p = __libc_memalign(a, n); if (!p) return 12; logit('a', n); *r = p; return 0; }
typedef void *(*copy_fn)(void *, const void *, size_t);
static copy_fn real_memcpy, real_memmove;
static void *slow_copy(void *d, const void *s, size_t n) {
    unsigned char *a = d; const unsigned char *b = s;
    if (a < b) for (size_t i = 0; i < n; i++) a[i] = b[i]; else for (size_t i = n; i > 0; i--) a[i - 1] = b[i - 1];
    return d;
}
static void resolve(void) {
    static __thread int in;
    if (in) return;
    in = 1;
    real_memcpy = (copy_fn)dlsym(RTLD_NEXT, "memcpy");
    real_memmove = (copy_fn)dlsym(RTLD_NEXT, "memmove");
    in = 0;
}
void *memcpy(void *d, const void *s, size_t n) {
    if (!real_memcpy) resolve();
    void *r = real_memcpy ? real_memcpy(d, s, n) : slow_copy(d, s, n);
    if (copies > 0 && (long)n >= copies && !busy) logit('m', n);
    return r;
}
void *memmove(void *d, const void *s, size_t n) {
    if (!real_memmove) resolve();
    void *r = real_memmove ? real_memmove(d, s, n) : slow_copy(d, s, n);
    if (copies > 0 && (long)n >= copies && !busy) logit('m', n);
    return r;
}
