/* (claysong) The rule host/code_warm.c reads /proc/self/maps by, apart from the OS calls so that tests/test_code_warm.py
   checks it without the game. Plain C, no host dependency. */
#ifndef HOS_CODE_WARM_H
#define HOS_CODE_WARM_H
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static inline int hos_code_warm_hex(const char **p, char end, uint64_t *out) {
    uint64_t v = 0;
    int digits = 0;
    for (; **p && **p != end; (*p)++, digits++) {
        const char c = **p;
        const int d = c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1;
        if (d < 0 || digits >= 16) return 0;
        v = v << 4 | (uint64_t)d;
    }
    if (**p != end || !digits) return 0;
    (*p)++;
    *out = v;
    return 1;
}

/* Select executable mappings of /proc/self/exe by device and inode, even if its path was renamed or deleted. */
static inline int hos_maps_exec_line(const char *line, unsigned int dev_major, unsigned int dev_minor, uint64_t inode,
                                     uint64_t *lo, uint64_t *hi) {
    const char *p = line;
    uint64_t a, b;
    if (!hos_code_warm_hex(&p, '-', &a) || !hos_code_warm_hex(&p, ' ', &b) || b <= a) return 0;
    if (strncmp(p, "r-xp ", 5)) return 0;
    p += 5;
    unsigned int maj, min;
    unsigned long long ino;
    if (!inode || sscanf(p, "%*s %x:%x %llu", &maj, &min, &ino) != 3 ||
        maj != dev_major || min != dev_minor || ino != inode) return 0;
    *lo = a, *hi = b;
    return 1;
}

/* The device /proc/self/maps shows for the executable: that of a line whose inode is the executable's and whose path is
   exe_path (readlink of /proc/self/exe, " (deleted)" and all, as maps writes it). On a btrfs subvolume it is not the device
   stat() gives the executable (the subvolume's anonymous one, 0:60, against the file system's, 00:1f), so the mappings are
   matched by this one; 0 when the line is not the executable's */
static inline int hos_maps_exe_device(const char *line, const char *exe_path, uint64_t inode, unsigned int *dev_major,
                                      unsigned int *dev_minor) {
    unsigned int maj, min;
    unsigned long long ino;
    int at = 0;
    if (!exe_path || !*exe_path || !inode ||
        sscanf(line, "%*s %*s %*s %x:%x %llu%n", &maj, &min, &ino, &at) != 3 || ino != inode) return 0;
    const char *path = line + at;
    while (*path == ' ' || *path == '\t') path++;
    const size_t n = strlen(exe_path);
    if (strncmp(path, exe_path, n) || (path[n] && path[n] != '\n')) return 0;
    *dev_major = maj, *dev_minor = min;
    return 1;
}

#endif
