// (claysong) The mods' program hooks: the game side's list taken into program_hooks.h's table, the watched programs' draws
// reported (vk_program_hooks.h). docs/dev/reference/architecture.md#program-hooks
#include "vk_program_hooks.h"

#include <atomic>
#include <deque>
#include <memory>
#include <mutex>
#include <vector>

#include "vk_internal.h"

namespace mkwvk {

extern int64_t presents_now;   // (vk_replay.cpp)

namespace {

struct Held {
    std::shared_ptr<const program_hooks::Table> table;
    std::unique_ptr<program_hooks::Seen> seen;
};

std::atomic<const program_hooks::Table*> now_table{nullptr};
std::atomic<program_hooks::Seen*> now_seen{nullptr};
std::mutex mu;
std::deque<Held> held;   // (the current last; the ones before kept while a draw thread may still read them)
uint64_t taken_gen = 0;
bool ever = false;

} // namespace

const program_hooks::Table* program_hooks_now() { return now_table.load(std::memory_order_acquire); }

void program_hooks_drawn(uint64_t key) {
    if (program_hooks::Seen* s = now_seen.load(std::memory_order_acquire)) s->mark(key, presents_now);
}

void program_hooks_poll() {
    if (!host || !host->game_program_hooks) return;
    std::lock_guard lk(mu);
    if (program_hooks::Seen* s = now_seen.load(std::memory_order_relaxed); s && host->game_programs_seen) {
        static thread_local std::vector<int64_t> ago;
        ago.resize(s->keys().size());
        s->ago(presents_now, ago.data());
        host->game_programs_seen(s->keys().data(), ago.data(), (uint32_t)ago.size());
    }
    const GameProgramHookList* l = host->game_program_hooks();
    const uint64_t gen = l ? l->generation : 0;
    if (gen == taken_gen && (ever || !gen)) return;
    taken_gen = gen, ever = true;
    Held h;
    h.table = program_hooks::take(l);
    for (const char* why : h.table->refused) logf("vk: program hooks: a hook is left out: %s", why);
    if (!h.table->watched.empty()) {
        h.seen = std::make_unique<program_hooks::Seen>(h.table->watched);
        if (!held.empty() && held.back().seen) h.seen->carry(*held.back().seen);
    }
    logf("vk: program hooks: generation %llu: %zu watched, %zu pipeline, %zu constant, %zu curve, %zu history",
         (unsigned long long)gen, h.table->watched.size(), h.table->pipelines.size(), h.table->constants.size(),
         h.table->curves.size(), h.table->histories.size());
    now_table.store(h.table->empty() ? nullptr : h.table.get(), std::memory_order_release);
    now_seen.store(h.seen.get(), std::memory_order_release);
    held.push_back(std::move(h));
    while (held.size() > 16) held.pop_front();
}

} // namespace mkwvk
