#include <errno.h>
#include <fcntl.h>
#include <libproc.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/event.h>
#include <time.h>
#include <unistd.h>

#define INTERPOSE(wrap, original) \
    __attribute__((used)) static const void *const interpose_##original[2] \
    __attribute__((section("__DATA,__interpose"))) = {(const void *)wrap, (const void *)original}

struct event {
    uint64_t time;
    char kind;
    int64_t timeout_ns;
    int result;
};

static struct event events[8192];
static size_t count;
static size_t lost;
static int ready_fd = -1;
static const char *report;

static void save(char kind, int64_t timeout_ns, int result) {
    if (count < sizeof(events) / sizeof(*events)) {
        events[count++] = (struct event){
            clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW), kind, timeout_ns, result
        };
    } else {
        lost++;
    }
}

static void dump(void) {
    if (!report) return;
    FILE *fd = fopen(report, "w");
    if (!fd) return;
    fprintf(fd, "lost\t%zu\n", lost);
    for (size_t i = 0; i < count; i++) {
        const struct event *e = &events[i];
        fprintf(fd, "%llu\t%c\t%lld\t%d\n", e->time, e->kind, e->timeout_ns, e->result);
    }
    fclose(fd);
}

__attribute__((constructor)) static void start(void) {
    report = getenv("MINICODE_AUDIT_GUARD_TRACE");
    const char *ready = getenv("MINICODE_AUDIT_GUARD_READY");
    if (ready) {
        ready_fd = atoi(ready);
        fcntl(ready_fd, F_SETFD, FD_CLOEXEC);
    }
    if (report) atexit(dump);
}

static int track(pid_t pid, void *buffer, int bytes) {
    int result = proc_listpgrppids(pid, buffer, bytes);
    if (report && pid == getpid() && buffer) {
        int saved = errno;
        save('T', bytes, result);
        if (ready_fd >= 0) {
            (void)write(ready_fd, "T", 1);
            close(ready_fd);
            ready_fd = -1;
        }
        errno = saved;
    }
    return result;
}
INTERPOSE(track, proc_listpgrppids);

static int wait_events(int kq, const struct kevent *changes, int nchanges,
                       struct kevent *out, int nevents, const struct timespec *timeout) {
    int result = kevent(kq, changes, nchanges, out, nevents, timeout);
    if (report && !nchanges && nevents > 0) {
        int saved = errno;
        int64_t ns = timeout ? timeout->tv_sec * 1000000000LL + timeout->tv_nsec : -1;
        save('K', ns, result);
        errno = saved;
    }
    return result;
}
INTERPOSE(wait_events, kevent);
