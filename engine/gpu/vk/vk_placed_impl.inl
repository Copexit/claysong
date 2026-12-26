// Zero-copy guest memory pools placed in device memory via dma-buf export + mmap(MAP_FIXED).
// Ported from ARM_Linux_Claysong (seregasmith) for Turnip on Android (no /dev/udmabuf, no external_memory_host).
// Included inside namespace mkwvk { namespace { ... } } in gpu/vk/vk_memory.cpp.

#ifdef __linux__
std::atomic<bool> placed_on{false};

struct Placement {
    uint64_t hi = 0;
    VkDeviceMemory memory = VK_NULL_HANDLE;
    uint64_t serial = 0;
    int pools = 0;
    uint64_t last_bind_epoch = 0;
    bool from_deferred_pool = false;
    uint64_t last_used_serial = 0;
};
std::mutex placed_mu;   // taken after pools_mu where both are held, never before it
std::map<uint64_t, Placement> placements;
uint32_t placed_type = UINT32_MAX;
uint64_t placed_page = 4096, placed_serial = 0, placed_bytes = 0;
std::atomic<uint64_t> placed_bytes_atomic{0};
std::atomic<uint64_t> placed_make_count_atomic{0};
std::atomic<uint64_t> g_w164_place_frame{0};
std::atomic<int64_t> g_w164_place_ns{0};
int placed_failures = 0, placed_pagemap = -1;
struct PlacedGone {
    uint64_t lo, hi, serial;
};
std::vector<PlacedGone> placed_gone;
std::atomic<bool> placed_gone_any{false};
struct PlacedDeferredRelease {
    uint64_t sig = 0;
    uint64_t gpu_val = 0;
    uint64_t rec_seq_req = 0;
    VkDeviceMemory mem = VK_NULL_HANDLE;
};
std::mutex placed_deferred_mu;
std::deque<PlacedDeferredRelease> placed_deferred;
std::mutex placed_holders_mu;
std::unordered_map<VkDeviceMemory, int> placed_holders;
placed::Later placed_later;
std::vector<std::pair<uint64_t, uint64_t>> placed_refused;
struct LivePoolRange {
    uint64_t lo = 0, hi = 0;
};
std::vector<LivePoolRange> placed_live_pools;
uint64_t placed_later_min = 0;
placed::Barrier placed_barrier;
// (claysong) guest ranges spilled to a file (HOS_FILE_BACKED_PAGES, vk_memory.cpp memory_spill_range), by guest offset: a page of
// them dropped from the page cache is neither present nor swapped in /proc/self/pagemap, so copy_in copies them whole. Never
// trimmed (a range discarded later only costs a copy it did not need). spill_mu is taken after placed_mu, never before it
std::mutex spill_mu;
file_backed::Spans spilled;
// (claysong) HOS_APP_SWAP_MB: the guest range the host maps SHARED from its swap file (host/hos_main.c hos_posix_app_swap; -1:
// off). A page of it dropped from the page cache shows in /proc/self/pagemap as neither present nor swapped, as a spilled one does
int app_swap_range(uint64_t* lo, uint64_t* hi) {
    typedef int (*Fn)(uint64_t*, uint64_t*);
    static const Fn fn = (Fn)cs_sym("hos_posix_app_swap");
    *lo = *hi = 0;
    return fn ? fn(lo, hi) : -1;
}
/// olds += the parts of [lo, hi) whose pages may hold data pagemap does not show (spilled, app swap), as offsets from lo: copied
/// whole. ponytail: the whole app-swap overlap is copied (holes read as zeros); SEEK_DATA if placements over it get frequent
void file_backed_olds(uint64_t lo, uint64_t hi, std::vector<placed::Range>& olds) {
    {
        std::lock_guard sk(spill_mu);
        for (const auto& [a, b] : spilled.clip(lo, hi)) olds.push_back({a - lo, b - lo});
    }
    uint64_t s_lo, s_hi;
    if (app_swap_range(&s_lo, &s_hi) >= 0 && s_lo < hi && s_hi > lo) olds.push_back({std::max(lo, s_lo) - lo, std::min(hi, s_hi) - lo});
}
std::atomic<uint64_t> st_w83_placed_sub_unback_n{0};
std::atomic<uint64_t> st_w83_placed_sub_unback_bytes{0};

uint64_t placed_slice_bytes() {
    if (w107_placed_fine_512k_on()) {
        static const int env_mb = [] {
            const char* e = std::getenv("RX_VK_PLACED_SLICE_MB");
            return e ? std::clamp((int)std::strtol(e, nullptr, 10), 1, 16) : 0;
        }();
        if (env_mb > 0) return (uint64_t)env_mb << 20;
        return placed_bytes > (256ull << 20) ? (512ull << 10) : (1ull << 20);
    }
    if (w106_placed_slice_2m_on()) {
        static const int env_mb = [] {
            const char* e = std::getenv("RX_VK_PLACED_SLICE_MB");
            return e ? std::clamp((int)std::strtol(e, nullptr, 10), 1, 16) : 0;
        }();
        if (env_mb > 0) return (uint64_t)env_mb << 20;
        return 2ull << 20;
    }
    if (w83_placed_fine_slice_on()) {
        static const int env_mb = [] {
            const char* e = std::getenv("RX_VK_PLACED_SLICE_MB");
            return e ? std::clamp((int)std::strtol(e, nullptr, 10), 1, 16) : 0;
        }();
        if (env_mb > 0) return (uint64_t)env_mb << 20;
        const uint64_t avail_now = g_cached_avail_bytes.load(std::memory_order_relaxed);
        const bool pressed = placed_bytes > (512ull << 20) || (avail_now < (1200ull << 20));
        return pressed ? (2ull << 20) : (4ull << 20);
    }
#ifdef __ANDROID__
    constexpr int kDefSliceMb = 4;
#else
    constexpr int kDefSliceMb = 16;
#endif
    static const uint64_t v = []() -> uint64_t {
        const int mb = env_int("RX_VK_PLACED_SLICE_MB", kDefSliceMb);
        const int clamped = std::clamp(mb, 2, 16) & ~1;
        return (uint64_t)(clamped ? clamped : 2) << 20;
    }();
    return v;
}

bool placed_has_live_overlap_locked(uint64_t lo, uint64_t hi) {
    for (const LivePoolRange& r : placed_live_pools) {
        if (r.lo < hi && r.hi > lo) return true;
    }
    return false;
}

bool placed_is_placed_range(uint64_t lo, uint64_t hi) {
    if (!placed_on.load(std::memory_order_acquire) || hi <= lo) return false;
    std::lock_guard lk(placed_mu);
    auto it = placements.upper_bound(lo);
    if (it != placements.begin() && std::prev(it)->second.hi > lo) return true;
    return it != placements.end() && it->first < hi;
}

void placed_hold(VkDeviceMemory m) {
    std::lock_guard lk(placed_holders_mu);
    placed_holders[m]++;
}

bool placed_let_go(VkDeviceMemory m) {
    std::lock_guard lk(placed_holders_mu);
    const auto h = placed_holders.find(m);
    if (h == placed_holders.end()) return false;
    if (--h->second > 0) return true;
    placed_holders.erase(h);
    vkFreeMemory(dev.device, m, nullptr);
    return true;
}

void placed_defer_release(uint64_t sig, uint64_t gpu_val, VkDeviceMemory m) {
    if (!m) return;
    const uint64_t rec_seq_req = replay_rec_seq_fence_upper_bound();
    std::lock_guard lk(placed_deferred_mu);
    placed_deferred.push_back({sig, gpu_val, rec_seq_req, m});
}

void placed_reap_deferred(uint64_t sparse_done) {
    const uint64_t gpu_done = mem_completed_atomic.load(std::memory_order_acquire);
    const uint64_t rec_done = replay_rec_timeline_completed();
    std::vector<VkDeviceMemory> ready;
    {
        std::lock_guard lk(placed_deferred_mu);
        for (auto it = placed_deferred.begin(); it != placed_deferred.end();) {
            if (it->sig <= sparse_done && it->gpu_val <= gpu_done && it->rec_seq_req <= rec_done) {
                ready.push_back(it->mem);
                it = placed_deferred.erase(it);
            } else {
                ++it;
            }
        }
    }
    for (VkDeviceMemory m : ready) placed_let_go(m);
}

VkDeviceMemory placed_allocate(uint64_t size) {
    VkMemoryAllocateFlagsInfo fl{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO};
    fl.flags = VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT;
    VkExportMemoryAllocateInfo ex{VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO};
    ex.pNext = &fl;
    ex.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT;
    VkMemoryAllocateInfo ai{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    ai.pNext = &ex;
    ai.allocationSize = size;
    ai.memoryTypeIndex = placed_type;
    VkDeviceMemory m = VK_NULL_HANDLE;
    const VkResult r = vkAllocateMemory(dev.device, &ai, nullptr, &m);
    if (r != VK_SUCCESS) {
        if (placed_failures++ < 8)
            logf("vk: no device memory to place %llu KB of guest memory (VkResult %d)", (unsigned long long)(size >> 10), (int)r);
        return VK_NULL_HANDLE;
    }
    return m;
}

int placed_export(VkDeviceMemory m) {
    VkMemoryGetFdInfoKHR gi{VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR};
    gi.memory = m;
    gi.handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT;
    int fd = -1;
    const VkResult r = vkGetMemoryFdKHR(dev.device, &gi, &fd);
    if (r != VK_SUCCESS || fd < 0) {
        if (placed_failures++ < 8) logf("vk: device memory not exported as dma-buf (VkResult %d)", (int)r);
        return -1;
    }
    return fd;
}

VkDeviceMemory placed_reimport(VkDeviceMemory m, uint64_t size) {
    const int fd = placed_export(m);
    if (fd < 0) return VK_NULL_HANDLE;
    VkMemoryAllocateFlagsInfo fl{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO};
    fl.flags = VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT;
    VkImportMemoryFdInfoKHR im{VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR};
    im.pNext = &fl;
    im.handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT;
    im.fd = fd;
    VkMemoryAllocateInfo ai{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    ai.pNext = &im;
    ai.allocationSize = size;
    ai.memoryTypeIndex = placed_type;
    VkDeviceMemory out = VK_NULL_HANDLE;
    const VkResult r = vkAllocateMemory(dev.device, &ai, nullptr, &out);
    if (r != VK_SUCCESS) {
        close(fd);
        if (placed_failures++ < 8) logf("vk: device memory not reimported from dma-buf (VkResult %d)", (int)r);
        return VK_NULL_HANDLE;
    }
    return out;
}

const char* placed_try() {
    const uint64_t n = 16 * placed_page;
    const VkDeviceMemory m = placed_allocate(n);
    if (!m) return "device refuses dma-buf exportable memory";
    const char* why = nullptr;
    const int fd = placed_export(m);
    uint8_t* mapped = nullptr;
    VkDeviceMemory again = VK_NULL_HANDLE;
    void* q = nullptr;
    VkMemoryFdPropertiesKHR fp{VK_STRUCTURE_TYPE_MEMORY_FD_PROPERTIES_KHR};
    if (fd < 0) why = "device memory cannot be exported as dma-buf";
    else if (vkGetMemoryFdPropertiesKHR(dev.device, VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, fd, &fp) != VK_SUCCESS ||
             !(fp.memoryTypeBits >> placed_type & 1))
        why = "dma-buf cannot be imported as the same memory type";
    else if (!(mapped = placed::map(fd, n)))
        why = "dma-buf cannot be mapped";
    if (fd >= 0) close(fd);
    if (!why) {
        for (uint64_t i = 0; i < n; i++) mapped[i] = (uint8_t)(i * 7 + 1);
        if (!(again = placed_reimport(m, n))) why = "dma-buf cannot be reimported";
        else if (vkMapMemory(dev.device, again, 0, VK_WHOLE_SIZE, 0, &q) != VK_SUCCESS || !q)
            why = "reimported memory cannot be mapped";
        else if (std::memcmp(mapped, q, n) != 0)
            why = "dma-buf mapping and reimported memory differ";
        else {
            ((uint8_t*)q)[n / 2] ^= 0xFF;
            if (mapped[n / 2] != (uint8_t)((n / 2 * 7 + 1) ^ 0xFF)) why = "write through import not visible in dma-buf";
        }
    }
    if (again) vkFreeMemory(dev.device, again, nullptr);
    if (mapped) munmap(mapped, n);
    vkFreeMemory(dev.device, m, nullptr);
    return why;
}

struct PlacedFastSpan {
    uint64_t lo = 0;
    uint64_t hi = 0;
};
struct PlacedFastView {
    std::vector<PlacedFastSpan> spans;
    std::unique_ptr<std::atomic<uint32_t>[]> epochs;
};
std::shared_ptr<const PlacedFastView> g_placed_fast_view;

void placed_publish_fast_view_locked() {
    auto snap = std::make_shared<PlacedFastView>();
    snap->spans.reserve(placements.size());
    snap->epochs = std::make_unique<std::atomic<uint32_t>[]>(placements.size());
    size_t idx = 0;
    for (const auto& kv : placements) {
        snap->spans.push_back({kv.first, kv.second.hi});
        snap->epochs[idx++].store((uint32_t)kv.second.last_bind_epoch, std::memory_order_relaxed);
    }
    std::atomic_store_explicit(&g_placed_fast_view,
                               std::shared_ptr<const PlacedFastView>(std::move(snap)),
                               std::memory_order_release);
}

bool placed_make(uint64_t lo, uint64_t hi, int pools_over, bool live, const char* why = "at first GPU binding",
                 std::unique_lock<std::mutex>* held_lk = nullptr, bool from_deferred = false) {
    placed::Plan plan = placed::plan(placements, lo, hi);
    if (plan.inside) {
        Placement& pl = placements[plan.inside_lo];
        pl.pools += pools_over;
        pl.last_bind_epoch = placed_cur_epoch();
        pl.last_used_serial = mem_rec_value_atomic.load(std::memory_order_acquire);
        if (from_deferred) pl.from_deferred_pool = true;
        return true;
    }
    const uint64_t n = plan.range.hi - plan.range.lo;
    if (n > max_import_size) {
        if (placed_failures++ < 8)
            logf("vk: guest %#llx..%#llx not placed: larger than max allocation", (unsigned long long)plan.range.lo,
                 (unsigned long long)plan.range.hi);
        return false;
    }
    const auto t0 = std::chrono::steady_clock::now();
    const uint64_t expected_lo = plan.range.lo, expected_hi = plan.range.hi;
    const bool off_lock = w85_placed_lockfree_slice_on() && held_lk && held_lk->owns_lock();
    if (off_lock) held_lk->unlock();
    const VkDeviceMemory memory = placed_allocate(n);
    const int fd = memory ? placed_export(memory) : -1;
    uint8_t* const fresh = fd >= 0 ? placed::map(fd, n) : nullptr;
    if (off_lock) held_lk->lock();
    if (!fresh) {
        if (fd >= 0) {
            if (placed_failures++ < 8)
                logf("vk: guest %#llx..%#llx: device memory not mapped (errno %d)", (unsigned long long)expected_lo,
                     (unsigned long long)expected_hi, errno);
            close(fd);
        }
        if (memory) vkFreeMemory(dev.device, memory, nullptr);
        return false;
    }
    if (off_lock) {
        plan = placed::plan(placements, lo, hi);
        if (plan.inside) {
            munmap(fresh, n);
            close(fd);
            vkFreeMemory(dev.device, memory, nullptr);
            Placement& pl = placements[plan.inside_lo];
            pl.pools += pools_over;
            pl.last_bind_epoch = placed_cur_epoch();
            pl.last_used_serial = mem_rec_value_atomic.load(std::memory_order_acquire);
            if (from_deferred) pl.from_deferred_pool = true;
            return true;
        }
        if (plan.range.lo != expected_lo || plan.range.hi != expected_hi) {
            munmap(fresh, n);
            close(fd);
            vkFreeMemory(dev.device, memory, nullptr);
            return placed_make(lo, hi, pools_over, live, why, nullptr, from_deferred);
        }
    }
    uint8_t* const at = host->guest_base() + plan.range.lo;
    std::vector<placed::Range> olds;
    int pools = pools_over;
    for (const uint64_t a : plan.absorbed) {
        const Placement& o = placements.at(a);
        olds.push_back({a - plan.range.lo, o.hi - plan.range.lo});
        pools += o.pools;
    }
    file_backed_olds(plan.range.lo, plan.range.hi, olds);
    uint64_t copied = 0;
    int err = 0;
    bool ok;
    if (live || !plan.absorbed.empty()) {
        ok = placed::place_live(placed_barrier, at, n, fd, fresh, placed_page, placed_pagemap, olds, &copied, &err);
        munmap(fresh, n);
    } else {
        copied = placed::copy_in(fresh, at, n, placed_page, placed_pagemap, olds);
        munmap(fresh, n);
        ok = placed::place(at, n, fd);
        err = errno;
    }
    close(fd);
    if (!ok) {
        vkFreeMemory(dev.device, memory, nullptr);
        logf("vk: guest %#llx..%#llx: device memory not placed (errno %d)", (unsigned long long)plan.range.lo,
             (unsigned long long)plan.range.hi, err);
        return false;
    }
    const bool bda_on = sparse_bda_active();
    std::vector<VkDeviceMemory> absorbed_mems;
    absorbed_mems.reserve(plan.absorbed.size());
    bool merged_deferred = from_deferred || !plan.absorbed.empty();
    for (const uint64_t a : plan.absorbed) {
        auto o = placements.find(a);
        if (!o->second.from_deferred_pool) merged_deferred = false;
        absorbed_mems.push_back(o->second.memory);
        if (!bda_on) placed_let_go(o->second.memory);
        placed_gone.push_back({a, o->second.hi, o->second.serial});
        placed_bytes -= o->second.hi - a;
        placements.erase(o);
    }
    if (from_deferred) merged_deferred = true;
    if (!plan.absorbed.empty()) {
        placed_gone_any.store(true, std::memory_order_release);
        placed_bump_bind_stamp();
    }
    placements[plan.range.lo] = Placement{plan.range.hi, memory, ++placed_serial, pools, placed_cur_epoch(), merged_deferred,
                                          mem_rec_value_atomic.load(std::memory_order_acquire)};
    placed_publish_fast_view_locked();
    placed_hold(memory);
    placed_bytes += n;
    placed_bytes_atomic.store(placed_bytes, std::memory_order_relaxed);
    placed_make_count_atomic.fetch_add(1, std::memory_order_relaxed);
    note_placed_activity();
    if (bda_on) {
        uint64_t sig = 0;
        sparse_bda_bind_placement(plan.range.lo, plan.range.hi, memory, absorbed_mems, &sig);
        const uint64_t bind_sig = sig ? sig : sparse_tl_current();
        const uint64_t gpu_val = mem_rec_value_atomic.load(std::memory_order_acquire);
        for (VkDeviceMemory old_mem : absorbed_mems) placed_defer_release(bind_sig, gpu_val, old_mem);
        placed_reap_deferred(sparse_tl_done());
    }
    const int64_t elapsed_ns = std::chrono::duration_cast<std::chrono::nanoseconds>(
        std::chrono::steady_clock::now() - t0).count();
    if (elapsed_ns > 0) {
        const uint64_t cur_f = texture_frame_no();
        uint64_t prev_f = g_w164_place_frame.load(std::memory_order_relaxed);
        if (prev_f != cur_f &&
            g_w164_place_frame.compare_exchange_strong(prev_f, cur_f, std::memory_order_relaxed)) {
            g_w164_place_ns.store(elapsed_ns, std::memory_order_relaxed);
        } else {
            g_w164_place_ns.fetch_add(elapsed_ns, std::memory_order_relaxed);
        }
    }
    const double ms = (double)elapsed_ns / 1e6;
    if (ms >= 500.0) {
        logf("vk: placed_make stall %.1f ms for %#llx..%#llx (%s, absorbed=%zu)",
             ms, (unsigned long long)lo, (unsigned long long)hi, live ? why : "at create", plan.absorbed.size());
    }
    static int logged;
    if (live || logged++ < 8 || !plan.absorbed.empty() || ms >= 20.0 || placements.size() % 64 == 0)
        logf("vk: pool %#llx..%#llx placed %s in %.1f ms (%llu KB copied; %zu placements, %llu MB)",
             (unsigned long long)lo, (unsigned long long)hi, live ? why : "at create", ms,
             (unsigned long long)(copied >> 10), placements.size(), (unsigned long long)(placed_bytes >> 20));
    return true;
}

struct PendingSparseBind {
    uint64_t lo = 0;
    uint64_t hi = 0;
    VkDeviceMemory memory = VK_NULL_HANDLE;
    int pools = 1;
};
std::vector<PendingSparseBind> g_pending_sparse_binds;   // (under placed_mu)
std::atomic<size_t> g_pending_sparse_count{0};
uint64_t g_pending_sparse_bytes = 0;

#ifdef __ANDROID__
long placed_android_mem_avail_mb() {
    if (w85_placed_lockfree_slice_on()) {
        const int64_t cached = memory_cached_avail_mb();
        if (cached >= 0) return (long)cached;
    }
    FILE* f = fopen("/proc/meminfo", "r");
    if (!f) return -1;
    char line[128];
    long avail_mb = -1;
    while (fgets(line, sizeof line, f)) {
        long kb = 0;
        if (sscanf(line, "MemAvailable: %ld kB", &kb) == 1) {
            avail_mb = kb / 1024;
            break;
        }
    }
    fclose(f);
    return avail_mb;
}

bool placed_is_bg_streaming_thread() {
    if (rec::t_prod != nullptr) return false;
    char name[32]{};
    if (pthread_getname_np(pthread_self(), name, sizeof name) == 0) {
        if (std::strstr(name, "Presentation") || std::strstr(name, "MainThread") || std::strstr(name, "mkw_vk"))
            return false;
    }
    return true;
}
#endif

void placed_commit_one_pending_locked(const PendingSparseBind& pb) {
    const uint64_t n = pb.hi - pb.lo;
    const placed::Plan plan = placed::plan(placements, pb.lo, pb.hi);
    if (plan.inside || !plan.absorbed.empty() || plan.range.lo != pb.lo || plan.range.hi != pb.hi) {
        vkFreeMemory(dev.device, pb.memory, nullptr);
        return;
    }
    if (sparse_bda_active()) {
        uint64_t sig = 0;
        sparse_bda_bind_placement(pb.lo, pb.hi, pb.memory, {}, &sig);
        placed_reap_deferred(sparse_tl_done());
    }
    placements[pb.lo] = Placement{pb.hi, pb.memory, ++placed_serial, pb.pools, placed_cur_epoch(), true,
                                  mem_rec_value_atomic.load(std::memory_order_acquire)};
    placed_publish_fast_view_locked();
    placed_hold(pb.memory);
    placed_bytes += n;
    placed_bytes_atomic.store(placed_bytes, std::memory_order_relaxed);
    placed_make_count_atomic.fetch_add(1, std::memory_order_relaxed);
    note_placed_activity();
}

bool placed_claim_pending_overlap_locked(uint64_t lo, uint64_t hi) {
    if (g_pending_sparse_binds.empty()) return false;
    bool claimed = false;
    for (auto it = g_pending_sparse_binds.begin(); it != g_pending_sparse_binds.end();) {
        if (it->lo < hi && it->hi > lo) {
            const PendingSparseBind pb = *it;
            g_pending_sparse_bytes -= std::min(g_pending_sparse_bytes, pb.hi - pb.lo);
            it = g_pending_sparse_binds.erase(it);
            g_pending_sparse_count.store(g_pending_sparse_binds.size(), std::memory_order_release);
            placed_commit_one_pending_locked(pb);
            claimed = true;
        } else {
            ++it;
        }
    }
    return claimed;
}

void placed_drain_pending_sparse_binds_impl() {
    if (g_pending_sparse_count.load(std::memory_order_acquire) == 0) return;
    std::lock_guard lk(placed_mu);
    if (g_pending_sparse_binds.empty()) return;
    std::vector<PendingSparseBind> batch;
    batch.swap(g_pending_sparse_binds);
    g_pending_sparse_bytes = 0;
    g_pending_sparse_count.store(0, std::memory_order_release);
    for (const PendingSparseBind& pb : batch) placed_commit_one_pending_locked(pb);
}

bool placed_stage_bg_locked(uint64_t lo, uint64_t hi) {
    const uint64_t n = hi - lo;
    if (n > max_import_size) return false;
    for (const PendingSparseBind& pb : g_pending_sparse_binds)
        if (pb.lo < hi && pb.hi > lo) return false;
    const VkDeviceMemory memory = placed_allocate(n);
    const int fd = memory ? placed_export(memory) : -1;
    uint8_t* const fresh = fd >= 0 ? placed::map(fd, n) : nullptr;
    if (!fresh) {
        if (fd >= 0) close(fd);
        if (memory) vkFreeMemory(dev.device, memory, nullptr);
        return false;
    }
    uint8_t* const at = host->guest_base() + lo;
    std::vector<placed::Range> olds;
    file_backed_olds(lo, hi, olds);
    uint64_t copied = 0;
    int err = 0;
    const bool ok = placed::place_live(placed_barrier, at, n, fd, fresh, placed_page, placed_pagemap, olds, &copied, &err);
    munmap(fresh, n);
    close(fd);
    if (!ok) {
        vkFreeMemory(dev.device, memory, nullptr);
        return false;
    }
    g_pending_sparse_binds.push_back({lo, hi, memory, 1});
    g_pending_sparse_bytes += n;
    g_pending_sparse_count.store(g_pending_sparse_binds.size(), std::memory_order_release);
    st_w83_bg_pool_placed.fetch_add(1, std::memory_order_relaxed);
    return true;
}

bool placed_wake(uint64_t lo, uint64_t hi, const char* why);

void placed_back(uint64_t lo, uint64_t hi, bool live = false, std::unique_lock<std::mutex>* held_lk = nullptr) {
    if (hi <= lo || hi > host->guest_size()) return;
    note_placed_activity();
    const placed::Plan plan = placed::plan(placements, lo, hi);
    switch (placed::made(plan, placed_later, lo, hi, placed_later_min)) {
    case placed::Made::inside:
        placements[plan.inside_lo].pools++;
        return;
    case placed::Made::later:
#ifdef __ANDROID__
        if (!live && w83_pan_async_pool_swizzle_on() && plan.absorbed.empty() && !plan.inside &&
            plan.range.lo == lo && plan.range.hi == hi &&
            (hi - lo) >= (64ull << 10) && (hi - lo) <= (1ull << 20) &&
            g_pending_sparse_bytes + (hi - lo) <= (32ull << 20) &&
            texture_frame_no() > 300 && placed_is_bg_streaming_thread()) {
            const long avail_mb = placed_android_mem_avail_mb();
            const bool w95_bg_ok = !w95_placed_bg_gate_on() ||
                                   (g_last_frame_draws.load(std::memory_order_relaxed) >= 32 &&
                                    placed_bytes < (512ull << 20) &&
                                    (avail_mb < 0 || avail_mb >= 2560));
            if (w95_bg_ok && (avail_mb < 0 || avail_mb >= 1152) && placed_stage_bg_locked(lo, hi))
                return;
        }
#endif
        placed_later.add(lo, hi);
        if (hi - lo >= placed_later_min)
            logf("vk: pool %#llx..%#llx (%llu MB) deferred until first GPU bind (%zu deferred, %llu MB)",
                 (unsigned long long)lo, (unsigned long long)hi, (unsigned long long)((hi - lo) >> 20),
                 placed_later.pools.size(), (unsigned long long)(placed_later.bytes() >> 20));
        return;
    case placed::Made::wake_first: {
        const uint64_t kSlice = placed_slice_bytes();
        if (w85_placed_lockfree_slice_on()) {
            if ((hi - lo) > kSlice) {
                const uint64_t first_hi = std::min<uint64_t>(hi, lo + kSlice);
                if (!placed_wake(lo, first_hi, "overlapped by new pool (sliced)")) {
                    placed_refused.emplace_back(lo, first_hi);
                    placed_later.add(first_hi, hi);
                    return;
                }
                if (!placed_make(lo, first_hi, 1, live, "overlapped by new pool (sliced)", held_lk))
                    placed_refused.emplace_back(lo, first_hi);
                if (first_hi < hi) placed_later.add(first_hi, hi);
                return;
            }
        } else if (hi - lo > 2 * kSlice) {
            bool any_fail = false;
            for (uint64_t cur = lo; cur < hi; cur += kSlice) {
                const uint64_t c_hi = std::min(hi, cur + kSlice);
                if (placed_later.overlaps(cur, c_hi) && !placed_wake(cur, c_hi, "overlapped by new pool")) {
                    placed_refused.emplace_back(cur, c_hi);
                    any_fail = true;
                    continue;
                }
                if (!placed_make(cur, c_hi, 1, live, live ? "at first GPU bind (catchup)" : "at create", held_lk))
                    placed_refused.emplace_back(cur, c_hi);
            }
            (void)any_fail;
            return;
        }
        if (!placed_wake(lo, hi, "overlapped by new pool")) {
            placed_refused.emplace_back(lo, hi);
            return;
        }
        break;
    }
    case placed::Made::place:
#ifdef __ANDROID__
        if (live_flag(LF_W164_PLACE_BUDGET_MS) > 0 && !live && plan.absorbed.empty() &&
            (hi - lo) < (64ull << 10) &&
            g_last_frame_draws.load(std::memory_order_relaxed) >= 64 &&
            placed_is_bg_streaming_thread()) {
            placed_later.add(lo, hi);
            return;
        }
#endif
        break;
    }
    if (!placed_make(lo, hi, 1, live, live ? "at first GPU bind (catchup)" : "at create", held_lk))
        placed_refused.emplace_back(lo, hi);
}

bool placed_wake(uint64_t lo, uint64_t hi, const char* why) {
    if (placed_claim_pending_overlap_locked(lo, hi)) return true;
    if (placed_later.pools.empty()) return false;
    int pools = 0;
    std::vector<std::pair<uint64_t, placed::Later::Entry>> taken;
    const int64_t now = placed::Barrier::now_ns();
    const placed::Range r = placed_later.take(lo, hi, now, &pools, taken);
    if (taken.empty()) return false;
    if (w83_placed_fine_slice_on() && hi > lo) {
        const uint64_t kSlice = placed_slice_bytes();
        // Clamp slice to the waking pool's own [p_lo, p_hi) when [lo, hi) lies within one live pool,
        // so adjacent pools never merge into an indivisible VkDeviceMemory unless a bind straddles them.
        uint64_t b_lo = r.lo, b_hi = r.hi;
        for (const LivePoolRange& lp : placed_live_pools) {
            if (lp.lo <= lo && hi <= lp.hi) {
                b_lo = std::max(r.lo, lp.lo & ~(placed_page - 1));
                b_hi = std::min(r.hi, (lp.hi + placed_page - 1) & ~(placed_page - 1));
                break;
            }
        }
        if (b_hi > b_lo && (r.hi - r.lo > kSlice || b_lo > r.lo || b_hi < r.hi)) {
            const uint64_t a_lo = lo & ~(placed_page - 1);
            const uint64_t a_hi = (hi + placed_page - 1) & ~(placed_page - 1);
            const uint64_t s_lo = std::max(b_lo, a_lo & ~(kSlice - 1));
            const uint64_t s_hi = std::min(b_hi, std::max(a_hi, s_lo + kSlice));
            if (s_hi > s_lo && (s_lo > r.lo || s_hi < r.hi)) {
                if (s_lo > r.lo) placed_later.add(r.lo, s_lo);
                if (s_hi < r.hi) placed_later.add(s_hi, r.hi);
                if (placed_make(s_lo, s_hi, 1, true, "slice at first GPU bind", nullptr, true)) return true;
                placed_later.add(s_lo, s_hi);
                return false;
            }
        }
    } else {
#ifdef __ANDROID__
        const uint64_t kSlice = placed_slice_bytes();
        if (r.hi - r.lo > 2 * kSlice && hi > lo) {
            const uint64_t a_lo = lo & ~(placed_page - 1);
            const uint64_t a_hi = (hi + placed_page - 1) & ~(placed_page - 1);
            const uint64_t s_lo = std::max(r.lo, a_lo & ~(kSlice - 1));
            const uint64_t s_hi = std::min(r.hi, std::max(a_hi, s_lo + kSlice));
            if (s_hi > s_lo && (s_lo > r.lo || s_hi < r.hi)) {
                if (s_lo > r.lo) placed_later.add(r.lo, s_lo);
                if (s_hi < r.hi) placed_later.add(s_hi, r.hi);
                if (placed_make(s_lo, s_hi, 1, true, "slice at first GPU bind", nullptr, true)) return true;
                placed_later.add(s_lo, s_hi);
                return false;
            }
        }
#endif
    }
    if (placed_make(r.lo, r.hi, pools, true, why, nullptr, true)) return true;
    placed_later.put_back(taken, now + 250 * 1000000ll);
    return false;
}

void placed_later_let_go(uint64_t lo, uint64_t hi) {
    placed_later.let_go(lo, hi);
}

template <class RetireOverlaps>
void placed_unback_locked(uint64_t lo, uint64_t hi, uint64_t gpu, uint64_t size, uint32_t flags,
                          RetireOverlaps&& retire_overlaps) {
    placed_claim_pending_overlap_locked(lo, hi);
    for (auto lp = placed_live_pools.begin(); lp != placed_live_pools.end(); ++lp) {
        if (lp->lo == lo && lp->hi == hi) {
            placed_live_pools.erase(lp);
            break;
        }
    }
    for (auto r = placed_refused.begin(); r != placed_refused.end();) {
        if (r->first == lo && r->second == hi) r = placed_refused.erase(r);
        else ++r;
    }
    placed_later.let_go(lo, hi);
    if (!placed_unback_on()) return;

    const bool no_cpu_access = (flags & NVN_MEMORY_POOL_FLAGS_CPU_NO_ACCESS) != 0;
    auto it = placements.upper_bound(lo);
    if (it != placements.begin() && std::prev(it)->second.hi > lo) --it;
    while (it != placements.end() && it->first < hi) {
        const uint64_t u_lo = it->first, u_hi = it->second.hi;
        if (placed_has_live_overlap_locked(u_lo, u_hi)) {
            // W83-MEM-2: Live-tail compaction on finalize. When a finalized pool shares a merged
            // Placement >= 2 MB whose remaining live_pools span is <= n/2, re-place [live_lo, live_hi)
            // into a right-sized VkDeviceMemory via placed::place_live, unplace dead prefix/suffix,
            // and defer-release the oversized indivisible old_mem (100% sparse-BDA & HOS-write safe).
            const uint64_t n = u_hi - u_lo;
            if ((w83_placed_fine_slice_on() || w106_placed_slice_2m_on()) && n >= (2ull << 20)) {
                uint64_t live_lo = UINT64_MAX, live_hi = 0;
                for (const LivePoolRange& r : placed_live_pools) {
                    if (r.lo < u_hi && r.hi > u_lo) {
                        live_lo = std::min(live_lo, std::max(u_lo, r.lo));
                        live_hi = std::max(live_hi, std::min(u_hi, r.hi));
                    }
                }
                if (live_lo < live_hi) {
                    live_lo = std::max(u_lo, live_lo & ~(placed_page - 1));
                    live_hi = std::min(u_hi, (live_hi + placed_page - 1) & ~(placed_page - 1));
                }
                const uint64_t live_n = (live_hi > live_lo) ? (live_hi - live_lo) : 0;
                const uint64_t max_live = w106_placed_slice_2m_on() ? ((n * 2ull) / 3ull) : (n / 2ull);
                if (live_n > 0 && live_n <= max_live && live_n <= max_import_size) {
                    const VkDeviceMemory new_mem = placed_allocate(live_n);
                    const int fd = new_mem ? placed_export(new_mem) : -1;
                    uint8_t* const fresh = fd >= 0 ? placed::map(fd, live_n) : nullptr;
                    if (fresh) {
                        uint64_t copied = 0;
                        int err = 0;
                        const std::vector<placed::Range> olds{{0, live_n}};
                        const bool ok = placed::place_live(placed_barrier, host->guest_base() + live_lo, live_n,
                                                           fd, fresh, placed_page, placed_pagemap, olds, &copied, &err);
                        munmap(fresh, live_n);
                        close(fd);
                        if (ok) {
                            retire_overlaps(u_lo, u_hi);
                            const VkDeviceMemory old_mem = it->second.memory;
                            const uint64_t old_serial = it->second.serial;
                            const int old_pools = std::max(1, it->second.pools - 1);
                            const uint64_t g_lo = no_cpu_access ? ((gpu + placed_page - 1) & ~(placed_page - 1)) : 0;
                            const uint64_t g_hi = no_cpu_access ? ((gpu + size) & ~(placed_page - 1)) : 0;
                            auto unplace_dead = [&](uint64_t d_lo, uint64_t d_hi) {
                                if (d_hi <= d_lo) return;
                                uint64_t sk_lo = 0, sk_hi = 0;
                                if (no_cpu_access && g_hi > g_lo) {
                                    const uint64_t i_lo = std::max(d_lo, g_lo);
                                    const uint64_t i_hi = std::min(d_hi, g_hi);
                                    if (i_hi > i_lo) {
                                        sk_lo = i_lo - d_lo;
                                        sk_hi = i_hi - d_lo;
                                    }
                                }
                                uint64_t u_copied = 0;
                                (void)placed::unplace(host->guest_base() + d_lo, d_hi - d_lo, placed_page, &u_copied, sk_lo, sk_hi);
                            };
                            unplace_dead(u_lo, live_lo);
                            unplace_dead(live_hi, u_hi);
                            const uint64_t old_epoch = it->second.last_bind_epoch;
                            const bool old_deferred = it->second.from_deferred_pool;
                            const uint64_t old_used_serial = it->second.last_used_serial;
                            placements.erase(it);
                            placements[live_lo] = Placement{live_hi, new_mem, ++placed_serial, old_pools, old_epoch, old_deferred, old_used_serial};
                            placed_publish_fast_view_locked();
                            placed_hold(new_mem);
                            const uint64_t saved = n - live_n;
                            placed_bytes -= std::min(placed_bytes, saved);
                            placed_bytes_atomic.store(placed_bytes, std::memory_order_relaxed);
                            placed_gone.push_back({u_lo, u_hi, old_serial});
                            placed_gone_any.store(true, std::memory_order_release);
                            placed_bump_bind_stamp();
                            if (sparse_bda_active()) {
                                uint64_t sig1 = 0, sig2 = 0, sig3 = 0;
                                if (live_lo > u_lo) sparse_bda_unbind_placement(u_lo, live_lo, old_mem, &sig1);
                                if (u_hi > live_hi) sparse_bda_unbind_placement(live_hi, u_hi, old_mem, &sig2);
                                const std::vector<VkDeviceMemory> absorbed{old_mem};
                                sparse_bda_bind_placement(live_lo, live_hi, new_mem, absorbed, &sig3);
                                const uint64_t bind_sig = std::max({sig1, sig2, sig3, sparse_tl_current()});
                                const uint64_t gpu_val = mem_rec_value_atomic.load(std::memory_order_acquire);
                                placed_defer_release(bind_sig, gpu_val, old_mem);
                                placed_reap_deferred(sparse_tl_done());
                            } else {
                                placed_let_go(old_mem);
                            }
                            st_w83_placed_sub_unback_n.fetch_add(1, std::memory_order_relaxed);
                            st_w83_placed_sub_unback_bytes.fetch_add(saved, std::memory_order_relaxed);
                            it = placements.lower_bound(u_hi);
                            continue;
                        }
                        vkFreeMemory(dev.device, new_mem, nullptr);
                    } else {
                        if (fd >= 0) close(fd);
                        if (new_mem) vkFreeMemory(dev.device, new_mem, nullptr);
                    }
                }
            }
            ++it;
            continue;
        }
        // Retire any imported pools overlapping [u_lo, u_hi) while pools_mu is held.
        retire_overlaps(u_lo, u_hi);
        const uint64_t n = u_hi - u_lo;
        const VkDeviceMemory old_mem = it->second.memory;
        const uint64_t old_serial = it->second.serial;
        uint64_t skip_lo = 0, skip_hi = 0;
        if (no_cpu_access) {
            const uint64_t g_lo = (gpu + placed_page - 1) & ~(placed_page - 1);
            const uint64_t g_hi = (gpu + size) & ~(placed_page - 1);
            const uint64_t i_lo = std::max(u_lo, g_lo);
            const uint64_t i_hi = std::min(u_hi, g_hi);
            if (i_hi > i_lo) {
                skip_lo = i_lo - u_lo;
                skip_hi = i_hi - u_lo;
            }
        }
        uint64_t copied = 0;
        if (!placed::unplace(host->guest_base() + u_lo, n, placed_page, &copied, skip_lo, skip_hi)) {
            ++it;
            continue;
        }
        if (sparse_bda_active()) {
            uint64_t sig = 0;
            sparse_bda_unbind_placement(u_lo, u_hi, old_mem, &sig);
            const uint64_t bind_sig = sig ? sig : sparse_tl_current();
            const uint64_t gpu_val = mem_rec_value_atomic.load(std::memory_order_acquire);
            placed_defer_release(bind_sig, gpu_val, old_mem);
        } else {
            placed_let_go(old_mem);
        }
        placed_gone.push_back({u_lo, u_hi, old_serial});
        placed_gone_any.store(true, std::memory_order_release);
        placed_bump_bind_stamp();
        placed_bytes -= std::min(placed_bytes, n);
        placed_bytes_atomic.store(placed_bytes, std::memory_order_relaxed);
        it = placements.erase(it);
    }
    placed_publish_fast_view_locked();
}

LONG CALLBACK placed_held(EXCEPTION_POINTERS* e) {
    const EXCEPTION_RECORD* r = e->ExceptionRecord;
    if (r->ExceptionCode != EXCEPTION_ACCESS_VIOLATION || r->NumberParameters < 2) return EXCEPTION_CONTINUE_SEARCH;
    return placed_barrier.held((uintptr_t)r->ExceptionInformation[1]) ? EXCEPTION_CONTINUE_EXECUTION : EXCEPTION_CONTINUE_SEARCH;
}

void placed_unback(uint64_t lo, uint64_t hi) {
    std::lock_guard lk(placed_mu);
    for (auto r = placed_refused.begin(); r != placed_refused.end(); ++r)
        if (r->first == lo && r->second == hi) {
            placed_refused.erase(r);
            return;
        }
    auto it = placements.upper_bound(lo);
    if (it == placements.begin() || std::prev(it)->second.hi < hi) return placed_later_let_go(lo, hi);
    --it;
    if (--it->second.pools > 0) return;
    const uint64_t u_lo = it->first, u_hi = it->second.hi;
    const uint64_t n = u_hi - u_lo;
    const VkDeviceMemory old_mem = it->second.memory;
    uint64_t copied = 0;
    if (!placed::unplace(host->guest_base() + u_lo, n, placed_page, &copied)) {
        it->second.pools = 1;
        return;
    }
    if (sparse_bda_active()) {
        uint64_t sig = 0;
        sparse_bda_unbind_placement(u_lo, u_hi, old_mem, &sig);
        const uint64_t bind_sig = sig ? sig : sparse_tl_current();
        const uint64_t gpu_val = mem_rec_value_atomic.load(std::memory_order_acquire);
        placed_defer_release(bind_sig, gpu_val, old_mem);
    } else {
        placed_let_go(old_mem);
    }
    placed_gone.push_back({u_lo, u_hi, it->second.serial});
    placed_gone_any.store(true, std::memory_order_release);
    placed_bump_bind_stamp();
    placed_bytes -= n;
    placed_bytes_atomic.store(placed_bytes, std::memory_order_relaxed);
    placements.erase(it);
    placed_publish_fast_view_locked();
}

bool placed_setup(bool forced) {
    if (const char* e = getenv("RX_VK_PLACED"); e && env_value_off(e)) {
        logf("vk: placed guest pools disabled (RX_VK_PLACED=%s)", e);
        return false;
    }
    typedef int (*MemfdFn)(void);
    const MemfdFn memfd = (MemfdFn)dlsym(RTLD_DEFAULT, "hos_posix_guest_memfd");
    const char* why = !dev.external_memory_fd || !dev.dma_buf_import ? "no VK_KHR_external_memory_fd / dma_buf"
                      : !vkGetMemoryFdKHR || !vkGetMemoryFdPropertiesKHR ? "no vkGetMemoryFdKHR"
                      : memfd && memfd() >= 0 ? "guest window is a shared memfd"
                                              : nullptr;
    if (!why) {
        int best = -1, best_score = -1;
        for (uint32_t i = 0; i < dev.memory.memoryTypeCount; i++) {
            const VkMemoryPropertyFlags f = dev.memory.memoryTypes[i].propertyFlags;
            constexpr VkMemoryPropertyFlags need = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
            if ((f & need) != need || (f & (VK_MEMORY_PROPERTY_PROTECTED_BIT | VK_MEMORY_PROPERTY_LAZILY_ALLOCATED_BIT))) continue;
            const int score = (f & VK_MEMORY_PROPERTY_HOST_CACHED_BIT ? 2 : 0) + (f & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT ? 1 : 0);
            if (score > best_score) best = (int)i, best_score = score;
        }
        if (best < 0) why = "no host-visible coherent memory type";
        else placed_type = (uint32_t)best;
    }
    const long page = sysconf(_SC_PAGESIZE);
    placed_page = std::max<uint64_t>(4096, page > 0 ? (uint64_t)page : 4096);
    if (!why) why = placed_try();
    if (why) {
        logf("vk: placed guest pools unavailable: %s", why);
        return false;
    }
    VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
    VkPhysicalDeviceVulkan11Properties p11{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_PROPERTIES};
    VkPhysicalDeviceVulkan13Properties p13{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_PROPERTIES};
    p2.pNext = &p11;
    p11.pNext = &p13;
    vkGetPhysicalDeviceProperties2(dev.physical, &p2);
    align = placed_page;
    max_import_size = std::min(p11.maxMemoryAllocationSize, p13.maxBufferSize);
    placed_pagemap = open("/proc/self/pagemap", O_RDONLY | O_CLOEXEC);
    const VkMemoryPropertyFlags f = dev.memory.memoryTypes[placed_type].propertyFlags;
    logf("vk: %s: guest pools placed in device memory (type %u%s%s, align %llu)",
         forced ? "RX_VK_PLACED=1" : "no host pointers / udmabuf", placed_type,
         f & VK_MEMORY_PROPERTY_HOST_CACHED_BIT ? ", cached" : ", uncached",
         f & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT ? ", device_local" : "", (unsigned long long)align);
    {
        if (forced) {
            placed_later_min = 0;
        } else if (const char* kb_e = getenv("RX_VK_PLACED_LATER_KB"); kb_e && *kb_e) {
            const long kb = std::strtol(kb_e, nullptr, 10);
            placed_later_min = kb > 0 ? (uint64_t)kb << 10 : 0;
        } else if (const char* mb_e = getenv("RX_VK_PLACED_LATER_MB");
                   mb_e && *mb_e && !w95_placed_bg_gate_on()) {
            const long mb = std::strtol(mb_e, nullptr, 10);
            placed_later_min = mb > 0 ? (uint64_t)mb << 20 : 0;
        } else {
#ifdef __ANDROID__
            placed_later_min = 64ull << 10;
#else
            placed_later_min = 64ull << 20;
#endif
        }
        AddVectoredExceptionHandler(1, placed_held);
        if (placed_later_min)
            logf("vk: pools >= %llu KB deferred until first GPU bind (RX_VK_PLACED_LATER_KB / RX_VK_PLACED_LATER_MB)",
                 (unsigned long long)(placed_later_min >> 10));
    }
    std::lock_guard lk(placed_mu);
    placed_on = true;
    std::vector<std::array<uint64_t, 2>> list(8192);
    const int n = host->gpu_pools(reinterpret_cast<uint64_t(*)[2]>(list.data()), (int)list.size());
    int made = 0;
    for (int i = 0; i < n; i++)
        if (list[i][1] && list[i][0] < (1ull << 40)) {
            const uint64_t p_lo = list[i][0] & ~(align - 1), p_hi = (list[i][0] + list[i][1] + align - 1) & ~(align - 1);
            placed_live_pools.push_back({p_lo, p_hi});
            placed_back(p_lo, p_hi), made++;
        }
    if (made) logf("vk: %d pre-existing pools placed (%zu placements)", made, placements.size());
    return true;
}

bool placed_find_no_wake(uint64_t guest, uint64_t size, GuestPool& out) {
    if (!size || size > UINT64_MAX - guest) return false;
    if (w85_placed_lockfree_slice_on()) {
        const auto view = std::atomic_load_explicit(&g_placed_fast_view, std::memory_order_acquire);
        if (view && !view->spans.empty()) {
            const auto it = std::upper_bound(view->spans.begin(), view->spans.end(), guest,
                                             [](uint64_t g, const PlacedFastSpan& sp) { return g < sp.lo; });
            if (it != view->spans.begin()) {
                const auto prev_it = std::prev(it);
                const PlacedFastSpan& sp = *prev_it;
                if (guest + size <= sp.hi) {
                    if (w89_tour_stability_on() && view->epochs) {
                        const size_t idx = (size_t)(prev_it - view->spans.begin());
                        const uint32_t ep = (uint32_t)placed_cur_epoch();
                        if (view->epochs[idx].load(std::memory_order_relaxed) != ep) {
                            view->epochs[idx].store(ep, std::memory_order_relaxed);
                        }
                    }
                    out.lo = sp.lo;
                    out.hi = sp.hi;
                    return true;
                }
            }
        }
    }
    std::lock_guard lk(placed_mu);
    auto it = placements.upper_bound(guest);
    if (it != placements.begin() && guest + size <= std::prev(it)->second.hi) {
        --it;
        it->second.last_bind_epoch = placed_cur_epoch();
        it->second.last_used_serial = mem_rec_value_atomic.load(std::memory_order_acquire);
        out.lo = it->first;
        out.hi = it->second.hi;
        return true;
    }
    return false;
}

bool placed_find(uint64_t guest, uint64_t size, GuestPool& out) {
    if (!size || size > UINT64_MAX - guest) return false;
    if (w85_placed_lockfree_slice_on()) {
        auto& st = w85_cpu_stats();
        st.placed_lf_total.fetch_add(1, std::memory_order_relaxed);
        const auto view = std::atomic_load_explicit(&g_placed_fast_view, std::memory_order_acquire);
        if (view && !view->spans.empty()) {
            const auto it = std::upper_bound(view->spans.begin(), view->spans.end(), guest,
                                             [](uint64_t g, const PlacedFastSpan& sp) { return g < sp.lo; });
            if (it != view->spans.begin()) {
                const auto prev_it = std::prev(it);
                const PlacedFastSpan& sp = *prev_it;
                if (guest + size <= sp.hi) {
                    if (w89_tour_stability_on() && view->epochs) {
                        const size_t idx = (size_t)(prev_it - view->spans.begin());
                        const uint32_t ep = (uint32_t)placed_cur_epoch();
                        if (view->epochs[idx].load(std::memory_order_relaxed) != ep) {
                            view->epochs[idx].store(ep, std::memory_order_relaxed);
                        }
                    }
                    out.lo = sp.lo;
                    out.hi = sp.hi;
                    st.placed_lf_hit.fetch_add(1, std::memory_order_relaxed);
                    return true;
                }
            }
        }
    }
    std::unique_lock lk(placed_mu);
    const uint64_t a_lo = guest & ~(placed_page - 1);
    const uint64_t a_hi = (guest + size + placed_page - 1) & ~(placed_page - 1);
    for (int attempt = 0; attempt < 3; ++attempt) {
        auto it = placements.upper_bound(guest);
        if (it != placements.begin() && guest + size <= std::prev(it)->second.hi) {
            --it;
            it->second.last_bind_epoch = placed_cur_epoch();
            it->second.last_used_serial = mem_rec_value_atomic.load(std::memory_order_acquire);
            out.lo = it->first, out.hi = it->second.hi;
            return true;
        }
        if (attempt == 0 && placed_wake(guest, guest + size, "at first GPU bind")) continue;
        for (auto r = placed_refused.begin(); r != placed_refused.end(); ++r) {
            if (guest >= r->first && guest + size <= r->second) {
                const uint64_t rlo = r->first, rhi = r->second;
                if (placed_make(rlo, rhi, 1, true, "retry refused at GPU bind", &lk)) {
                    for (auto rr = placed_refused.begin(); rr != placed_refused.end(); ++rr)
                        if (rr->first == rlo && rr->second == rhi) { placed_refused.erase(rr); break; }
                    break;
                }
                if (placed_make(a_lo, a_hi, 1, true, "slice retry refused at GPU bind", &lk)) break;
            }
        }
        it = placements.upper_bound(guest);
        if (it != placements.begin() && guest + size <= std::prev(it)->second.hi) {
            --it;
            it->second.last_bind_epoch = placed_cur_epoch();
            it->second.last_used_serial = mem_rec_value_atomic.load(std::memory_order_acquire);
            out.lo = it->first, out.hi = it->second.hi;
            return true;
        }
        const bool overlaps_prev = (it != placements.begin() && std::prev(it)->second.hi > a_lo);
        const bool overlaps_next = (it != placements.end() && it->first < a_hi);
        if ((overlaps_prev || overlaps_next) &&
            placed_make(a_lo, a_hi, 0, true, "merge straddling 16MB slices", &lk)) {
            continue;
        }
        return false;
    }
    return false;
}

bool placed_catchup(uint64_t lo, uint64_t hi) {
    lo &= ~(align - 1);
    hi = (hi + align - 1) & ~(align - 1);
    if (hi <= lo || hi > host->guest_size()) return false;
    std::unique_lock lk(placed_mu);
    auto it = placements.upper_bound(lo);
    if (it != placements.begin() && std::prev(it)->second.hi >= hi) return false;
    if (placed_later.overlaps(lo, hi)) return false;
    for (const auto& r : placed_refused)
        if (lo >= r.first && hi <= r.second) return false;
    if (w85_placed_lockfree_slice_on()) {
        const uint64_t kSlice = placed_slice_bytes();
        if ((hi - lo) > kSlice) {
            const uint64_t first_hi = std::min<uint64_t>(hi, lo + kSlice);
            logf("vk: pool %#llx..%#llx caught up sliced (%llu MB eager, %llu MB deferred)",
                 (unsigned long long)lo, (unsigned long long)hi,
                 (unsigned long long)((first_hi - lo) >> 20), (unsigned long long)((hi - first_hi) >> 20));
            if (!placed_make(lo, first_hi, 1, true, "at first GPU bind (catchup sliced)", &lk))
                placed_refused.emplace_back(lo, first_hi);
            if (first_hi < hi) placed_later.add(first_hi, hi);
            return true;
        }
    }
    logf("vk: pool %#llx..%#llx caught up into placed memory", (unsigned long long)lo, (unsigned long long)hi);
    const uint64_t kSlice = placed_slice_bytes();
    if (hi - lo > 2 * kSlice) {
        for (uint64_t cur = lo; cur < hi; cur += kSlice)
            placed_back(cur, std::min(hi, cur + kSlice), true);
    } else {
        placed_back(lo, hi, true);
    }
    return true;
}

// placed_mu held: ensures every page in [g_lo, g_hi) is backed by an active Placement.
bool placed_ensure_range_locked(uint64_t g_lo, uint64_t g_hi) {
    g_lo &= ~(placed_page - 1);
    g_hi = (g_hi + placed_page - 1) & ~(placed_page - 1);
    if (g_hi <= g_lo || g_hi > host->guest_size()) return false;
    uint64_t cur = g_lo;
    while (cur < g_hi) {
        auto it = placements.upper_bound(cur);
        if (it != placements.begin() && std::prev(it)->second.hi > cur) {
            cur = std::prev(it)->second.hi;
            continue;
        }
        const uint64_t chunk_hi = std::min<uint64_t>(g_hi, cur + placed_slice_bytes());
        if (placed_wake(cur, chunk_hi, "at virtual pool map")) continue;
        bool retried = false;
        for (auto r = placed_refused.begin(); r != placed_refused.end(); ++r) {
            if (cur >= r->first && cur < r->second) {
                if (!placed_make(r->first, r->second, 1, true, "retry refused at virtual pool map")) return false;
                placed_refused.erase(r);
                retried = true;
                break;
            }
        }
        if (retried) continue;
        if (!placed_make(cur, chunk_hi, 1, true, "catchup at virtual pool map")) return false;
    }
    return true;
}

bool placed_import(uint64_t lo, uint64_t hi, Pool& p) {
    std::lock_guard lk(placed_mu);
    auto it = placements.upper_bound(lo);
    if (it == placements.begin()) return false;
    --it;
    if (it->second.hi < hi) return false;
    const uint64_t base = it->first, size = it->second.hi - base, off = lo - base;
    VkExternalMemoryBufferCreateInfo eb{VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO};
    eb.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT;
    VkBufferCreateInfo bi{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
    bi.pNext = &eb;
    bi.size = hi - lo;
    bi.usage = kUsage;
    VkBuffer buffer = VK_NULL_HANDLE;
    if (vkCreateBuffer(dev.device, &bi, nullptr, &buffer) != VK_SUCCESS) return false;
    VkMemoryRequirements req{};
    vkGetBufferMemoryRequirements(dev.device, buffer, &req);
    const bool fits = (req.memoryTypeBits >> placed_type & 1) && off % std::max<VkDeviceSize>(req.alignment, 1) == 0 &&
                      req.size <= size - off;
    const VkDeviceMemory memory = it->second.memory;
    if (!fits || vkBindBufferMemory(dev.device, buffer, memory, off) != VK_SUCCESS) {
        destroy_import_buffer(buffer);
        return false;
    }
    placed_hold(memory);
    it->second.last_bind_epoch = placed_cur_epoch();
    it->second.last_used_serial = mem_rec_value_atomic.load(std::memory_order_acquire);
    p.lo = lo, p.hi = hi, p.buffer = buffer, p.memory = memory, p.placement = it->second.serial;
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = buffer;
    p.address = vkGetBufferDeviceAddress(dev.device, &da);
    return true;
}
#else
bool placed_find(uint64_t, uint64_t, GuestPool&) { return false; }
#endif

void free_import_memory(VkDeviceMemory m) {
#ifdef __linux__
    if (placed_on.load(std::memory_order_acquire) && placed_let_go(m)) return;
#endif
    vkFreeMemory(dev.device, m, nullptr);
}
