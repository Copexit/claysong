/* (claysong, Linux) The confined game's file layer: what Landlock refuses the game's own code (EACCES: a folder of the
   player's that the builder serves, docs/dev/reference/sandbox.md "The files slot") is asked of the builder (game/game.h
   game_builder_file_fd, the client game/crates/longshot-game/src/builder_connection/files.rs; the builder's side
   build_core::files_linux, its rules build_core::files_rules), which opens it as the player under the sandbox's roots
   and sends the descriptor back. Reads and writes on it are the game's own; only the open is the builder's.

   How it is reached: the game's links wrap these names (lld's --wrap, builder/crates/build-compile/src/lib.rs
   LINUX_FILE_WRAPS): the executable's and the renderer's module's (longshot_vk.so, its own copy of this file) every
   call of open, fopen, opendir, mkdir, rename, unlink... comes here, the host's C, the renderer's C++ (libstdc++ is linked
   in), the game's Rust std::fs (its static library is in the same linking) alike. Not the system's libraries (Mesa, the
   Vulkan loader, SDL): they open what the Landlock rules keep for them.

   Each function calls the real one first, and asks the builder only when it failed with EACCES (a rename, a linking's
   EXDEV too: Landlock's answer to a move between folders it cannot refer): so it keeps no list of roots, an unconfined
   run never asks, and a run the builder serves nothing (no CLAYSONG_FILES_FD) answers at once. A path is made whole
   first (hos_file_whole): relative ones against the working folder or the descriptor's folder, doubled and trailing
   '/' and '.' parts dropped, a '..' part resolved by the system (realpath of what is before it). stat and access are
   never refused by Landlock, so they are not here. */
#ifdef __linux__
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include "../game/game.h"

/* (the renderer's module, its own copy: the executable's client, found when the module loads (HOS_FILE_RENDERER,
   build-compile's plan.rs). The executable's linking needs it: a strong reference there) */
#ifdef HOS_FILE_RENDERER
#pragma weak game_builder_file_fd
#endif

#define REAL(ret, name, ...) ret __real_##name(__VA_ARGS__) __attribute__((weak))
REAL(int, open, const char *, int, ...);
REAL(int, open64, const char *, int, ...);
REAL(int, openat, int, const char *, int, ...);
REAL(int, openat64, int, const char *, int, ...);
REAL(int, creat, const char *, mode_t);
REAL(FILE *, fopen, const char *, const char *);
REAL(FILE *, fopen64, const char *, const char *);
REAL(FILE *, freopen, const char *, const char *, FILE *);
REAL(DIR *, opendir, const char *);
REAL(int, mkdir, const char *, mode_t);
REAL(int, mkdirat, int, const char *, mode_t);
REAL(int, rmdir, const char *);
REAL(int, unlink, const char *);
REAL(int, unlinkat, int, const char *, int);
REAL(int, remove, const char *);
REAL(int, rename, const char *, const char *);
REAL(int, renameat, int, const char *, int, const char *);
REAL(int, renameat2, int, const char *, int, const char *, unsigned);
REAL(int, truncate, const char *, off_t);
REAL(int, mkstemp, char *);
REAL(int, mkostemp, char *, int);
/* (the large-file names: the same calls) */
REAL(int, creat64, const char *, mode_t);
REAL(FILE *, freopen64, const char *, const char *, FILE *);
REAL(int, truncate64, const char *, off64_t);
REAL(int, mkstemp64, char *);
REAL(int, mkostemp64, char *, int);
/* (_FORTIFY_SOURCE's: what an open with no mode becomes in a fortified object, libstdc++.a's std::filesystem among
   them) */
REAL(int, __open_2, const char *, int);
REAL(int, __open64_2, const char *, int);
REAL(int, __openat_2, int, const char *, int);
REAL(int, __openat64_2, int, const char *, int);

/* the flags the builder takes (build_core::files_rules::posix FLAGS_OK): any other open is not asked */
#define FLAGS_OK                                                                                                      \
    (O_ACCMODE | O_CREAT | O_EXCL | O_NOCTTY | O_TRUNC | O_APPEND | O_NONBLOCK | O_DSYNC | O_DIRECT | O_LARGEFILE |    \
     O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC | O_SYNC)
#ifndef RENAME_NOREPLACE
#define RENAME_NOREPLACE 1
#endif

/* path (relative to dirfd: AT_FDCWD the working folder) made whole into out (cap bytes): 1, or 0 when it cannot be
   (the folder unknown, too long, a '..' whose folder is not there). Its buffers are the heap's: a refused call is rare,
   and a thread's stack small */
int hos_file_whole(int dirfd, const char *path, char *out, size_t cap) {
    if (!path || !*path || cap < 2) return 0;
    char *raw = malloc(PATH_MAX * 2), *tmp = malloc(PATH_MAX * 2 + 4);
    int ok = raw && tmp;
    if (ok && path[0] == '/') {
        ok = strlen(path) < PATH_MAX * 2;
        if (ok) strcpy(raw, path);
    } else if (ok) {
        if (dirfd == AT_FDCWD) {
            ok = getcwd(tmp, PATH_MAX) != NULL;
        } else {
            char linking[64];
            snprintf(linking, sizeof linking, "/proc/self/fd/%d", dirfd);
            const ssize_t n = readlink(linking, tmp, PATH_MAX - 1);
            ok = n > 0 && tmp[0] == '/';
            if (ok) tmp[n] = 0;
        }
        ok = ok && (size_t)snprintf(raw, PATH_MAX * 2, "%s/%s", tmp, path) < PATH_MAX * 2;
    }
    /* (parts: empty and '.' dropped; at a '..', what is before it and the '..' resolved by the system) */
    size_t at = 0;
    out[0] = 0;
    for (char *p = raw; ok && *p;) {
        while (*p == '/') p++;
        if (!*p) break;
        char *end = strchr(p, '/');
        const size_t n = end ? (size_t)(end - p) : strlen(p);
        if (n == 1 && p[0] == '.') {
        } else if (n == 2 && p[0] == '.' && p[1] == '.') {
            char real[PATH_MAX];
            snprintf(tmp, PATH_MAX * 2 + 4, "%s/..", at ? out : "");
            ok = realpath(tmp, real) && strlen(real) < cap;
            if (ok) strcpy(out, real), at = strcmp(real, "/") ? strlen(real) : 0;
        } else if (at + 1 + n >= cap) {
            ok = 0;
        } else {
            out[at++] = '/';
            memcpy(out + at, p, n);
            at += n;
            out[at] = 0;
        }
        p += n;
    }
    if (ok && !at) strcpy(out, "/");
    free(raw);
    free(tmp);
    return ok;
}

/* whether path names a folder by its form: a trailing '/' (or "." / ".." last): what is made of it, removed or renamed
   is a folder's, never a file's */
static int dir_form(const char *path) {
    const size_t n = path ? strlen(path) : 0;
    if (!n) return 0;
    if (path[n - 1] == '/') return 1;
    const char *leaf = strrchr(path, '/');
    leaf = leaf ? leaf + 1 : path;
    return !strcmp(leaf, ".") || !strcmp(leaf, "..");
}
/* ENOTDIR for a path in a folder's form that is no folder (a file), EISDIR for a folder: what the system's call says */
static int not_a_folder(const char *path) {
    struct stat st;
    errno = stat(path, &st) == 0 && S_ISDIR(st.st_mode) ? EISDIR : ENOTDIR;
    return -1;
}

/* one request of the builder's (game_builder_file_fd), path relative to dirfd (path2 to dirfd2): the result
   (GAME_BUILDER_*), -1 none asked; *err the errno to set, *fd the descriptor. A limit reached (BUSY): asked again after
   a millisecond, for 2 s at most */
static int ask(int op, uint32_t flags, uint32_t mode, int dirfd, const char *path, int dirfd2, const char *path2, int *err,
               int *fd) {
    *fd = -1;
#ifdef HOS_FILE_RENDERER
    if (!&game_builder_file_fd) return -1;   /* (the module loaded by something that is not the game) */
#endif
    char *a = malloc(PATH_MAX * 2);
    char *b = a ? a + PATH_MAX : NULL;
    int r = -1;
    if (a && hos_file_whole(dirfd, path, a, PATH_MAX) && (!path2 || hos_file_whole(dirfd2, path2, b, PATH_MAX))) {
        for (int tries = 0;; tries++) {
            r = game_builder_file_fd(op, flags, mode, a, path2 ? b : NULL, err, fd);
            if (r != GAME_BUILDER_E_BUSY || tries >= 2000) break;
            const struct timespec ms = {0, 1000000};
            nanosleep(&ms, NULL);
        }
    }
    free(a);
    return r;
}

/* the builder's answer as the call's: 0 done (*fd the descriptor), -1 with errno set (was: the system's own errno,
   kept when the builder could not be asked or refused) */
static int answer(int r, int err, int was) {
    if (r == GAME_BUILDER_OK) return 0;
    errno = r == GAME_BUILDER_E_FAILED ? err : was;
    return -1;
}

/* an open asked of the builder (the system refused it with was): the descriptor, -1 with errno */
static int open_served(int dirfd, const char *path, int flags, mode_t mode, int was) {
    if ((flags & ~FLAGS_OK) || (flags & O_ACCMODE) == O_ACCMODE) return errno = was, -1;
    /* (a folder's form: opened as a folder alone, never a file made of it) */
    if (dir_form(path)) {
        if (flags & O_CREAT) return errno = EISDIR, -1;
        flags |= O_DIRECTORY;
    }
    int err = 0, fd = -1;
    const uint32_t m = (flags & O_CREAT) ? (uint32_t)(mode & 0777) : 0;
    const int r = ask(GAME_FILE_OPEN, (uint32_t)(flags & ~O_CLOEXEC) | O_CLOEXEC, m, dirfd, path, AT_FDCWD, NULL, &err, &fd);
    if (answer(r, err, was) < 0) return -1;
    if (!(flags & O_CLOEXEC)) fcntl(fd, F_SETFD, 0);
    return fd;
}

/* one name's op (MKDIR, DELETE, RMDIR) asked of the builder: 0, or -1 with errno */
static int op_served(int op, int dirfd, const char *path, mode_t mode, int was) {
    if (op == GAME_FILE_DELETE && dir_form(path)) return not_a_folder(path);
    int err = 0, fd = -1;
    const int r = ask(op, 0, op == GAME_FILE_MKDIR ? (uint32_t)(mode & 0777) : 0, dirfd, path, AT_FDCWD, NULL, &err, &fd);
    return answer(r, err, was);
}

static int rename_served(int d1, const char *a, int d2, const char *b, unsigned flags, int was) {
    if (flags & ~(unsigned)RENAME_NOREPLACE) return errno = was, -1;
    /* (a folder's form on either side: a folder's rename alone) */
    struct stat st;
    if ((dir_form(a) || dir_form(b)) && !(stat(a, &st) == 0 && S_ISDIR(st.st_mode))) return errno = ENOTDIR, -1;
    int err = 0, fd = -1;
    return answer(ask(GAME_FILE_RENAME, flags, 0, d1, a, d2, b, &err, &fd), err, was);
}

static int refused(int r) { return r < 0 && errno == EACCES; }
static mode_t mode_of(int flags, va_list ap) { return (flags & (O_CREAT | O_TMPFILE)) == O_CREAT || (flags & O_TMPFILE) == O_TMPFILE ? (mode_t)va_arg(ap, int) : 0; }

int __wrap_open(const char *path, int flags, ...) {
    va_list ap;
    va_start(ap, flags);
    const mode_t mode = mode_of(flags, ap);
    va_end(ap);
    const int fd = __real_open(path, flags, mode);
    return refused(fd) ? open_served(AT_FDCWD, path, flags, mode, errno) : fd;
}
int __wrap_open64(const char *path, int flags, ...) {
    va_list ap;
    va_start(ap, flags);
    const mode_t mode = mode_of(flags, ap);
    va_end(ap);
    const int fd = __real_open64(path, flags, mode);
    return refused(fd) ? open_served(AT_FDCWD, path, flags, mode, errno) : fd;
}
int __wrap_openat(int dirfd, const char *path, int flags, ...) {
    va_list ap;
    va_start(ap, flags);
    const mode_t mode = mode_of(flags, ap);
    va_end(ap);
    const int fd = __real_openat(dirfd, path, flags, mode);
    return refused(fd) ? open_served(dirfd, path, flags, mode, errno) : fd;
}
int __wrap_openat64(int dirfd, const char *path, int flags, ...) {
    va_list ap;
    va_start(ap, flags);
    const mode_t mode = mode_of(flags, ap);
    va_end(ap);
    const int fd = __real_openat64(dirfd, path, flags, mode);
    return refused(fd) ? open_served(dirfd, path, flags, mode, errno) : fd;
}
int __wrap_creat(const char *path, mode_t mode) {
    const int fd = __real_creat(path, mode);
    return refused(fd) ? open_served(AT_FDCWD, path, O_CREAT | O_WRONLY | O_TRUNC, mode, errno) : fd;
}
int __wrap_creat64(const char *path, mode_t mode) {
    const int fd = __real_creat64(path, mode);
    return refused(fd) ? open_served(AT_FDCWD, path, O_CREAT | O_WRONLY | O_TRUNC, mode, errno) : fd;
}
/* (fortified opens: no mode, never O_CREAT) */
int __wrap___open_2(const char *path, int flags) {
    const int fd = __real___open_2(path, flags);
    return refused(fd) ? open_served(AT_FDCWD, path, flags, 0, errno) : fd;
}
int __wrap___open64_2(const char *path, int flags) {
    const int fd = __real___open64_2(path, flags);
    return refused(fd) ? open_served(AT_FDCWD, path, flags, 0, errno) : fd;
}
int __wrap___openat_2(int dirfd, const char *path, int flags) {
    const int fd = __real___openat_2(dirfd, path, flags);
    return refused(fd) ? open_served(dirfd, path, flags, 0, errno) : fd;
}
int __wrap___openat64_2(int dirfd, const char *path, int flags) {
    const int fd = __real___openat64_2(dirfd, path, flags);
    return refused(fd) ? open_served(dirfd, path, flags, 0, errno) : fd;
}

/* fopen's mode as open's flags and fdopen's mode ("r", "w+"...): 0 for one fopen would refuse */
static int stdio_mode(const char *mode, int *flags, char *plain) {
    int f;
    switch (mode ? mode[0] : 0) {
    case 'r': f = O_RDONLY; break;
    case 'w': f = O_WRONLY | O_CREAT | O_TRUNC; break;
    case 'a': f = O_WRONLY | O_CREAT | O_APPEND; break;
    default: return 0;
    }
    int k = 0;
    plain[k++] = mode[0];
    for (const char *c = mode + 1; *c && *c != ','; c++) {
        if (*c == '+') f = (f & ~O_ACCMODE) | O_RDWR, plain[k++] = '+';
        else if (*c == 'x') f |= O_EXCL;
        else if (*c == 'e') f |= O_CLOEXEC;
    }
    plain[k] = 0;
    *flags = f;
    return 1;
}

static FILE *fopen_served(const char *path, const char *mode, int was) {
    int flags;
    char plain[4];
    if (!stdio_mode(mode, &flags, plain)) return errno = was, NULL;
    const int fd = open_served(AT_FDCWD, path, flags, 0666, was);
    if (fd < 0) return NULL;
    FILE *f = fdopen(fd, plain);
    if (!f) {
        const int e = errno;
        close(fd);
        errno = e;
    }
    return f;
}

FILE *__wrap_fopen(const char *path, const char *mode) {
    FILE *f = __real_fopen(path, mode);
    return !f && errno == EACCES ? fopen_served(path, mode, errno) : f;
}
FILE *__wrap_fopen64(const char *path, const char *mode) {
    FILE *f = __real_fopen64(path, mode);
    return !f && errno == EACCES ? fopen_served(path, mode, errno) : f;
}
/* (freopen closes the stream even when it fails: the open is tried first, the stream then pointed at it in place. A
   served one keeps the stream's own mode, its buffering and orientation: the game reopens its standard streams for
   writing alone, as they were) */
static FILE *freopen_served(FILE *(*real)(const char *, const char *, FILE *), const char *path, const char *mode,
                            FILE *stream) {
    int flags;
    char plain[4];
    if (!path || !stdio_mode(mode, &flags, plain)) return real(path, mode, stream);
    int fd = __real_open(path, flags | O_CLOEXEC, 0666);
    if (fd >= 0) {
        close(fd);
        return real(path, mode, stream);
    }
    if (errno != EACCES || (fd = open_served(AT_FDCWD, path, flags, 0666, errno)) < 0) return NULL;
    fflush(stream);
    const int r = dup3(fd, fileno(stream), (flags & O_CLOEXEC) ? O_CLOEXEC : 0);
    close(fd);
    if (r < 0) return NULL;
    clearerr(stream);
    return stream;
}
FILE *__wrap_freopen(const char *path, const char *mode, FILE *stream) {
    return freopen_served(__real_freopen, path, mode, stream);
}
FILE *__wrap_freopen64(const char *path, const char *mode, FILE *stream) {
    return freopen_served(__real_freopen64, path, mode, stream);
}

DIR *__wrap_opendir(const char *path) {
    DIR *d = __real_opendir(path);
    if (d || errno != EACCES) return d;
    const int was = errno;
    int err = 0, fd = -1;
    if (answer(ask(GAME_FILE_LIST, 0, 0, AT_FDCWD, path, AT_FDCWD, NULL, &err, &fd), err, was) < 0) return NULL;
    d = fdopendir(fd);
    if (!d) {
        const int e = errno;
        close(fd);
        errno = e;
    }
    return d;
}

int __wrap_mkdir(const char *path, mode_t mode) {
    const int r = __real_mkdir(path, mode);
    return refused(r) ? op_served(GAME_FILE_MKDIR, AT_FDCWD, path, mode, errno) : r;
}
int __wrap_mkdirat(int dirfd, const char *path, mode_t mode) {
    const int r = __real_mkdirat(dirfd, path, mode);
    return refused(r) ? op_served(GAME_FILE_MKDIR, dirfd, path, mode, errno) : r;
}
int __wrap_rmdir(const char *path) {
    const int r = __real_rmdir(path);
    return refused(r) ? op_served(GAME_FILE_RMDIR, AT_FDCWD, path, 0, errno) : r;
}
int __wrap_unlink(const char *path) {
    const int r = __real_unlink(path);
    return refused(r) ? op_served(GAME_FILE_DELETE, AT_FDCWD, path, 0, errno) : r;
}
int __wrap_unlinkat(int dirfd, const char *path, int flags) {
    const int r = __real_unlinkat(dirfd, path, flags);
    if (!refused(r) || (flags & ~AT_REMOVEDIR)) return r;
    return op_served((flags & AT_REMOVEDIR) ? GAME_FILE_RMDIR : GAME_FILE_DELETE, dirfd, path, 0, errno);
}
/* (remove: a file, else a folder, as libc's) */
int __wrap_remove(const char *path) {
    const int r = __real_remove(path);
    if (!refused(r)) return r;
    const int was = errno;
    if (op_served(GAME_FILE_DELETE, AT_FDCWD, path, 0, was) == 0) return 0;
    return errno == EISDIR ? op_served(GAME_FILE_RMDIR, AT_FDCWD, path, 0, was) : -1;
}

static int move_refused(int r) { return r < 0 && (errno == EACCES || errno == EXDEV); }
int __wrap_rename(const char *a, const char *b) {
    const int r = __real_rename(a, b);
    return move_refused(r) ? rename_served(AT_FDCWD, a, AT_FDCWD, b, 0, errno) : r;
}
int __wrap_renameat(int d1, const char *a, int d2, const char *b) {
    const int r = __real_renameat(d1, a, d2, b);
    return move_refused(r) ? rename_served(d1, a, d2, b, 0, errno) : r;
}
int __wrap_renameat2(int d1, const char *a, int d2, const char *b, unsigned flags) {
    const int r = __real_renameat2(d1, a, d2, b, flags);
    return move_refused(r) ? rename_served(d1, a, d2, b, flags, errno) : r;
}

/* (truncate: the file opened for writing by the builder, cut here) */
static int truncate_served(const char *path, off64_t len, int was);
int __wrap_truncate(const char *path, off_t len) {
    const int r = __real_truncate(path, len);
    return refused(r) ? truncate_served(path, len, errno) : r;
}
int __wrap_truncate64(const char *path, off64_t len) {
    const int r = __real_truncate64(path, len);
    return refused(r) ? truncate_served(path, len, errno) : r;
}
static int truncate_served(const char *path, off64_t len, int was) {
    const int fd = open_served(AT_FDCWD, path, O_WRONLY | O_CLOEXEC, 0, was);
    if (fd < 0) return -1;
    const int t = ftruncate64(fd, len);
    const int e = errno;
    close(fd);
    errno = e;
    return t;
}

/* (mkstemp: names tried as libc's, each made new by the builder) */
static int mkostemp_served(char *tmpl, int flags, int was) {
    const size_t n = tmpl ? strlen(tmpl) : 0;
    if (n < 6 || strcmp(tmpl + n - 6, "XXXXXX")) return errno = EINVAL, -1;
    static const char letters[] = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    uint64_t v = (uint64_t)t.tv_nsec ^ ((uint64_t)t.tv_sec << 20) ^ ((uint64_t)getpid() << 40) ^ (uintptr_t)tmpl;
    for (int tries = 0; tries < 100; tries++) {
        for (int i = 0; i < 6; i++) {
            v = v * 6364136223846793005ULL + 1442695040888963407ULL;
            tmpl[n - 6 + i] = letters[(v >> 33) % 62];
        }
        const int fd = open_served(AT_FDCWD, tmpl, O_RDWR | O_CREAT | O_EXCL | (flags & (O_CLOEXEC | O_APPEND | O_SYNC)),
                                   0600, was);
        if (fd >= 0 || errno != EEXIST) return fd;
    }
    return errno = EEXIST, -1;
}
/* (libc's leaves its last name in the template when it fails: the X's put back first) */
static int x_again(char *tmpl, int fd) {
    const size_t n = tmpl ? strlen(tmpl) : 0;
    if (refused(fd) && n >= 6) memset(tmpl + n - 6, 'X', 6);
    return refused(fd);
}
int __wrap_mkstemp(char *tmpl) {
    const int fd = __real_mkstemp(tmpl);
    return x_again(tmpl, fd) ? mkostemp_served(tmpl, 0, EACCES) : fd;
}
int __wrap_mkostemp(char *tmpl, int flags) {
    const int fd = __real_mkostemp(tmpl, flags);
    return x_again(tmpl, fd) ? mkostemp_served(tmpl, flags, EACCES) : fd;
}
int __wrap_mkstemp64(char *tmpl) {
    const int fd = __real_mkstemp64(tmpl);
    return x_again(tmpl, fd) ? mkostemp_served(tmpl, 0, EACCES) : fd;
}
int __wrap_mkostemp64(char *tmpl, int flags) {
    const int fd = __real_mkostemp64(tmpl, flags);
    return x_again(tmpl, fd) ? mkostemp_served(tmpl, flags, EACCES) : fd;
}
#endif
