#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>

#define INTERPOSE(wrap, original) \
    __attribute__((used)) static const void *const interpose_##original[2] \
    __attribute__((section("__DATA,__interpose"))) = {(const void *)wrap, (const void *)original}

static int trace_fd = -1;
static const char *root;
static size_t root_len;

__attribute__((constructor)) static void start(void) {
    root = getenv("MINICODE_AUDIT_IO_ROOT");
    const char *path = getenv("MINICODE_AUDIT_IO_TRACE");
    if (root && path) {
        root_len = strlen(root);
        trace_fd = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0600);
    }
}

static void record(const char *op, int fd, ssize_t bytes, off_t offset, const void *input) {
    if (trace_fd < 0 || fd == trace_fd || fd <= 2 || bytes < 0) return;
    int saved = errno;
    char path[PATH_MAX];
    if (fcntl(fd, F_GETPATH, path) == 0 &&
        strncmp(path, root, root_len) == 0 && (path[root_len] == '/' || path[root_len] == '\0')) {
        const unsigned char *p = input;
        uint32_t commit = 0;
        size_t len = strlen(path);
        if (len >= 4 && !strcmp(path + len - 4, "-wal") && offset >= 32 &&
            (offset - 32) % 4120 == 0 && bytes >= 8 && p) {
            commit = ((uint32_t)p[4] << 24) | ((uint32_t)p[5] << 16) | ((uint32_t)p[6] << 8) | p[7];
        }
        char line[PATH_MAX + 160];
        int length = snprintf(line, sizeof(line), "%llu\t%d\t%s\t%lld\t%lld\t%u\t%s\n",
            clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW), getpid(), op, (long long)bytes,
            (long long)offset, commit, path);
        if (length > 0 && (size_t)length < sizeof(line)) write(trace_fd, line, (size_t)length);
    }
    errno = saved;
}

static ssize_t timed_pwrite(int fd, const void *buf, size_t count, off_t offset) {
    ssize_t result = pwrite(fd, buf, count, offset);
    record("pwrite", fd, result, offset, buf);
    return result;
}
INTERPOSE(timed_pwrite, pwrite);

static ssize_t timed_write(int fd, const void *buf, size_t count) {
    ssize_t result = write(fd, buf, count);
    record("write", fd, result, -1, NULL);
    return result;
}
INTERPOSE(timed_write, write);

static ssize_t timed_writev(int fd, const struct iovec *iov, int count) {
    ssize_t result = writev(fd, iov, count);
    record("writev", fd, result, -1, NULL);
    return result;
}
INTERPOSE(timed_writev, writev);

static int timed_fsync(int fd) {
    int result = fsync(fd);
    record("fsync", fd, result, -1, NULL);
    return result;
}
INTERPOSE(timed_fsync, fsync);

static int timed_truncate(int fd, off_t length) {
    int result = ftruncate(fd, length);
    record("truncate", fd, result, length, NULL);
    return result;
}
INTERPOSE(timed_truncate, ftruncate);
