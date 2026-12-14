/* LD_PRELOAD file-operation logger for the io-budget test (tests/io_budget.rs).
 * Build: cc -shared -fPIC -O2 -o shim.so shim.c -ldl -lpthread
 * Run with SHIM_LOG=<file>. One line per call: "<monotonic s.ns>\t<func>\t<path>\t<return>\t<pid>".
 * Paths of *at() calls are joined to the directory of their fd when that fd was opened
 * through the shim; other fds are logged as "fd<n>". Without SHIM_LOG nothing is written. */
#define _GNU_SOURCE
#define _LARGEFILE64_SOURCE
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>

#define MAXFD 4096
#define PATHN 512

static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
static int logfd = -1;
static char fdtab[MAXFD][PATHN]; /* path of each fd opened through the shim */

__attribute__((constructor)) static void shim_init(void) {
    const char *p = getenv("SHIM_LOG");
    if (p && *p) logfd = open(p, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
}

#define RESOLVE(var, name) do { if (!(var)) (var) = dlsym(RTLD_NEXT, name); } while (0)

static __typeof__(&open) real_open;
static __typeof__(&open64) real_open64;
static __typeof__(&openat) real_openat;
static __typeof__(&openat64) real_openat64;
static __typeof__(&statx) real_statx;
static __typeof__(&stat) real_stat;
static __typeof__(&stat64) real_stat64;
static __typeof__(&lstat) real_lstat;
static __typeof__(&lstat64) real_lstat64;
static __typeof__(&fstatat) real_fstatat;
static __typeof__(&fstatat64) real_fstatat64;
static __typeof__(&access) real_access;
static __typeof__(&faccessat) real_faccessat;
static __typeof__(&readlink) real_readlink;
static __typeof__(&rename) real_rename;
static __typeof__(&renameat) real_renameat;
static __typeof__(&unlink) real_unlink;
static __typeof__(&unlinkat) real_unlinkat;
static __typeof__(&mkdir) real_mkdir;
static __typeof__(&opendir) real_opendir;
static __typeof__(&realpath) real_realpath;
static __typeof__(&fsync) real_fsync;
static __typeof__(&fdatasync) real_fdatasync;
static __typeof__(&write) real_write;
static __typeof__(&pwrite64) real_pwrite64;
static __typeof__(&writev) real_writev;
static __typeof__(&pwritev) real_pwritev;
static __typeof__(&fwrite) real_fwrite;
static __typeof__(&ftruncate) real_ftruncate;
static __typeof__(&ftruncate64) real_ftruncate64;
static __typeof__(&close) real_close;

/* Copies the path of a tracked fd into out; 0 when the fd was not opened through the shim. */
static int fd_get(int fd, char *out, size_t n) {
    int ok = 0;
    if (fd < 0 || fd >= MAXFD) return 0;
    pthread_mutex_lock(&mu);
    if (fdtab[fd][0]) {
        snprintf(out, n, "%s", fdtab[fd]);
        ok = 1;
    }
    pthread_mutex_unlock(&mu);
    return ok;
}

static void fdtab_set(int fd, const char *path) {
    if (fd < 0 || fd >= MAXFD) return;
    pthread_mutex_lock(&mu);
    snprintf(fdtab[fd], PATHN, "%s", path ? path : "?");
    pthread_mutex_unlock(&mu);
}

static void fd_clear(int fd) {
    if (fd < 0 || fd >= MAXFD) return;
    pthread_mutex_lock(&mu);
    fdtab[fd][0] = 0;
    pthread_mutex_unlock(&mu);
}

/* The path of a *at() call: the dirfd's path joined with the relative path. */
static void full_path(int dirfd, const char *path, char *out, size_t n) {
    if (!path) { snprintf(out, n, "-"); return; }
    if (path[0] == '/' || dirfd == AT_FDCWD) { snprintf(out, n, "%s", path); return; }
    char base[PATHN];
    if (fd_get(dirfd, base, sizeof base)) snprintf(out, n, "%s/%s", base, path);
    else snprintf(out, n, "fd%d/%s", dirfd, path);
}

/* One log line. errno is kept, so the logging does not change what the caller sees. */
static void log_call(const char *func, const char *path, long val) {
    int e = errno;
    struct timespec ts;
    char buf[PATHN * 3 + 128];
    clock_gettime(CLOCK_MONOTONIC, &ts);
    int n = snprintf(buf, sizeof buf, "%ld.%09ld\t%s\t%s\t%ld\t%ld\n",
                     (long)ts.tv_sec, ts.tv_nsec, func, path ? path : "-", val, (long)getpid());
    if (n < 0) n = 0;
    if (n >= (int)sizeof buf) n = sizeof buf - 1;
    RESOLVE(real_write, "write");
    pthread_mutex_lock(&mu);
    if (logfd >= 0 && real_write) real_write(logfd, buf, n);
    pthread_mutex_unlock(&mu);
    errno = e;
}

/* A write of r bytes on fd. */
static void log_write(const char *func, int fd, ssize_t r) {
    char p[PATHN];
    if (!fd_get(fd, p, sizeof p)) snprintf(p, sizeof p, "fd%d", fd);
    log_call(func, p, r);
}

/* ---- writes ---- */

ssize_t write(int fd, const void *buf, size_t n) {
    RESOLVE(real_write, "write");
    ssize_t r = real_write(fd, buf, n);
    char p[PATHN];
    if (fd_get(fd, p, sizeof p)) log_call("write", p, r);
    return r;
}

ssize_t pwrite64(int fd, const void *buf, size_t n, off64_t off) {
    RESOLVE(real_pwrite64, "pwrite64");
    ssize_t r = real_pwrite64(fd, buf, n, off);
    log_write("pwrite64", fd, r);
    return r;
}

ssize_t writev(int fd, const struct iovec *iov, int cnt) {
    RESOLVE(real_writev, "writev");
    ssize_t r = real_writev(fd, iov, cnt);
    log_write("writev", fd, r);
    return r;
}

ssize_t pwritev(int fd, const struct iovec *iov, int cnt, off_t off) {
    RESOLVE(real_pwritev, "pwritev");
    ssize_t r = real_pwritev(fd, iov, cnt, off);
    log_write("pwritev", fd, r);
    return r;
}

size_t fwrite(const void *ptr, size_t size, size_t nmemb, FILE *s) {
    RESOLVE(real_fwrite, "fwrite");
    size_t r = real_fwrite(ptr, size, nmemb, s);
    int fd = s ? fileno(s) : -1;
    if (fd >= 0) log_write("fwrite", fd, (ssize_t)(r * size));
    return r;
}

int ftruncate(int fd, off_t len) {
    RESOLVE(real_ftruncate, "ftruncate");
    int r = real_ftruncate(fd, len);
    char p[PATHN];
    if (!fd_get(fd, p, sizeof p)) snprintf(p, sizeof p, "fd%d", fd);
    log_call("ftruncate", p, (long)len);
    return r;
}

int ftruncate64(int fd, off64_t len) {
    RESOLVE(real_ftruncate64, "ftruncate64");
    int r = real_ftruncate64(fd, len);
    char p[PATHN];
    if (!fd_get(fd, p, sizeof p)) snprintf(p, sizeof p, "fd%d", fd);
    log_call("ftruncate64", p, (long)len);
    return r;
}

int fsync(int fd) {
    RESOLVE(real_fsync, "fsync");
    int r = real_fsync(fd);
    char p[PATHN];
    if (!fd_get(fd, p, sizeof p)) snprintf(p, sizeof p, "fd%d", fd);
    log_call("fsync", p, r);
    return r;
}

int fdatasync(int fd) {
    RESOLVE(real_fdatasync, "fdatasync");
    int r = real_fdatasync(fd);
    char p[PATHN];
    if (!fd_get(fd, p, sizeof p)) snprintf(p, sizeof p, "fd%d", fd);
    log_call("fdatasync", p, r);
    return r;
}

int close(int fd) {
    RESOLVE(real_close, "close");
    fd_clear(fd);
    return real_close(fd);
}

/* ---- open ---- */

int open(const char *path, int flags, ...) {
    mode_t mode = 0;
    if (flags & (O_CREAT | O_TMPFILE)) { va_list ap; va_start(ap, flags); mode = va_arg(ap, int); va_end(ap); }
    RESOLVE(real_open, "open");
    int r = real_open(path, flags, mode);
    log_call("open", path, r);
    if (r >= 0) fdtab_set(r, path);
    return r;
}

int open64(const char *path, int flags, ...) {
    mode_t mode = 0;
    if (flags & (O_CREAT | O_TMPFILE)) { va_list ap; va_start(ap, flags); mode = va_arg(ap, int); va_end(ap); }
    RESOLVE(real_open64, "open64");
    int r = real_open64(path, flags, mode);
    log_call("open64", path, r);
    if (r >= 0) fdtab_set(r, path);
    return r;
}

int openat(int dirfd, const char *path, int flags, ...) {
    mode_t mode = 0;
    if (flags & (O_CREAT | O_TMPFILE)) { va_list ap; va_start(ap, flags); mode = va_arg(ap, int); va_end(ap); }
    RESOLVE(real_openat, "openat");
    int r = real_openat(dirfd, path, flags, mode);
    char full[PATHN * 2];
    full_path(dirfd, path, full, sizeof full);
    log_call("openat", full, r);
    if (r >= 0) fdtab_set(r, full);
    return r;
}

int openat64(int dirfd, const char *path, int flags, ...) {
    mode_t mode = 0;
    if (flags & (O_CREAT | O_TMPFILE)) { va_list ap; va_start(ap, flags); mode = va_arg(ap, int); va_end(ap); }
    RESOLVE(real_openat64, "openat64");
    int r = real_openat64(dirfd, path, flags, mode);
    char full[PATHN * 2];
    full_path(dirfd, path, full, sizeof full);
    log_call("openat64", full, r);
    if (r >= 0) fdtab_set(r, full);
    return r;
}

/* ---- stat family ---- */

int statx(int dirfd, const char *path, int flags, unsigned int mask, struct statx *buf) {
    RESOLVE(real_statx, "statx");
    int r = real_statx(dirfd, path, flags, mask, buf);
    char full[PATHN * 2];
    full_path(dirfd, path, full, sizeof full);
    log_call("statx", full, r);
    return r;
}

int stat(const char *path, struct stat *buf) {
    RESOLVE(real_stat, "stat");
    int r = real_stat(path, buf);
    log_call("stat", path, r);
    return r;
}

int stat64(const char *path, struct stat64 *buf) {
    RESOLVE(real_stat64, "stat64");
    int r = real_stat64(path, buf);
    log_call("stat64", path, r);
    return r;
}

int lstat(const char *path, struct stat *buf) {
    RESOLVE(real_lstat, "lstat");
    int r = real_lstat(path, buf);
    log_call("lstat", path, r);
    return r;
}

int lstat64(const char *path, struct stat64 *buf) {
    RESOLVE(real_lstat64, "lstat64");
    int r = real_lstat64(path, buf);
    log_call("lstat64", path, r);
    return r;
}

int fstatat(int dirfd, const char *path, struct stat *buf, int flags) {
    RESOLVE(real_fstatat, "fstatat");
    int r = real_fstatat(dirfd, path, buf, flags);
    char full[PATHN * 2];
    full_path(dirfd, path, full, sizeof full);
    log_call("fstatat", full, r);
    return r;
}

int fstatat64(int dirfd, const char *path, struct stat64 *buf, int flags) {
    RESOLVE(real_fstatat64, "fstatat64");
    int r = real_fstatat64(dirfd, path, buf, flags);
    char full[PATHN * 2];
    full_path(dirfd, path, full, sizeof full);
    log_call("fstatat64", full, r);
    return r;
}

/* ---- access, links, names, directories ---- */

int access(const char *path, int mode) {
    RESOLVE(real_access, "access");
    int r = real_access(path, mode);
    log_call("access", path, r);
    return r;
}

int faccessat(int dirfd, const char *path, int mode, int flags) {
    RESOLVE(real_faccessat, "faccessat");
    int r = real_faccessat(dirfd, path, mode, flags);
    char full[PATHN * 2];
    full_path(dirfd, path, full, sizeof full);
    log_call("faccessat", full, r);
    return r;
}

ssize_t readlink(const char *path, char *buf, size_t len) {
    RESOLVE(real_readlink, "readlink");
    ssize_t r = real_readlink(path, buf, len);
    log_call("readlink", path, r);
    return r;
}

int rename(const char *from, const char *to) {
    RESOLVE(real_rename, "rename");
    int r = real_rename(from, to);
    char both[PATHN * 2 + 8];
    snprintf(both, sizeof both, "%s>%s", from, to);
    log_call("rename", both, r);
    return r;
}

int renameat(int fd1, const char *from, int fd2, const char *to) {
    RESOLVE(real_renameat, "renameat");
    int r = real_renameat(fd1, from, fd2, to);
    char a[PATHN * 2], b[PATHN * 2], both[PATHN * 4 + 8];
    full_path(fd1, from, a, sizeof a);
    full_path(fd2, to, b, sizeof b);
    snprintf(both, sizeof both, "%s>%s", a, b);
    log_call("renameat", both, r);
    return r;
}

int unlink(const char *path) {
    RESOLVE(real_unlink, "unlink");
    int r = real_unlink(path);
    log_call("unlink", path, r);
    return r;
}

int unlinkat(int dirfd, const char *path, int flags) {
    RESOLVE(real_unlinkat, "unlinkat");
    int r = real_unlinkat(dirfd, path, flags);
    char full[PATHN * 2];
    full_path(dirfd, path, full, sizeof full);
    log_call("unlinkat", full, r);
    return r;
}

int mkdir(const char *path, mode_t mode) {
    RESOLVE(real_mkdir, "mkdir");
    int r = real_mkdir(path, mode);
    log_call("mkdir", path, r);
    return r;
}

DIR *opendir(const char *path) {
    RESOLVE(real_opendir, "opendir");
    DIR *d = real_opendir(path);
    log_call("opendir", path, d ? 0 : -1);
    return d;
}

char *realpath(const char *path, char *resolved) {
    RESOLVE(real_realpath, "realpath");
    char *r = real_realpath(path, resolved);
    log_call("realpath", path, r ? 0 : -1);
    return r;
}
