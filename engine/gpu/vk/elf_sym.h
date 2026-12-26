// Exported symbols of EVERY loaded copy of a library whose path contains `lib`, found WITHOUT dlopen/dlsym: walks
// dl_iterate_phdr and reads the library's .dynsym from its file. Needed for the Turnip driver on Android: adrenotools loads it
// in a private linker namespace (behind the system libvulkan it returns), where neither dlsym(handle) nor RTLD_DEFAULT see it,
// and the game process can hold two copies (the cache-key query's and the game's: Wave_304_c9, smaps).
// The file is read once for all the symbols wanted (elf_file_syms); a copy is trusted only when its mapped GNU build-id equals
// the file's (elf_copy_matches: the file on disk may not be the one that was loaded), and each address is checked to lie inside
// one of that copy's PT_LOAD segments (a writable one when `writable`), else nullptr.
// Slow (reads the file): call once and keep the pointers. tests/elf_sym_test.cpp
#pragma once
#if defined(__linux__)
#include <cstdio>
#include <cstring>
#include <elf.h>
#include <link.h>
#include <string>
#include <vector>

struct ElfCopy {
    std::string path;
    uintptr_t base = 0;
    std::vector<ElfW(Phdr)> loads;   // (the copy's PT_LOAD segments)
    std::vector<ElfW(Phdr)> notes;   // (its PT_NOTE segments: the build-id)
};

inline std::vector<ElfCopy> elf_loaded_copies(const char* lib) {
    std::vector<ElfCopy> v;
    std::pair<const char*, std::vector<ElfCopy>*> arg{lib, &v};
    dl_iterate_phdr([](dl_phdr_info* i, size_t, void* p) {
        auto* a = static_cast<std::pair<const char*, std::vector<ElfCopy>*>*>(p);
        if (!i->dlpi_name || !strstr(i->dlpi_name, a->first)) return 0;
        ElfCopy c{i->dlpi_name, (uintptr_t)i->dlpi_addr, {}, {}};
        for (int k = 0; k < i->dlpi_phnum; k++) {
            if (i->dlpi_phdr[k].p_type == PT_LOAD) c.loads.push_back(i->dlpi_phdr[k]);
            if (i->dlpi_phdr[k].p_type == PT_NOTE) c.notes.push_back(i->dlpi_phdr[k]);
        }
        a->second->push_back(c);
        return 0;
    }, &arg);
    return v;
}

/// The NT_GNU_BUILD_ID descriptor in a PT_NOTE segment's bytes (`align`: the segment's p_align, 4 or 8), or empty.
inline std::vector<unsigned char> elf_note_build_id(const unsigned char* p, size_t n, size_t align) {
    const size_t a = align >= 8 ? 8 : 4;
    const auto up = [a](size_t x) { return (x + a - 1) & ~(a - 1); };
    for (size_t at = 0; at + sizeof(Elf64_Nhdr) <= n;) {
        Elf64_Nhdr h;
        memcpy(&h, p + at, sizeof h);
        const size_t name = at + sizeof h, desc = name + up(h.n_namesz);
        if (desc > n || h.n_descsz > n - desc) break;
        if (h.n_type == NT_GNU_BUILD_ID && h.n_namesz == 4 && !memcmp(p + name, "GNU", 4))
            return {p + desc, p + desc + h.n_descsz};
        at = desc + up(h.n_descsz);
    }
    return {};
}

struct ElfFileSyms {
    std::vector<uint64_t> values;          // (st_value of each name asked, 0 when missing)
    std::vector<unsigned char> build_id;   // (empty: none, or the file was unreadable)
};

/// One read of the file: st_value of each of `names` in its .dynsym (defined symbols only), and its build-id.
inline ElfFileSyms elf_file_syms(const char* path, const char* const* names, size_t n) {
    ElfFileSyms r;
    r.values.assign(n, 0);
    FILE* fp = fopen(path, "rb");
    if (!fp) return r;
    std::vector<unsigned char> b;
    unsigned char chunk[65536];
    for (size_t k; (k = fread(chunk, 1, sizeof chunk, fp)) > 0;) b.insert(b.end(), chunk, chunk + k);
    fclose(fp);
    if (b.size() < sizeof(Elf64_Ehdr) || memcmp(b.data(), ELFMAG, SELFMAG) || b[EI_CLASS] != ELFCLASS64) return r;
    const auto* eh = reinterpret_cast<const Elf64_Ehdr*>(b.data());
    if (eh->e_phoff + (size_t)eh->e_phnum * sizeof(Elf64_Phdr) <= b.size()) {
        const auto* ph = reinterpret_cast<const Elf64_Phdr*>(b.data() + eh->e_phoff);
        for (int k = 0; k < eh->e_phnum && r.build_id.empty(); k++)
            if (ph[k].p_type == PT_NOTE && ph[k].p_offset + ph[k].p_filesz <= b.size())
                r.build_id = elf_note_build_id(b.data() + ph[k].p_offset, ph[k].p_filesz, ph[k].p_align);
    }
    if (eh->e_shoff + (size_t)eh->e_shnum * sizeof(Elf64_Shdr) > b.size()) return r;
    const auto* sh = reinterpret_cast<const Elf64_Shdr*>(b.data() + eh->e_shoff);
    for (int s = 0; s < eh->e_shnum; s++) {
        if (sh[s].sh_type != SHT_DYNSYM || sh[s].sh_link >= eh->e_shnum) continue;
        const Elf64_Shdr& st = sh[sh[s].sh_link];
        if (sh[s].sh_offset + sh[s].sh_size > b.size() || st.sh_offset + st.sh_size > b.size()) return r;
        const auto* syms = reinterpret_cast<const Elf64_Sym*>(b.data() + sh[s].sh_offset);
        const char* str = reinterpret_cast<const char*>(b.data() + st.sh_offset);
        for (size_t k = 0; k < sh[s].sh_size / sizeof(Elf64_Sym); k++) {
            if (syms[k].st_shndx == SHN_UNDEF || syms[k].st_name >= st.sh_size) continue;
            for (size_t i = 0; i < n; i++)
                if (!r.values[i] && !strncmp(str + syms[k].st_name, names[i], st.sh_size - syms[k].st_name))
                    r.values[i] = syms[k].st_value;
        }
    }
    return r;
}

/// The copy's mapped build-id equals the file's (both present). Notes are read only inside the copy's loaded segments.
inline bool elf_copy_matches(const ElfCopy& c, const ElfFileSyms& f) {
    if (f.build_id.empty()) return false;
    for (const auto& nt : c.notes)
        for (const auto& ph : c.loads)
            if (nt.p_vaddr >= ph.p_vaddr && nt.p_vaddr + nt.p_memsz <= ph.p_vaddr + ph.p_filesz) {
                if (elf_note_build_id(reinterpret_cast<const unsigned char*>(c.base + nt.p_vaddr), nt.p_memsz, nt.p_align) ==
                    f.build_id)
                    return true;
                break;
            }
    return false;
}

/// Symbol `i` of `f` in copy `c`: its address when it lies inside one of the copy's loaded segments (writable ones if asked),
/// else nullptr. Check elf_copy_matches(c, f) first.
inline void* elf_copy_sym(const ElfCopy& c, const ElfFileSyms& f, size_t i, size_t size, bool writable) {
    const uint64_t v = i < f.values.size() ? f.values[i] : 0;
    if (!v) return nullptr;
    for (const auto& ph : c.loads)
        if (v >= ph.p_vaddr && v + size <= ph.p_vaddr + ph.p_memsz && (!writable || (ph.p_flags & PF_W)))
            return reinterpret_cast<void*>(c.base + v);
    return nullptr;
}
#endif
