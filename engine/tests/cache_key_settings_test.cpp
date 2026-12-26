// gpu/vk/cache_key_canon.h: the program cache's key holds only the run's settings that change the translation
// (kRenderSettings), never the rest of CLAYSONG_SET: a cheat or the field of view leaves the key as it was, a render
// setting moves it. tests/test_cache_key_settings.py builds and runs it.
#include "../gpu/vk/cache_key_canon.h"

#include <cstdio>
#include <cstdlib>
#include <string>

static int failed = 0;
static void check(bool ok, const char* what) {
    if (!ok) {
        failed++;
        printf("FAIL: %s\n", what);
    }
}

static uint64_t key() {
    uint64_t h = 0xCBF29CE484222325ull;
    mkwvk::cache_key_canon::hash_resolved_switches([&h](const void* d, size_t n) {
        for (size_t i = 0; i < n; i++) h = (h ^ ((const uint8_t*)d)[i]) * 1099511628211ull;
    });
    return h;
}

static uint64_t key_with(const std::string& set) {
    setenv("CLAYSONG_SET", set.c_str(), 1);
    return key();
}

int main() {
    unsetenv("LONGSHOT_SET");
    for (const auto& r : mkwvk::cache_key_canon::kRenderSettings) unsetenv(r.sw);
    // (the app's run settings, as EngineConfigWriter writes them)
    const std::string base =
        "system/graphics:resolution=1,system/graphics:ultrawide=1,system/renderer-settings:mesh_global_attrs=0,"
        "system/graphics:dlss=6,system/graphics:memory_budget=1,system/grass:grass_distance=4,system/fov:field_of_view=80,"
        "system/graphics:sharpness=40,system/hdr:hdr=0,system/hdr:hdr_tone_mapper=0";
    const uint64_t k0 = key_with(base);

    check(key_with(base + ",system/cheats:heart_protection=1") == k0, "heart protection moved the key");
    check(key_with(base + ",system/cheats:debug_tools=1,system/cheats:heart_protection=1") == k0, "cheats moved the key");
    std::string fov = base;
    fov.replace(fov.find("field_of_view=80"), 16, "field_of_view=100");
    check(key_with(fov) == k0, "the field of view moved the key");
    check(key_with(base + ",system/graphics:resolution=2,system/grass:grass_distance=0") == k0,
          "resolution or grass moved the key");

    std::string attrs = base;
    attrs.replace(attrs.find("mesh_global_attrs=0"), 19, "mesh_global_attrs=2");
    check(key_with(attrs) != k0, "mesh_global_attrs (the compute fallback's layout) left the key");
    const uint64_t fadd = key_with(base + ",system/renderer-settings:native_float_add=1");
    check(fadd != k0, "native_float_add (OpAtomicFAddEXT or the CAS loop) left the key");
    check(key_with(base + ",system/developer:robust_buffers=1") != k0, "robust_buffers left the key");

    // (LONGSHOT_SET when CLAYSONG_SET is empty, as run_set.rs reads it)
    setenv("CLAYSONG_SET", "", 1);
    setenv("LONGSHOT_SET", (base + ",system/renderer-settings:native_float_add=1").c_str(), 1);
    check(key() == fadd, "LONGSHOT_SET is not read as CLAYSONG_SET");
    unsetenv("LONGSHOT_SET");

    // (a switch sets its setting; the run's entry is over it)
    setenv("RX_VK_TASK_CAP", "16", 1);
    check(key_with(base) != k0, "RX_VK_TASK_CAP (task_mesh_cap's switch) left the key");
    check(key_with(base + ",system/renderer-settings:task_mesh_cap=16") ==
              key_with(base + ",system/renderer-settings:task_mesh_cap=16,system/cheats:heart_protection=1"),
          "a cheat moved the key with a render setting set");
    unsetenv("RX_VK_TASK_CAP");

    // (an escaped comma stays in its value; the entry after it is read)
    check(key_with(base + ",system/ui:name=a\\,b") == k0, "an escaped comma moved the key");
    check(key_with(base + ",system/ui:name=a\\,b,system/renderer-settings:gather_offset=2") != k0,
          "the entry after an escaped comma was not read");

    if (failed) return 1;
    printf("ok: cheats, field of view, resolution and grass leave the key; render settings move it\n");
    return 0;
}
