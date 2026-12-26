// elf_sym.h: every loaded copy of a library is found, its mapped build-id matches the file's (and a wrong one does not), one
// read resolves several symbols to the same addresses as dlsym, each in a loaded segment (writable only for data), and misses
// give nullptr.
// Build: g++ -std=c++20 -O1 -I gpu/vk tests/elf_sym_test.cpp -o /tmp/est && /tmp/est
#include "elf_sym.h"
#include <cassert>
#include <cstdlib>
#include <dlfcn.h>
int main() {
    auto libc = elf_loaded_copies("libc.so");
    assert(libc.size() == 1);
    const char* names[] = {"getenv", "daylight", "getenv_no_such_symbol", "getenvx"};
    const ElfFileSyms f = elf_file_syms(libc[0].path.c_str(), names, 4);
    assert(!f.build_id.empty() && elf_copy_matches(libc[0], f));
    ElfFileSyms other = f;
    other.build_id[0] ^= 1;
    assert(!elf_copy_matches(libc[0], other));   // (another file's build-id: the copy is skipped)
    assert(!elf_copy_matches(libc[0], ElfFileSyms{f.values, {}}));
    void* fn = dlsym(RTLD_DEFAULT, "getenv");
    assert(fn && elf_copy_sym(libc[0], f, 0, 4, false) == fn);
    assert(!elf_copy_sym(libc[0], f, 0, 4, true));            // (code is not in a writable segment)
    void* h = dlopen(libc[0].path.c_str(), RTLD_NOW | RTLD_NOLOAD);
    void* d = h ? dlsym(h, "daylight") : nullptr;   // (libc's own data, not copied into this program)
    assert(d && elf_copy_sym(libc[0], f, 1, 4, true) == d);
    assert(!elf_copy_sym(libc[0], f, 2, 4, false));
    assert(!elf_copy_sym(libc[0], f, 3, 4, false));
    assert(!elf_copy_sym(libc[0], f, 9, 4, false));
    assert(elf_file_syms("/no/such/file", names, 4).build_id.empty());
    assert(elf_loaded_copies("no_such_library").empty());
    puts("elf_sym_test OK");
}
