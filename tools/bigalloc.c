/* Which large blocks a dredgr process holds, and who allocated them (D-321). A preload (glibc
 * builds only) logging every allocation of at least 16 KiB (malloc, calloc, realloc, memalign)
 * with its return addresses, and every free of one, to <BIGALLOC_OUT>.<pid>; the binary's
 * mappings head the file. Build and wrap as tools/malloccount.c says:
 *   mkdir -p .scratch/bt && gcc -O1 -shared -fPIC -o .scratch/bt/libbig.so tools/bigalloc.c -lpthread
 *   #!/bin/sh
 *   LD_PRELOAD=$PWD/.scratch/bt/libbig.so BIGALLOC_OUT=$PWD/.scratch/bt/out-A exec <binary> "$@"
 * then `python3 -I tools/bigheld.py <out file> <binary> <from> <to> [at]` (unix seconds): the
 * blocks allocated between from and to and still held at `at`, grouped by stack, named by
 * addr2line from the binary's debug info. Blocks under 16 KiB are not seen: tell them by
 * tools/malloccount.c's live count. Not for timing (a backtrace per large block). */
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
extern void *__libc_malloc(size_t);
extern void __libc_free(void *);
extern void *__libc_calloc(size_t, size_t);
extern void *__libc_realloc(void *, size_t);
extern void *__libc_memalign(size_t, size_t);
#define BIG 16384
static int fd = -1;
static __thread int busy;
static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
static void open_out(void) {
    if (fd >= 0) return;
    const char *o = getenv("BIGALLOC_OUT");
    if (!o) o = "bigalloc";
    char p[512];
    snprintf(p, sizeof p, "%s.%d", o, getpid());
    fd = open(p, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    FILE *m = fopen("/proc/self/maps", "r");
    char line[600];
    while (m && fgets(line, sizeof line, m)) {
        if (strstr(line, "dredgr")) { if (write(fd, "# ", 2) < 0 || write(fd, line, strlen(line)) < 0) break; }
    }
    if (m) fclose(m);
}
static void logit(char kind, void *p, size_t n, void *old) {
    if (busy) return;
    busy = 1;
    void *bt[24];
    int k = n ? backtrace(bt, 24) : 0;
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    char buf[1024];
    int len = snprintf(buf, sizeof buf, "%c %ld.%03ld %p %zu %p", kind, (long)ts.tv_sec, ts.tv_nsec / 1000000, p, n, old);
    for (int i = 2; i < k && len < (int)sizeof buf - 24; i++) len += snprintf(buf + len, sizeof buf - len, " %p", bt[i]);
    buf[len++] = '\n';
    pthread_mutex_lock(&mu);
    open_out();
    if (fd >= 0 && write(fd, buf, len) < 0) {}
    pthread_mutex_unlock(&mu);
    busy = 0;
}
void *malloc(size_t n) { void *p = __libc_malloc(n); if (n >= BIG && p) logit('a', p, n, 0); return p; }
void free(void *p) { if (p && malloc_usable_size(p) >= BIG) logit('f', p, 0, 0); __libc_free(p); }
void *calloc(size_t a, size_t b) { void *p = __libc_calloc(a, b); if (a * b >= BIG && p) logit('a', p, a * b, 0); return p; }
void *realloc(void *o, size_t n) {
    size_t os = o ? malloc_usable_size(o) : 0;
    void *p = __libc_realloc(o, n);
    if (!p) return p;
    if (n >= BIG) logit('r', p, n, o);
    else if (os >= BIG) logit('f', o, 0, 0);
    return p;
}
void *memalign(size_t a, size_t n) { void *p = __libc_memalign(a, n); if (n >= BIG && p) logit('a', p, n, 0); return p; }
void *aligned_alloc(size_t a, size_t n) { return memalign(a, n); }
int posix_memalign(void **r, size_t a, size_t n) { void *p = __libc_memalign(a, n); if (!p) return 12; if (n >= BIG) logit('a', p, n, 0); *r = p; return 0; }
