/* (claysong, Windows) The confined game's one file-open layer: every open, stat, listing, folder made, file removed or
   renamed by the game's own code (the host's C, the renderer's C++, the game side's Rust std::fs, the CRT's fopen and
   libc++'s streams under them) goes through here, and what Windows refuses the AppContainer (ERROR_ACCESS_DENIED: the
   player's folders carry no grant of the container's) is asked of the builder (game/game.h game_builder_file, the client
   game/crates/longshot-game/src/builder_connection/files.rs; the builder's side build_core::files_windows, its rules
   build_core::files_rules), which opens it as the player under the sandbox's roots and hands the handle back. Reads and
   writes on that handle are the game's own, at full speed; only the open is the builder's.

   How it is reached: hos_file_hooks_install (host/sandbox_windows.c, inside the container, once the builder's pipes are reached) puts
   these functions in the import tables of the process's modules (the exe, the renderer's DLL, the CRT's ucrtbase.dll, and
   each module loaded later: LoadLibrary* are caught too), in place of kernel32's and KernelBase's (and the
   api-ms-win-core-file-* sets'). Not kernel32, KernelBase or ntdll themselves. One table here, so a new caller anywhere in
   the game needs nothing: there is no list of call sites to keep. Each function tries Windows first: an open the
   container may make itself (the drivers' shader caches and the renderer's shader store under %LOCALAPPDATA%, which keep
   their grants; a drive with no permissions; Windows' own files) costs nothing more.

   Unconfined (HOS_SANDBOX=0, Linux) nothing here runs: hos_file_hooks_install is never called. */
#ifdef _WIN32
#if !defined(_WIN32_WINNT) || _WIN32_WINNT < 0x0A00
#undef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00   /* (CreateFile2's parameters) */
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <psapi.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "../game/game.h"     /* (game_builder_file: the builder's file service) */
#include "sandbox_win_plan.h"   /* (SBXW_PATH_MAX) */
#include "hos_file_windows.h"

/* ---- the originals ---- */
typedef HANDLE(WINAPI *CreateFileWFn)(LPCWSTR, DWORD, DWORD, LPSECURITY_ATTRIBUTES, DWORD, DWORD, HANDLE);
typedef HANDLE(WINAPI *CreateFileAFn)(LPCSTR, DWORD, DWORD, LPSECURITY_ATTRIBUTES, DWORD, DWORD, HANDLE);
typedef HANDLE(WINAPI *CreateFile2Fn)(LPCWSTR, DWORD, DWORD, DWORD, LPCREATEFILE2_EXTENDED_PARAMETERS);
typedef BOOL(WINAPI *PathSaFn)(LPCWSTR, LPSECURITY_ATTRIBUTES);
typedef BOOL(WINAPI *PathSaAFn)(LPCSTR, LPSECURITY_ATTRIBUTES);
typedef BOOL(WINAPI *PathWFn)(LPCWSTR);
typedef BOOL(WINAPI *PathAFn)(LPCSTR);
typedef BOOL(WINAPI *MoveExWFn)(LPCWSTR, LPCWSTR, DWORD);
typedef BOOL(WINAPI *MoveExAFn)(LPCSTR, LPCSTR, DWORD);
typedef BOOL(WINAPI *MoveWFn)(LPCWSTR, LPCWSTR);
typedef BOOL(WINAPI *MoveAFn)(LPCSTR, LPCSTR);
typedef DWORD(WINAPI *AttrWFn)(LPCWSTR);
typedef DWORD(WINAPI *AttrAFn)(LPCSTR);
typedef BOOL(WINAPI *AttrExWFn)(LPCWSTR, GET_FILEEX_INFO_LEVELS, LPVOID);
typedef BOOL(WINAPI *AttrExAFn)(LPCSTR, GET_FILEEX_INFO_LEVELS, LPVOID);
typedef HANDLE(WINAPI *FindExWFn)(LPCWSTR, FINDEX_INFO_LEVELS, LPVOID, FINDEX_SEARCH_OPS, LPVOID, DWORD);
typedef HANDLE(WINAPI *FindWFn)(LPCWSTR, LPWIN32_FIND_DATAW);
typedef HANDLE(WINAPI *FindAFn)(LPCSTR, LPWIN32_FIND_DATAA);
typedef BOOL(WINAPI *NextWFn)(HANDLE, LPWIN32_FIND_DATAW);
typedef BOOL(WINAPI *NextAFn)(HANDLE, LPWIN32_FIND_DATAA);
typedef BOOL(WINAPI *CloseFn)(HANDLE);
typedef HMODULE(WINAPI *LoadExWFn)(LPCWSTR, HANDLE, DWORD);
typedef HMODULE(WINAPI *LoadExAFn)(LPCSTR, HANDLE, DWORD);
typedef HMODULE(WINAPI *LoadWFn)(LPCWSTR);
typedef HMODULE(WINAPI *LoadAFn)(LPCSTR);

enum {
    F_CREATEFILEW, F_CREATEFILEA, F_CREATEFILE2, F_MKDIRW, F_MKDIRA, F_RMDIRW, F_RMDIRA, F_DELW, F_DELA, F_MOVEEXW, F_MOVEEXA,
    F_MOVEW, F_MOVEA, F_ATTRW, F_ATTRA, F_ATTREXW, F_ATTREXA, F_FINDEXW, F_FINDW, F_FINDA, F_NEXTW, F_NEXTA, F_FINDCLOSE,
    F_LOADEXW, F_LOADEXA, F_LOADW, F_LOADA, F_COUNT
};
static const char *const names[F_COUNT] = {
    "CreateFileW", "CreateFileA", "CreateFile2", "CreateDirectoryW", "CreateDirectoryA", "RemoveDirectoryW", "RemoveDirectoryA",
    "DeleteFileW", "DeleteFileA", "MoveFileExW", "MoveFileExA", "MoveFileW", "MoveFileA", "GetFileAttributesW",
    "GetFileAttributesA", "GetFileAttributesExW", "GetFileAttributesExA", "FindFirstFileExW", "FindFirstFileW", "FindFirstFileA",
    "FindNextFileW", "FindNextFileA", "FindClose", "LoadLibraryExW", "LoadLibraryExA", "LoadLibraryW", "LoadLibraryA"};
static void *orig[F_COUNT], *alt[F_COUNT], *mine[F_COUNT];   /* (KernelBase's or kernel32's; the other, which an IAT may hold) */
#define ORIG(T, i) ((T)orig[i])
/* (a test under Wine: Wine keeps no ACLs, so its native opens never fail; hos_file_test_force makes every native call here
   fail as Windows fails a container's, ERROR_ACCESS_DENIED. Nothing in the game calls it) */
static int force;
void hos_file_test_force(int on) { force = on; }
#define NATIVE(fail, call) (force ? (SetLastError(ERROR_ACCESS_DENIED), (fail)) : (call))

/* ---- asking the builder ---- */
static volatile LONG served_n, denied_n;
long hos_file_served(void) { return InterlockedCompareExchange(&served_n, 0, 0); }
long hos_file_denied(void) { return InterlockedCompareExchange(&denied_n, 0, 0); }

/* w made whole (GetFullPathNameW) in UTF-8: 1 when it is a drive's ("C:\\...") or a share's ("\\\\server\\...") path,
   given in that plain form when it came with Windows' extended-length prefix (\\?\C:\..., \\?\UNC\server\...: Rust's std
   opens, lists and reads a path past MAX_PATH so, and GetFullPathNameW leaves it as it is) (anything else is never the
   builder's: a pipe, a device, CONOUT$; what the builder's rules refuse besides, a stream or a device's name, it answers
   GAME_BUILDER_E_POLICY: ERROR_ACCESS_DENIED, as Windows had) */
static int whole_utf8(LPCWSTR w, char *out, size_t cap) {
    if (!w || !*w) return 0;
    wchar_t full[SBXW_PATH_MAX + 8];
    const DWORD k = GetFullPathNameW(w, SBXW_PATH_MAX + 8, full, NULL);
    if (!k || k >= SBXW_PATH_MAX + 8) return 0;
    const wchar_t *plain = full;
    if (!wcsncmp(full, L"\\\\?\\UNC\\", 8)) {
        full[6] = L'\\';   /* (\\?\UNC\server\share -> \\server\share) */
        plain = full + 6;
    } else if (!wcsncmp(full, L"\\\\?\\", 4) && full[4] && full[5] == L':') {
        plain = full + 4;   /* (\\?\C:\... -> C:\...) */
    }
    if (!WideCharToMultiByte(CP_UTF8, 0, plain, -1, out, (int)cap, NULL, NULL)) return 0;
    const int drive = ((out[0] | 0x20) >= 'a' && (out[0] | 0x20) <= 'z') && out[1] == ':' && out[2] == '\\';
    const int share = out[0] == '\\' && out[1] == '\\' && out[2] && out[2] != '?' && out[2] != '.' && out[2] != '\\';
    return drive || share;
}
static uint32_t le32(const uint8_t *p) { return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24; }
/* one request: the builder's result (-1 none), the Win32 error it gives in *err, the data after it in out */
static int ask(int op, const char *path, const char *path2, uint32_t access, uint32_t share, uint32_t disp, uint32_t flags,
               uint8_t *out, size_t cap, size_t *out_n, DWORD *err) {
    uint8_t back[64];
    size_t got = 0;
    int r = -1;
    *err = ERROR_ACCESS_DENIED;
    for (int tries = 0; tries < 200; tries++) {   /* (BUSY: the rate's limit, which refills; at most a second) */
        r = game_builder_file(op, access, share, disp, flags, path, path2, back, sizeof back, &got);
        if (r != GAME_BUILDER_E_BUSY) break;
        Sleep(5);
    }
    if (r >= 0 && got >= 4) {
        *err = le32(back);
        if (out && got - 4 <= cap) memcpy(out, back + 4, got - 4), *out_n = got - 4;
    }
    if (r == GAME_BUILDER_E_POLICY) *err = ERROR_ACCESS_DENIED;
    if (r == GAME_BUILDER_OK) InterlockedIncrement(&served_n);
    else if (r == GAME_BUILDER_E_POLICY) InterlockedIncrement(&denied_n);
    return r;
}
static uint64_t le64(const uint8_t *p) { return le32(p) | (uint64_t)le32(p + 4) << 32; }
/* whether a native call's failure is one the builder may answer */
static int refused(void) { return GetLastError() == ERROR_ACCESS_DENIED; }

/* ---- opening ---- */
HANDLE hos_file_open_via_builder(const char *path, DWORD access, DWORD share, DWORD disp, DWORD flags) {
    uint8_t out[16];
    size_t n = 0;
    DWORD err = 0;
    /* (the SQOS bits mean nothing for a file: Rust and the CRT may set them) */
    const int r = ask(GAME_FILE_OPEN, path, NULL, access, share, disp, flags & ~0x001f0000u, out, sizeof out, &n, &err);
    if (r != GAME_BUILDER_OK || n < 8) {
        SetLastError(r < 0 ? ERROR_ACCESS_DENIED : err);
        return INVALID_HANDLE_VALUE;
    }
    SetLastError(err);
    return (HANDLE)(uintptr_t)le64(out);
}
static HANDLE WINAPI my_CreateFileW(LPCWSTR p, DWORD access, DWORD share, LPSECURITY_ATTRIBUTES sa, DWORD disp, DWORD flags, HANDLE t) {
    HANDLE h = NATIVE(INVALID_HANDLE_VALUE, ORIG(CreateFileWFn, F_CREATEFILEW)(p, access, share, sa, disp, flags, t));
    char u[SBXW_PATH_MAX * 3];
    if (h != INVALID_HANDLE_VALUE || !refused() || !whole_utf8(p, u, sizeof u)) return h;
    h = hos_file_open_via_builder(u, access, share, disp, flags);
    if (h != INVALID_HANDLE_VALUE && sa && sa->bInheritHandle) {
        const DWORD e = GetLastError();
        SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
        SetLastError(e);
    }
    return h;
}
static wchar_t *wide_utf8(LPCSTR s) {
    if (!s) return NULL;
    const int n = MultiByteToWideChar(CP_UTF8, 0, s, -1, NULL, 0);
    wchar_t *w = n > 0 ? (wchar_t *)malloc((size_t)n * sizeof *w) : NULL;
    if (w) MultiByteToWideChar(CP_UTF8, 0, s, -1, w, n);
    return w;
}
static HANDLE WINAPI my_CreateFileA(LPCSTR p, DWORD access, DWORD share, LPSECURITY_ATTRIBUTES sa, DWORD disp, DWORD flags, HANDLE t) {
    HANDLE h = NATIVE(INVALID_HANDLE_VALUE, ORIG(CreateFileAFn, F_CREATEFILEA)(p, access, share, sa, disp, flags, t));
    if (h != INVALID_HANDLE_VALUE || !refused()) return h;
    wchar_t *w = wide_utf8(p);
    char u[SBXW_PATH_MAX * 3];
    if (w && whole_utf8(w, u, sizeof u)) h = hos_file_open_via_builder(u, access, share, disp, flags);
    else SetLastError(ERROR_ACCESS_DENIED);
    free(w);
    return h;
}
static HANDLE WINAPI my_CreateFile2(LPCWSTR p, DWORD access, DWORD share, DWORD disp, LPCREATEFILE2_EXTENDED_PARAMETERS x) {
    HANDLE h = NATIVE(INVALID_HANDLE_VALUE, ORIG(CreateFile2Fn, F_CREATEFILE2)(p, access, share, disp, x));
    char u[SBXW_PATH_MAX * 3];
    if (h != INVALID_HANDLE_VALUE || !refused() || !whole_utf8(p, u, sizeof u)) return h;
    const DWORD flags = x ? (x->dwFileAttributes & 0xffffu) | x->dwFileFlags : 0;
    return hos_file_open_via_builder(u, access, share, disp, flags);
}

/* ---- one path, no handle ---- */
static BOOL simple(int op, LPCWSTR p) {
    char u[SBXW_PATH_MAX * 3];
    DWORD err = ERROR_ACCESS_DENIED;
    size_t n = 0;
    if (!whole_utf8(p, u, sizeof u)) return SetLastError(ERROR_ACCESS_DENIED), FALSE;
    const int r = ask(op, u, NULL, 0, 0, 0, 0, NULL, 0, &n, &err);
    SetLastError(r == GAME_BUILDER_OK ? 0 : err);
    return r == GAME_BUILDER_OK;
}
static BOOL WINAPI my_DeleteFileW(LPCWSTR p) { return NATIVE(FALSE, ORIG(PathWFn, F_DELW)(p)) || (refused() && simple(GAME_FILE_DELETE, p)); }
static BOOL WINAPI my_RemoveDirectoryW(LPCWSTR p) { return NATIVE(FALSE, ORIG(PathWFn, F_RMDIRW)(p)) || (refused() && simple(GAME_FILE_RMDIR, p)); }
static BOOL WINAPI my_CreateDirectoryW(LPCWSTR p, LPSECURITY_ATTRIBUTES sa) {
    return NATIVE(FALSE, ORIG(PathSaFn, F_MKDIRW)(p, sa)) || (refused() && simple(GAME_FILE_MKDIR, p));
}
static BOOL a_simple(int op, LPCSTR p) {
    wchar_t *w = wide_utf8(p);
    const BOOL ok = w && simple(op, w);
    free(w);
    return ok;
}
static BOOL WINAPI my_DeleteFileA(LPCSTR p) { return NATIVE(FALSE, ORIG(PathAFn, F_DELA)(p)) || (refused() && a_simple(GAME_FILE_DELETE, p)); }
static BOOL WINAPI my_RemoveDirectoryA(LPCSTR p) { return NATIVE(FALSE, ORIG(PathAFn, F_RMDIRA)(p)) || (refused() && a_simple(GAME_FILE_RMDIR, p)); }
static BOOL WINAPI my_CreateDirectoryA(LPCSTR p, LPSECURITY_ATTRIBUTES sa) {
    return NATIVE(FALSE, ORIG(PathSaAFn, F_MKDIRA)(p, sa)) || (refused() && a_simple(GAME_FILE_MKDIR, p));
}

/* ---- renaming ---- */
static BOOL rename_w(LPCWSTR a, LPCWSTR b, DWORD flags) {
    char ua[SBXW_PATH_MAX * 3], ub[SBXW_PATH_MAX * 3];
    DWORD err = ERROR_ACCESS_DENIED;
    size_t n = 0;
    /* (only what MoveFileExW does within a volume: a delay to the next boot is not the builder's; COPY_ALLOWED, the CRT's
       rename(), is taken as a rename: across drives it fails as one) */
    if ((flags & ~(DWORD)(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH | MOVEFILE_COPY_ALLOWED)) || !b || !whole_utf8(a, ua, sizeof ua) ||
        !whole_utf8(b, ub, sizeof ub))
        return SetLastError(ERROR_ACCESS_DENIED), FALSE;
    const int r = ask(GAME_FILE_RENAME, ua, ub, (flags & MOVEFILE_REPLACE_EXISTING) ? 1u : 0u, 0, 0, 0, NULL, 0, &n, &err);
    SetLastError(r == GAME_BUILDER_OK ? 0 : err);
    return r == GAME_BUILDER_OK;
}
static BOOL WINAPI my_MoveFileExW(LPCWSTR a, LPCWSTR b, DWORD f) { return NATIVE(FALSE, ORIG(MoveExWFn, F_MOVEEXW)(a, b, f)) || (refused() && rename_w(a, b, f)); }
static BOOL WINAPI my_MoveFileW(LPCWSTR a, LPCWSTR b) { return NATIVE(FALSE, ORIG(MoveWFn, F_MOVEW)(a, b)) || (refused() && rename_w(a, b, 0)); }
static BOOL a_rename(LPCSTR a, LPCSTR b, DWORD f) {
    wchar_t *wa = wide_utf8(a), *wb = wide_utf8(b);
    const BOOL ok = wa && wb && rename_w(wa, wb, f);
    free(wa), free(wb);
    return ok;
}
static BOOL WINAPI my_MoveFileExA(LPCSTR a, LPCSTR b, DWORD f) { return NATIVE(FALSE, ORIG(MoveExAFn, F_MOVEEXA)(a, b, f)) || (refused() && a_rename(a, b, f)); }
static BOOL WINAPI my_MoveFileA(LPCSTR a, LPCSTR b) { return NATIVE(FALSE, ORIG(MoveAFn, F_MOVEA)(a, b)) || (refused() && a_rename(a, b, 0)); }

/* ---- what a path is ---- */
static BOOL stat_w(LPCWSTR p, WIN32_FILE_ATTRIBUTE_DATA *d) {
    char u[SBXW_PATH_MAX * 3];
    uint8_t out[40];
    size_t n = 0;
    DWORD err = ERROR_ACCESS_DENIED;
    if (!whole_utf8(p, u, sizeof u)) return SetLastError(ERROR_ACCESS_DENIED), FALSE;
    const int r = ask(GAME_FILE_STAT, u, NULL, 0, 0, 0, 0, out, sizeof out, &n, &err);
    if (r != GAME_BUILDER_OK || n < 36) return SetLastError(err ? err : ERROR_ACCESS_DENIED), FALSE;
    d->dwFileAttributes = le32(out);
    const uint64_t c = le64(out + 4), a = le64(out + 12), w = le64(out + 20), size = le64(out + 28);
    d->ftCreationTime.dwLowDateTime = (DWORD)c, d->ftCreationTime.dwHighDateTime = (DWORD)(c >> 32);
    d->ftLastAccessTime.dwLowDateTime = (DWORD)a, d->ftLastAccessTime.dwHighDateTime = (DWORD)(a >> 32);
    d->ftLastWriteTime.dwLowDateTime = (DWORD)w, d->ftLastWriteTime.dwHighDateTime = (DWORD)(w >> 32);
    d->nFileSizeLow = (DWORD)size, d->nFileSizeHigh = (DWORD)(size >> 32);
    SetLastError(0);
    return TRUE;
}
static DWORD WINAPI my_GetFileAttributesW(LPCWSTR p) {
    const DWORD a = NATIVE(INVALID_FILE_ATTRIBUTES, ORIG(AttrWFn, F_ATTRW)(p));
    WIN32_FILE_ATTRIBUTE_DATA d;
    if (a != INVALID_FILE_ATTRIBUTES || !refused()) return a;
    return stat_w(p, &d) ? d.dwFileAttributes : INVALID_FILE_ATTRIBUTES;
}
static DWORD WINAPI my_GetFileAttributesA(LPCSTR p) {
    const DWORD a = NATIVE(INVALID_FILE_ATTRIBUTES, ORIG(AttrAFn, F_ATTRA)(p));
    if (a != INVALID_FILE_ATTRIBUTES || !refused()) return a;
    wchar_t *w = wide_utf8(p);
    WIN32_FILE_ATTRIBUTE_DATA d;
    const DWORD r = w && stat_w(w, &d) ? d.dwFileAttributes : INVALID_FILE_ATTRIBUTES;
    free(w);
    return r;
}
static BOOL WINAPI my_GetFileAttributesExW(LPCWSTR p, GET_FILEEX_INFO_LEVELS lv, LPVOID out) {
    if (NATIVE(FALSE, ORIG(AttrExWFn, F_ATTREXW)(p, lv, out))) return TRUE;
    return refused() && lv == GetFileExInfoStandard && stat_w(p, (WIN32_FILE_ATTRIBUTE_DATA *)out);
}
static BOOL WINAPI my_GetFileAttributesExA(LPCSTR p, GET_FILEEX_INFO_LEVELS lv, LPVOID out) {
    if (NATIVE(FALSE, ORIG(AttrExAFn, F_ATTREXA)(p, lv, out))) return TRUE;
    if (!refused() || lv != GetFileExInfoStandard) return FALSE;
    wchar_t *w = wide_utf8(p);
    const BOOL ok = w && stat_w(w, (WIN32_FILE_ATTRIBUTE_DATA *)out);
    free(w);
    return ok;
}

/* ---- listing ----
   FindFirstFile* on a folder Windows refuses: the builder hands a handle of that folder opened to list it only, and the
   entries are read from it here (GetFileInformationByHandleEx, FileFullDirectoryInfo), matched against the pattern. The
   search handle returned is one of this table's, which FindNextFile* and FindClose know */
#define FINDS_MAX 64
#define FIND_MAGIC 0x4c534644u
typedef struct {
    uint32_t magic;
    HANDLE dir;
    char pattern[512];
    uint8_t buf[32 << 10];
    size_t at;
    int filled, done;
} Find;
static Find *finds[FINDS_MAX];
static SRWLOCK finds_lock = SRWLOCK_INIT;
static Find *find_of(HANDLE h) {
    Find *f = NULL;
    AcquireSRWLockShared(&finds_lock);
    for (int i = 0; i < FINDS_MAX && !f; i++)
        if (finds[i] && (HANDLE)finds[i] == h) f = finds[i];
    ReleaseSRWLockShared(&finds_lock);
    return f;
}
/* the next entry matching the pattern into d: 1, or 0 with ERROR_NO_MORE_FILES */
static int find_next(Find *f, WIN32_FIND_DATAW *d) {
    for (;;) {
        if (!f->filled || f->at == (size_t)-1) {
            if (f->done) return SetLastError(ERROR_NO_MORE_FILES), 0;
            const int first = !f->filled;
            if (!GetFileInformationByHandleEx(f->dir, first ? FileFullDirectoryRestartInfo : FileFullDirectoryInfo, f->buf, sizeof f->buf)) {
                f->done = 1;
                return SetLastError(ERROR_NO_MORE_FILES), 0;
            }
            f->filled = 1, f->at = 0;
        }
        const FILE_FULL_DIR_INFO *e = (const FILE_FULL_DIR_INFO *)(f->buf + f->at);
        f->at = e->NextEntryOffset ? f->at + e->NextEntryOffset : (size_t)-1;
        const size_t len = e->FileNameLength / sizeof(wchar_t);
        if (len >= MAX_PATH) continue;
        char u[MAX_PATH * 3];
        wchar_t name[MAX_PATH];
        memcpy(name, e->FileName, len * sizeof(wchar_t)), name[len] = 0;
        if (!WideCharToMultiByte(CP_UTF8, 0, name, -1, u, sizeof u, NULL, NULL) || !game_builder_file_match(f->pattern, u)) continue;
        memset(d, 0, sizeof *d);
        d->dwFileAttributes = e->FileAttributes;
        d->ftCreationTime.dwLowDateTime = (DWORD)e->CreationTime.QuadPart, d->ftCreationTime.dwHighDateTime = (DWORD)(e->CreationTime.QuadPart >> 32);
        d->ftLastAccessTime.dwLowDateTime = (DWORD)e->LastAccessTime.QuadPart, d->ftLastAccessTime.dwHighDateTime = (DWORD)(e->LastAccessTime.QuadPart >> 32);
        d->ftLastWriteTime.dwLowDateTime = (DWORD)e->LastWriteTime.QuadPart, d->ftLastWriteTime.dwHighDateTime = (DWORD)(e->LastWriteTime.QuadPart >> 32);
        d->nFileSizeLow = (DWORD)e->EndOfFile.QuadPart, d->nFileSizeHigh = (DWORD)(e->EndOfFile.QuadPart >> 32);
        if (e->FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) d->dwReserved0 = e->EaSize;   /* (the tag, as FindFirstFile gives it) */
        memcpy(d->cFileName, name, (len + 1) * sizeof(wchar_t));
        return 1;
    }
}
static void find_free(Find *f) {
    AcquireSRWLockExclusive(&finds_lock);
    for (int i = 0; i < FINDS_MAX; i++)
        if (finds[i] == f) finds[i] = NULL;
    ReleaseSRWLockExclusive(&finds_lock);
    CloseHandle(f->dir);
    f->magic = 0;
    free(f);
}
static HANDLE find_first_via_builder(LPCWSTR spec, WIN32_FIND_DATAW *d) {
    char u[SBXW_PATH_MAX * 3];
    wchar_t full[SBXW_PATH_MAX + 8];
    const DWORD k = GetFullPathNameW(spec, SBXW_PATH_MAX + 8, full, NULL);
    if (!k || k >= SBXW_PATH_MAX + 8) return SetLastError(ERROR_ACCESS_DENIED), INVALID_HANDLE_VALUE;
    wchar_t *slash = wcsrchr(full, L'\\');
    if (!slash) return SetLastError(ERROR_ACCESS_DENIED), INVALID_HANDLE_VALUE;
    char pattern[512];
    if (!WideCharToMultiByte(CP_UTF8, 0, slash + 1, -1, pattern, sizeof pattern, NULL, NULL) || !*pattern)
        return SetLastError(ERROR_ACCESS_DENIED), INVALID_HANDLE_VALUE;
    if (slash > full && slash[-1] == L':') slash[1] = 0;   /* ("C:\*": the drive's root) */
    else *slash = 0;
    if (!whole_utf8(full, u, sizeof u)) return SetLastError(ERROR_ACCESS_DENIED), INVALID_HANDLE_VALUE;
    uint8_t out[16];
    size_t n = 0;
    DWORD err = 0;
    const int r = ask(GAME_FILE_LIST, u, NULL, 0, 0, 0, 0, out, sizeof out, &n, &err);
    if (r != GAME_BUILDER_OK || n < 8) return SetLastError(err ? err : ERROR_ACCESS_DENIED), INVALID_HANDLE_VALUE;
    Find *f = (Find *)calloc(1, sizeof *f);
    HANDLE dir = (HANDLE)(uintptr_t)le64(out);
    if (!f) return CloseHandle(dir), SetLastError(ERROR_NOT_ENOUGH_MEMORY), INVALID_HANDLE_VALUE;
    f->magic = FIND_MAGIC, f->dir = dir;
    snprintf(f->pattern, sizeof f->pattern, "%s", strcmp(pattern, "*.*") ? pattern : "*");
    int slot = -1;
    AcquireSRWLockExclusive(&finds_lock);
    for (int i = 0; i < FINDS_MAX && slot < 0; i++)
        if (!finds[i]) finds[i] = f, slot = i;
    ReleaseSRWLockExclusive(&finds_lock);
    if (slot < 0) return CloseHandle(dir), free(f), SetLastError(ERROR_NO_MORE_SEARCH_HANDLES), INVALID_HANDLE_VALUE;
    if (!find_next(f, d)) {
        find_free(f);
        return SetLastError(ERROR_FILE_NOT_FOUND), INVALID_HANDLE_VALUE;
    }
    return (HANDLE)f;
}
static HANDLE WINAPI my_FindFirstFileExW(LPCWSTR p, FINDEX_INFO_LEVELS lv, LPVOID data, FINDEX_SEARCH_OPS op, LPVOID filter, DWORD fl) {
    HANDLE h = NATIVE(INVALID_HANDLE_VALUE, ORIG(FindExWFn, F_FINDEXW)(p, lv, data, op, filter, fl));
    if (h != INVALID_HANDLE_VALUE || !refused()) return h;
    return find_first_via_builder(p, (WIN32_FIND_DATAW *)data);
}
static HANDLE WINAPI my_FindFirstFileW(LPCWSTR p, LPWIN32_FIND_DATAW d) {
    HANDLE h = NATIVE(INVALID_HANDLE_VALUE, ORIG(FindWFn, F_FINDW)(p, d));
    if (h != INVALID_HANDLE_VALUE || !refused()) return h;
    return find_first_via_builder(p, d);
}
static void narrow_find(const WIN32_FIND_DATAW *w, WIN32_FIND_DATAA *a) {
    memset(a, 0, sizeof *a);
    a->dwFileAttributes = w->dwFileAttributes, a->ftCreationTime = w->ftCreationTime, a->ftLastAccessTime = w->ftLastAccessTime;
    a->ftLastWriteTime = w->ftLastWriteTime, a->nFileSizeHigh = w->nFileSizeHigh, a->nFileSizeLow = w->nFileSizeLow;
    a->dwReserved0 = w->dwReserved0;
    WideCharToMultiByte(CP_UTF8, 0, w->cFileName, -1, a->cFileName, sizeof a->cFileName, NULL, NULL);
}
static HANDLE WINAPI my_FindFirstFileA(LPCSTR p, LPWIN32_FIND_DATAA d) {
    HANDLE h = NATIVE(INVALID_HANDLE_VALUE, ORIG(FindAFn, F_FINDA)(p, d));
    if (h != INVALID_HANDLE_VALUE || !refused()) return h;
    wchar_t *w = wide_utf8(p);
    WIN32_FIND_DATAW dw;
    h = w ? find_first_via_builder(w, &dw) : INVALID_HANDLE_VALUE;
    free(w);
    if (h != INVALID_HANDLE_VALUE) narrow_find(&dw, d);
    return h;
}
static BOOL WINAPI my_FindNextFileW(HANDLE h, LPWIN32_FIND_DATAW d) {
    Find *f = find_of(h);
    return f ? find_next(f, d) : ORIG(NextWFn, F_NEXTW)(h, d);
}
static BOOL WINAPI my_FindNextFileA(HANDLE h, LPWIN32_FIND_DATAA d) {
    Find *f = find_of(h);
    if (!f) return ORIG(NextAFn, F_NEXTA)(h, d);
    WIN32_FIND_DATAW w;
    if (!find_next(f, &w)) return FALSE;
    narrow_find(&w, d);
    return TRUE;
}
static BOOL WINAPI my_FindClose(HANDLE h) {
    Find *f = find_of(h);
    if (!f) return ORIG(CloseFn, F_FINDCLOSE)(h);
    find_free(f);
    return TRUE;
}

/* ---- the import tables ---- */
static SRWLOCK patch_lock = SRWLOCK_INIT;
static HMODULE patched[256];
static int npatched, installed;
static int is_patched(HMODULE m) {
    for (int i = 0; i < npatched; i++)
        if (patched[i] == m) return 1;
    return 0;
}
/* whether an import's DLL is one whose file functions are these: kernel32, KernelBase, the api-ms-win-core sets */
static int file_dll(const char *name) {
    return !_strnicmp(name, "kernel32", 8) || !_strnicmp(name, "kernelbase", 10) || !_strnicmp(name, "api-ms-win-core-file", 20) ||
           !_strnicmp(name, "api-ms-win-core-libraryloader", 29);
}
static int skipped_module(HMODULE m) {
    return m == GetModuleHandleW(L"kernel32.dll") || m == GetModuleHandleW(L"kernelbase.dll") || m == GetModuleHandleW(L"ntdll.dll");
}
int hos_file_patch_module(void *module) {
    HMODULE m = (HMODULE)module;
    uint8_t *base = (uint8_t *)m;
    const IMAGE_DOS_HEADER *dos = (const IMAGE_DOS_HEADER *)base;
    if (!m || dos->e_magic != IMAGE_DOS_SIGNATURE) return 0;
    const IMAGE_NT_HEADERS *nt = (const IMAGE_NT_HEADERS *)(base + dos->e_lfanew);
    if (nt->Signature != IMAGE_NT_SIGNATURE) return 0;
    const IMAGE_DATA_DIRECTORY *dd = &nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
    if (!dd->VirtualAddress || !dd->Size) return 0;
    int changed = 0;
    for (const IMAGE_IMPORT_DESCRIPTOR *imp = (const IMAGE_IMPORT_DESCRIPTOR *)(base + dd->VirtualAddress); imp->Name; imp++) {
        if (!file_dll((const char *)(base + imp->Name)) || !imp->FirstThunk) continue;
        IMAGE_THUNK_DATA *iat = (IMAGE_THUNK_DATA *)(base + imp->FirstThunk);
        const IMAGE_THUNK_DATA *names_t = imp->OriginalFirstThunk ? (const IMAGE_THUNK_DATA *)(base + imp->OriginalFirstThunk) : NULL;
        for (size_t i = 0; iat[i].u1.Function; i++) {
            void *now = (void *)(uintptr_t)iat[i].u1.Function;
            int which = -1;
            if (names_t && !IMAGE_SNAP_BY_ORDINAL(names_t[i].u1.Ordinal)) {
                const IMAGE_IMPORT_BY_NAME *by = (const IMAGE_IMPORT_BY_NAME *)(base + names_t[i].u1.AddressOfData);
                for (int k = 0; k < F_COUNT && which < 0; k++)
                    if (!strcmp((const char *)by->Name, names[k])) which = k;
            } else {
                for (int k = 0; k < F_COUNT && which < 0; k++)
                    if (now == orig[k] || (alt[k] && now == alt[k])) which = k;
            }
            /* (only an entry that still points at Windows' own: another program's hook there is left as it is) */
            if (which < 0 || !orig[which] || (now != orig[which] && now != alt[which])) continue;
            DWORD old = 0;
            if (!VirtualProtect(&iat[i].u1.Function, sizeof iat[i].u1.Function, PAGE_READWRITE, &old)) continue;
            InterlockedExchangePointer((PVOID *)&iat[i].u1.Function, mine[which]);
            VirtualProtect(&iat[i].u1.Function, sizeof iat[i].u1.Function, old, &old);
            changed++;
        }
    }
    return changed;
}
/* every module loaded and not patched yet, patched */
static void patch_all(void) {
    HMODULE mods[512];
    DWORD need = 0;
    if (!K32EnumProcessModules(GetCurrentProcess(), mods, sizeof mods, &need)) return;
    const DWORD n = need / sizeof *mods < 512 ? need / sizeof *mods : 512;
    AcquireSRWLockExclusive(&patch_lock);
    for (DWORD i = 0; i < n; i++) {
        if (is_patched(mods[i]) || skipped_module(mods[i])) continue;
        hos_file_patch_module(mods[i]);
        if (npatched < (int)(sizeof patched / sizeof *patched)) patched[npatched++] = mods[i];
    }
    ReleaseSRWLockExclusive(&patch_lock);
}
static HMODULE WINAPI my_LoadLibraryExW(LPCWSTR p, HANDLE f, DWORD fl) {
    HMODULE m = ORIG(LoadExWFn, F_LOADEXW)(p, f, fl);
    if (m && !(fl & (LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE | LOAD_LIBRARY_AS_IMAGE_RESOURCE))) {
        const DWORD e = GetLastError();
        patch_all();
        SetLastError(e);
    }
    return m;
}
static HMODULE WINAPI my_LoadLibraryExA(LPCSTR p, HANDLE f, DWORD fl) {
    HMODULE m = ORIG(LoadExAFn, F_LOADEXA)(p, f, fl);
    if (m && !(fl & (LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE | LOAD_LIBRARY_AS_IMAGE_RESOURCE))) {
        const DWORD e = GetLastError();
        patch_all();
        SetLastError(e);
    }
    return m;
}
static HMODULE WINAPI my_LoadLibraryW(LPCWSTR p) {
    HMODULE m = ORIG(LoadWFn, F_LOADW)(p);
    const DWORD e = GetLastError();
    if (m) patch_all();
    SetLastError(e);
    return m;
}
static HMODULE WINAPI my_LoadLibraryA(LPCSTR p) {
    HMODULE m = ORIG(LoadAFn, F_LOADA)(p);
    const DWORD e = GetLastError();
    if (m) patch_all();
    SetLastError(e);
    return m;
}

int hos_file_hooks_install(void) {
    if (installed) return installed;
    HMODULE kb = GetModuleHandleW(L"kernelbase.dll"), k32 = GetModuleHandleW(L"kernel32.dll");
    void *const fns[F_COUNT] = {
        (void *)my_CreateFileW, (void *)my_CreateFileA, (void *)my_CreateFile2, (void *)my_CreateDirectoryW,
        (void *)my_CreateDirectoryA, (void *)my_RemoveDirectoryW, (void *)my_RemoveDirectoryA, (void *)my_DeleteFileW,
        (void *)my_DeleteFileA, (void *)my_MoveFileExW, (void *)my_MoveFileExA, (void *)my_MoveFileW, (void *)my_MoveFileA,
        (void *)my_GetFileAttributesW, (void *)my_GetFileAttributesA, (void *)my_GetFileAttributesExW,
        (void *)my_GetFileAttributesExA, (void *)my_FindFirstFileExW, (void *)my_FindFirstFileW, (void *)my_FindFirstFileA,
        (void *)my_FindNextFileW, (void *)my_FindNextFileA, (void *)my_FindClose, (void *)my_LoadLibraryExW,
        (void *)my_LoadLibraryExA, (void *)my_LoadLibraryW, (void *)my_LoadLibraryA};
    for (int i = 0; i < F_COUNT; i++) {
        void *b = kb ? (void *)GetProcAddress(kb, names[i]) : NULL, *k = k32 ? (void *)GetProcAddress(k32, names[i]) : NULL;
        orig[i] = b ? b : k, alt[i] = b && k != b ? k : NULL, mine[i] = fns[i];
        if (!orig[i]) return 0;   /* (a Windows without one of them: nothing patched, the game reads what its grants give) */
    }
    installed = 1;
    patch_all();
    return 1;
}
#else
typedef int hos_file_windows_unused;   /* (Linux: Landlock decides in place, host/sandbox_linux.c) */
#endif
