// (RX_VK_TRACE_MARKERS=1, diag, Android) Named CPU slices on the renderer's hot paths for Perfetto and systrace (atrace_apps):
// ATrace_beginSection / ATrace_endSection (NDK android/trace.h, API 23), a section only while a trace is being taken
// (ATrace_isEnabled). libandroid.so's functions are looked up at the first use: the renderer does not linking it.
//   RX_ATRACE("name");   a section to the end of the enclosing block (a string literal: the name is not copied)
// Off (unset, the default): one test of a function-local static a scope. Every other platform: nothing.
#pragma once
#ifdef __ANDROID__
#include <dlfcn.h>
#include "compat/claysong_env.h"   // (env_on: the switches' one rule)

namespace mkwvk::atrace {
struct Fns {
    bool (*enabled)();
    void (*begin)(const char*);
    void (*end)();
};
inline const Fns* fns() {
    static const Fns* const f = []() -> const Fns* {
        if (!env_on("RX_VK_TRACE_MARKERS")) return nullptr;
        void* h = dlopen("libandroid.so", RTLD_NOW | RTLD_NOLOAD);
        if (!h) h = dlopen("libandroid.so", RTLD_NOW);
        if (!h) return nullptr;
        static Fns s{reinterpret_cast<bool (*)()>(dlsym(h, "ATrace_isEnabled")),
                     reinterpret_cast<void (*)(const char*)>(dlsym(h, "ATrace_beginSection")),
                     reinterpret_cast<void (*)()>(dlsym(h, "ATrace_endSection"))};
        return s.enabled && s.begin && s.end ? &s : nullptr;
    }();
    return f;
}
struct Scope {
    const Fns* f;
    explicit Scope(const char* name) : f(fns()) {
        if (__builtin_expect(f != nullptr, 0)) {
            if (f->enabled()) f->begin(name);
            else f = nullptr;
        }
    }
    ~Scope() {
        if (f) f->end();
    }
    Scope(const Scope&) = delete;
    Scope& operator=(const Scope&) = delete;
};
} // namespace mkwvk::atrace

#define RX_ATRACE_CAT2(a, b) a##b
#define RX_ATRACE_CAT(a, b) RX_ATRACE_CAT2(a, b)
#define RX_ATRACE(name) const ::mkwvk::atrace::Scope RX_ATRACE_CAT(rx_atrace_, __LINE__)(name)
#else
#define RX_ATRACE(name) do {} while (0)
#endif
