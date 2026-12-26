/* tests/test_game_module.py's harness: host/game_module.c as it is (the real hos.h, host/posix's windows.h), with
   LoadLibraryA and GetProcAddress over dlopen as host/posix/win32_posix.c gives them, run on fake game modules.

   game_module_test <module path or "-"> <expect: ok, or a piece of the refusal's sentence> */
#include "hos.h"
#include "game_host.h"
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <windows.h>

static char load_error[512];
HMODULE LoadLibraryA(LPCSTR name) {
    HMODULE m = dlopen(name, RTLD_NOW | RTLD_LOCAL);
    const char *why = m ? "" : dlerror();
    snprintf(load_error, sizeof load_error, "%s", why ? why : "");
    return m;
}
FARPROC GetProcAddress(HMODULE m, LPCSTR name) { return (FARPROC)dlsym(m, name); }
DWORD GetModuleFileNameA(HMODULE m, LPSTR out, DWORD cap) {
    (void)m;
    const ssize_t n = readlink("/proc/self/exe", out, cap ? cap - 1 : 0);
    if (n <= 0) return 0;
    out[n] = 0;
    return (DWORD)n;
}
const char *hos_load_error(void) { return load_error; }

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    if (strcmp(argv[1], "-")) setenv("CLAYSONG_GAME_MODULE", argv[1], 1);
    char why[1024] = "";
    const int ok = hos_game_module_load(why, sizeof why);
    if (strcmp(argv[2], "ok")) {
        if (ok || !strstr(why, argv[2])) {
            printf("FAIL: %s: expected a refusal saying \"%s\", got %s \"%s\"\n", argv[1], argv[2], ok ? "a load" : "", why);
            return 1;
        }
        printf("refused: %s\n", why);
        return 0;
    }
    if (!ok) {
        printf("FAIL: %s did not load: %s\n", argv[1], why);
        return 1;
    }
    /* (the fake's constants and calls, through the runtime's names) */
    const A64Image *im = hos_game_image();
    Ctx c = {0};
    hos_game_icall(&c, 0x80001000);
    hos_site_callee_set(0x80005678);
    const uint64_t *at = NULL;
    const char *const *names = hos_locations_resolved(&at);
    const int good = hos_image_base == 0x80000000ULL && hos_image_end == 0x80100000ULL && hos_program_id == 0x0100ULL &&
                     !strcmp(hos_main_build_id, "fakebuild") && hos_main_base == 0x80004000ULL && im->module_count == 1 &&
                     hos_game_lookup(0x80001000) != NULL && hos_game_lookup(0x1234) == NULL && c.x[0] == 42 &&
                     hos_site_callee_get() == 0x80005678 && names && !strcmp(names[0], "a.place") && at[0] == 0x80002000 &&
                     A64_DIRTY != NULL && A64_GPU_PAGES != NULL && hos_game_module_apart();
    if (!good) {
        printf("FAIL: %s loaded, but the runtime's view of it is wrong\n", argv[1]);
        return 1;
    }
    A64_DIRTY[3] = 1;   /* (the module's own marks, written through the runtime's pointer) */
    typedef int (*Marked)(void);
    const Marked marked = (Marked)dlsym(dlopen(hos_game_module_path(), RTLD_NOW | RTLD_NOLOAD), "fake_page_marked");
    if (!marked || !marked()) {
        printf("FAIL: a mark the runtime set is not the module's\n");
        return 1;
    }
    printf("loaded: %s\n", argv[1]);
    return 0;
}
