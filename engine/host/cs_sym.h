/* cs_sym(name): a symbol of the game library (libclaysong.so) or the renderer (libclaysong_vk.so), whichever has it.
   dlsym(RTLD_DEFAULT) alone finds nothing on Android, where both are dlopen'd RTLD_LOCAL in the app's namespace (2026-12-11:
   HOS_FILE_BACKED_PAGES reported "no hos_posix_guest_spilled" with the symbol exported). Elsewhere it is RTLD_DEFAULT. */
#ifndef CS_SYM_H
#define CS_SYM_H
#ifndef _WIN32
#include <dlfcn.h>
#include <stddef.h>
#include <string.h>
#ifdef __ANDROID__
#include <link.h>
/* (a loaded library's full path by its file name: neither library has a SONAME and the game library is dlopen'd by its
   full path, so dlopen("libclaysong.so", RTLD_NOLOAD) matched nothing on the test phone, 2026-12-11) */
struct cs_sym_find { const char *base; char path[512]; };
static inline int cs_sym_each(struct dl_phdr_info *info, size_t size, void *data) {
    (void)size;
    struct cs_sym_find *f = (struct cs_sym_find *)data;
    const char *n = info->dlpi_name;
    if (!n || !*n) return 0;
    const char *slash = strrchr(n, '/');
    if (strcmp(slash ? slash + 1 : n, f->base) != 0) return 0;
    strncpy(f->path, n, sizeof f->path - 1);
    f->path[sizeof f->path - 1] = 0;
    return 1;
}
static inline void *cs_sym_open(const char *base) {
    struct cs_sym_find f;
    f.base = base;
    f.path[0] = 0;
    dl_iterate_phdr(cs_sym_each, &f);
    return f.path[0] ? dlopen(f.path, RTLD_NOW | RTLD_NOLOAD) : NULL;
}
#endif
/* The other library's lookup, set at the handshake (host: its own table, then the renderer's module handle; renderer: the
   host's host_symbol, MkwVkHost version 91). One weak definition per library */
#ifdef __cplusplus
extern "C" {
#endif
__attribute__((weak)) void *(*cs_sym_hook)(const char *name);
#ifdef __cplusplus
}
#endif
static inline void *cs_sym(const char *name) {
    if (cs_sym_hook) {
        void *h = cs_sym_hook(name);
        if (h) return h;
    }
    void *p = dlsym(RTLD_DEFAULT, name);
#ifdef __ANDROID__
    if (!p) {
        static void *libs[3];
        static int looked;
        if (looked < 2) {   /* (twice at most: the other library may load after the first lookup) */
            Dl_info self;
            if (dladdr((const void *)&cs_sym, &self) && self.dli_fname) libs[0] = dlopen(self.dli_fname, RTLD_NOW | RTLD_NOLOAD);
            libs[1] = cs_sym_open("libclaysong.so");
            libs[2] = cs_sym_open("libclaysong_vk.so");
            looked++;
        }
        for (size_t i = 0; i < 3 && !p; i++)
            if (libs[i]) p = dlsym(libs[i], name);
    }
#endif
    return p;
}
#endif
#endif
