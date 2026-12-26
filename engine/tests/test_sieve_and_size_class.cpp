// Unit tests for SIEVE texture eviction (gpu/vk/sieve_evict.h) and size-class VRAM pools (gpu/vk/vram_size_class.h).
#include "../gpu/vk/sieve_evict.h"
#include "../gpu/vk/vram_size_class.h"

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <vector>

#define CHECK(x) do { if (!(x)) { std::printf("FAIL line %d: %s\n", __LINE__, #x); std::exit(1); } } while (0)

int main() {
    // ---- SIEVE eviction tests ----
    {
        uint8_t v = 0;
        uint64_t last = 0;
        // First upload on frame 10: remains unvisited (one-hit wonder)
        sieve_evict::touch(v, last, 10);
        CHECK(v == 0 && last == 10);
        // Same-frame reuse: still unvisited
        sieve_evict::touch(v, last, 10);
        CHECK(v == 0 && last == 10);
        // Cross-frame reuse on frame 12: promoted to visited = 1
        sieve_evict::touch(v, last, 12);
        CHECK(v == 1 && last == 12);
        // Surviving an eviction pass decays visited back to 0 (second chance)
        sieve_evict::decay_survivor(v, false);
        CHECK(v == 0);
    }
    {
        // Unvisited recent one-hitter (frame 90) must be evicted BEFORE a revisited hot texture (frame 50)
        struct Item { int id; uint8_t v; uint64_t last; };
        std::vector<Item> items = {
            {1, 1, 50},  // hot working-set texture
            {2, 0, 90},  // recent one-hit streaming texture
            {3, 0, 40},  // older one-hit texture
            {4, 1, 80},  // hot recent texture
        };
        std::sort(items.begin(), items.end(), [](const Item& a, const Item& b) {
            return sieve_evict::evict_before(a.v, a.last, b.v, b.last);
        });
        CHECK(items[0].id == 3);
        CHECK(items[1].id == 2);
        CHECK(items[2].id == 1);
        CHECK(items[3].id == 4);

        // L1 regression: a young unvisited texture (frame 99, age 1 < min_unused=60) ordered before an old visited
        // victim (frame 10, age 90 >= 60) must be skipped (continue, not break) so the old visited victim is selected.
        const uint64_t frame_no = 100, need_dead = 60;
        std::vector<Item> mixed = {
            {10, 0, 99}, // young unvisited
            {11, 1, 10}, // old visited victim
        };
        std::sort(mixed.begin(), mixed.end(), [](const Item& a, const Item& b) {
            return sieve_evict::evict_before(a.v, a.last, b.v, b.last);
        });
        CHECK(mixed[0].id == 10 && mixed[1].id == 11);
        int evicted_id = -1;
        for (const auto& it : mixed) {
            if (frame_no - it.last < need_dead) continue;
            evicted_id = it.id;
            break;
        }
        CHECK(evicted_id == 11);
    }
    {
        // L2 & L4 regression: atomic touch + multi-pass survivor decay
        std::atomic<uint8_t> av{0};
        uint64_t last = 0;
        sieve_evict::touch(av, last, 5);
        CHECK(av.load() == 0 && last == 5);
        sieve_evict::touch(av, last, 8);
        CHECK(av.load() == 1 && last == 8);
        sieve_evict::decay_survivor(av, false);
        CHECK(av.load() == 0);
    }

    // ---- STWeaver size-class VRAM pool tests ----
    {
        // 256x256 RGBA8 (256 KB) -> small pool
        CHECK(vram_size_class::is_small(vram_size_class::estimate_bytes(256, 256, 1, 1, 1, 4)));
        // 256x256 RGBA8 with mipmaps (~341 KB) -> small pool
        CHECK(vram_size_class::is_small(vram_size_class::estimate_bytes(256, 256, 1, 1, 9, 4)));
        // 512x512 RGBA8 (1 MB) -> large pool
        CHECK(!vram_size_class::is_small(vram_size_class::estimate_bytes(512, 512, 1, 1, 1, 4)));
        // 1024x1024 array (16 MB) -> large pool
        CHECK(!vram_size_class::is_small(vram_size_class::estimate_bytes(1024, 1024, 1, 4, 1, 4)));
        // Zero-sized -> not small
        CHECK(!vram_size_class::is_small(0));
    }

    std::printf("sieve_and_size_class: ok\n");
    return 0;
}
