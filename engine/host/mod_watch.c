/* (claysong) The walks hot reload makes of the mods' folders: host/mod_watch.h has the rules. */
#if !defined(_WIN32) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE
#endif
#include "mod_watch.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

static wchar_t *wide(const char *s) {
    const int n = MultiByteToWideChar(CP_UTF8, 0, s, -1, NULL, 0);
    wchar_t *w = n > 0 ? (wchar_t *)malloc(sizeof *w * (size_t)n) : NULL;
    if (w && !MultiByteToWideChar(CP_UTF8, 0, s, -1, w, n)) free(w), w = NULL;
    return w;
}
#endif

/* ---- the walk and a file's numbers ---- */

#define HASH_DEPTH 12

static void mix(uint64_t *h, const void *p, size_t n) {
    for (size_t i = 0; i < n; i++) *h = (*h ^ ((const unsigned char *)p)[i]) * 0x100000001b3ULL;
}
static uint64_t entry_hash(const char *sub, uint64_t size, uint64_t mtime) {
    uint64_t e = 0xcbf29ce484222325ULL;
    mix(&e, sub, strlen(sub) + 1);
    mix(&e, &size, sizeof size);
    mix(&e, &mtime, sizeof mtime);
    return e;
}
static int skipped(const char *n, int depth, const char *entry_top) {
    return n[0] == '.' || !strcmp(n, "node_modules") ||
           (!depth && entry_top && strcmp(n, entry_top) && (!strcmp(n, "src") || !strcmp(n, "test")));
}

#if defined(_WIN32)
static void hash_walk(const char *dir, const char *rel, int depth, uint64_t *h, int *files, const char *entry_top, int limit) {
    if (depth > HASH_DEPTH || *files >= limit) return;
    char pattern[1200];
    if (snprintf(pattern, sizeof pattern, "%s\\*", dir) >= (int)sizeof pattern) return;
    for (char *p = pattern; *p; p++)
        if (*p == '/') *p = '\\';
    wchar_t *w = wide(pattern);
    if (!w) return;
    WIN32_FIND_DATAW fd;
    HANDLE f = FindFirstFileW(w, &fd);
    free(w);
    if (f == INVALID_HANDLE_VALUE) return;
    do {
        char n[600];
        if (!WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, fd.cFileName, -1, n, sizeof n, NULL, NULL)) continue;
        if (!strcmp(n, ".") || !strcmp(n, "..") || skipped(n, depth, entry_top)) continue;
        char path[1200], sub[700];
        if (snprintf(path, sizeof path, "%s/%s", dir, n) >= (int)sizeof path ||
            snprintf(sub, sizeof sub, "%s%s%s", rel, *rel ? "/" : "", n) >= (int)sizeof sub)
            continue;
        if (fd.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) continue;
        if (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) {
            hash_walk(path, sub, depth + 1, h, files, entry_top, limit);
            continue;
        }
        *h += entry_hash(sub, (uint64_t)fd.nFileSizeHigh << 32 | fd.nFileSizeLow,
                         (uint64_t)fd.ftLastWriteTime.dwHighDateTime << 32 | fd.ftLastWriteTime.dwLowDateTime);
        ++*files;
    } while (*files < limit && FindNextFileW(f, &fd));
    FindClose(f);
}

uint64_t mod_watch_file_sig(const char *path) {
    wchar_t *w = wide(path);
    WIN32_FILE_ATTRIBUTE_DATA a;
    const int ok = w && GetFileAttributesExW(w, GetFileExInfoStandard, &a);
    free(w);
    if (!ok) return 0;
    return entry_hash("", (uint64_t)a.nFileSizeHigh << 32 | a.nFileSizeLow,
                      (uint64_t)a.ftLastWriteTime.dwHighDateTime << 32 | a.ftLastWriteTime.dwLowDateTime) | 1;
}

#else
#include <dirent.h>
#include <sys/stat.h>
static void hash_walk(const char *dir, const char *rel, int depth, uint64_t *h, int *files, const char *entry_top, int limit) {
    if (depth > HASH_DEPTH || *files >= limit) return;
    DIR *d = opendir(dir);
    if (!d) return;
    for (struct dirent *e; *files < limit && (e = readdir(d));) {
        const char *n = e->d_name;
        if (!strcmp(n, ".") || !strcmp(n, "..") || skipped(n, depth, entry_top)) continue;
        char path[1200], sub[700];
        if (snprintf(path, sizeof path, "%s/%s", dir, n) >= (int)sizeof path ||
            snprintf(sub, sizeof sub, "%s%s%s", rel, *rel ? "/" : "", n) >= (int)sizeof sub)
            continue;
        struct stat st;
        if (lstat(path, &st) || S_ISLNK(st.st_mode)) continue;
        if (S_ISDIR(st.st_mode)) {
            hash_walk(path, sub, depth + 1, h, files, entry_top, limit);
            continue;
        }
        *h += entry_hash(sub, (uint64_t)st.st_size, (uint64_t)st.st_mtim.tv_sec * 1000000000ull + (uint64_t)st.st_mtim.tv_nsec);
        ++*files;
    }
    closedir(d);
}

uint64_t mod_watch_file_sig(const char *path) {
    struct stat st;
    if (stat(path, &st)) return 0;
    return entry_hash("", (uint64_t)st.st_size, (uint64_t)st.st_mtim.tv_sec * 1000000000ull + (uint64_t)st.st_mtim.tv_nsec) | 1;
}

#endif

uint64_t mod_watch_hash(const char *dir, const char *entry_top, int limit) {
    uint64_t h = 0;
    int files = 0;
    hash_walk(dir, "", 0, &h, &files, entry_top, limit);
    return h;
}
