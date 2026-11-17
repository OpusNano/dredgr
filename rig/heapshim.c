/* The soak's view of dredgr's heap (D-195): preloaded into the soaked dredgr only
 * (`LD_PRELOAD`, set by `cargo xtask soak`), it writes glibc's own count of the bytes in use
 * every 5 s to `$HEAPSHIM_OUT` (replaced whole, through a rename), so a leak (bytes in use
 * growing) is told apart from memory the allocator keeps after a busy moment (RssAnon growing,
 * bytes in use not). Built by `cargo xtask soak run|start` with the system's `cc`; never part
 * of dredgr. Costs the process one thread and a `mallinfo2` call (arena locks) every 5 s. */
#define _GNU_SOURCE
#include <malloc.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static char out[4096];
static char tmp[4200];

static void *loop(void *unused) {
    (void)unused;
    for (;;) {
        struct mallinfo2 m = mallinfo2();
        FILE *f = fopen(tmp, "w");
        if (f) {
            /* uordblks: in use on the heaps; hblkhd: in use in blocks mapped alone (also in use);
             * arena: the heaps' size; fordblks: free on the heaps. */
            fprintf(f, "{\"t\":%ld,\"live_kb\":%zu,\"heap_kb\":%zu,\"free_kb\":%zu,\"mapped_kb\":%zu}\n", (long)time(NULL),
                    (m.uordblks + m.hblkhd) / 1024, m.arena / 1024, m.fordblks / 1024, m.hblkhd / 1024);
            fclose(f);
            rename(tmp, out);
        }
        sleep(5);
    }
    return NULL;
}

__attribute__((constructor)) static void heapshim_init(void) {
    char exe[4096];
    ssize_t n = readlink("/proc/self/exe", exe, sizeof exe - 1);
    if (n <= 0) return;
    exe[n] = 0;
    const char *base = strrchr(exe, '/');
    base = base ? base + 1 : exe;
    const char *path = getenv("HEAPSHIM_OUT");
    if (strcmp(base, "dredgr") != 0 || !path || strlen(path) >= sizeof out) return;
    strcpy(out, path);
    snprintf(tmp, sizeof tmp, "%s.tmp", out);
    pthread_t t;
    pthread_attr_t a;
    pthread_attr_init(&a);
    pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
    pthread_create(&t, &a, loop, NULL);
}
