"""Check turf fade, storage capacity, submission snapshots, and live pool layout selection.

python -I -B tests/test_turf_budget.py [--cxx clang++]
"""
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from srccut import block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
SHADER = Path(__file__).resolve().parents[1] / "gpu/vk/host_shaders/turf_population.comp"
RENDERER = SHADER.parents[1]

DRIVER = r"""
#include <algorithm>
#include <array>
#include <cassert>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <map>
#include <mutex>
#include <thread>
#include <utility>
#include <vector>
#include "sim_turf_population.h"
using uint = unsigned;
@CONSTANTS@
uint counts[ring_capacity]{}, offsets[ring_capacity]{};
uint end_ring, demand, dispatch_words[4]{};
struct {
    uint quota, budget;
    float fade_start_fraction;
    float patch_radius_min, patch_radius_step, inverse_reference_radius;
    uint dispatch_base;
    float fade_power = 1.0f;
} pc;
float clamp(float x, float lo, float hi) { return std::clamp(x, lo, hi); }
float max(float a, float b) { return std::max(a, b); }
@SHADER@
@SNAPSHOT@

int main() {
    snapshot_test::check();
    pool_writer_test::check();
    pc = {80, 10000000, 0.25f};
    for (float reach : {64.0f, 100.0f}) {
        assert(density_at(0.0f) == 80.0f);
        assert(density_at((reach * 0.25f) / reach) == 80.0f);
        assert(density_at((reach * 0.625f) / reach) == 40.0f);
        assert(density_at(1.0f) == 0.0f);
    }
    pc.fade_start_fraction = 0.0f;
    assert(density_at(0.5f) == 40.0f);
    assert(density_at(1.1f) == 0.0f);
    pc.fade_start_fraction = 0.25f;
    pc.fade_power = 3.0f;
    assert(density_at(0.2f) == 80.0f && density_at(0.25f) == 80.0f);
    assert(density_at(0.625f) == 10.0f && density_at(1.0f) == 0.0f);
    pc.fade_power = 1.0f;

    const auto requested = [](float fade_start) {
        pc.fade_start_fraction = fade_start;
        uint count = 0;
        for (uint n = 0; n < 86; ++n) {
            const float d = (float(n) + 0.5f) / 86.0f;
            for (uint dither = 0; dither < dither_bins; ++dither)
                count += blade_count(footprint_density(density_at(d), footprint_bins - 1), dither);
        }
        return count;
    };
    constexpr float fade_start = mkwvk::sim_turf_population::max_fade_start / 100.0f;
    static_assert(fade_start == 0.43f);
    pc.fade_power = mkwvk::sim_turf_population::applied_fade_power(1);
    const uint near_fade = requested(0.06f);
    const uint far_fade = requested(fade_start);
    assert(near_fade < far_fade * 4 / 5);
    pc.fade_start_fraction = 0.0f;
    assert(density_at(0.0f) == 80.0f && density_at(0.01f) < 80.0f && density_at(1.0f) == 0.0f);

    // A narrow footprint uses a quarter of the blades for half the radius.
    pc.patch_radius_min = 0.0f;
    pc.patch_radius_step = 0.8f / 255.0f;
    pc.inverse_reference_radius = 2.5f;
    pc.quota = 80;
    const uint half_radius = footprint_bin(64);
    const uint full_radius = footprint_bin(128);
    const uint smallest = footprint_bin(1);
    assert(full_radius == footprint_bins - 1);
    assert(blade_count(footprint_density(80.0f, full_radius), 0) == 80);
    assert(blade_count(footprint_density(80.0f, half_radius), 0) == 20);
    assert(blade_count(footprint_density(80.0f, smallest), 0) == 10);
    assert(blade_count(footprint_density(40.0f, smallest), 0) == 5);
    assert(blade_count(footprint_density(0.0f, smallest), dither_bins - 1) == 0);
    assert(blade_count(footprint_density(0.0f, half_radius), dither_bins - 1) == 0);
    using mkwvk::sim_turf_population::max_blades_per_patch;
    pc.quota = max_blades_per_patch;
    pc.fade_start_fraction = fade_start;
    assert(blade_count(footprint_density(density_at(fade_start), full_radius), 0) == 150);
    assert(density_at(0.5f) < 150.0f);
    assert(blade_count(footprint_density(density_at((fade_start + 1.0f) * 0.5f), full_radius), 0) == 63);
    assert(density_at(1.0f) == 0.0f);
    assert(blade_count(footprint_density(density_at(fade_start), smallest), 0) == 18);
    pc.quota = 16;
    assert(blade_count(footprint_density(16.0f, smallest), 0) == 5);
    pc.quota = 3;
    assert(blade_count(footprint_density(3.0f, smallest), 0) == 3);
    pc.quota = 0;
    assert(footprint_density(0.0f, smallest) == 0.0f);

    counts[0] = 65;
    counts[2] = 45;
    counts[3] = 3;
    for (const auto& [budget, rings, blades] : {std::array{113u, 4u, 113u}, std::array{110u, 3u, 110u},
                                               std::array{109u, 2u, 65u}, std::array{64u, 0u, 0u}}) {
        pc.budget = budget;
        std::fill_n(offsets, 4, UINT32_MAX);
        assign_ring_offsets(4);
        assert(demand == 113 && end_ring == rings);
        assert(dispatch_words[0] == (blades + 63) / 64 && dispatch_words[3] == blades);
        uint first = 0;
        for (uint ring = 0; ring < 4; ++ring) {
            assert(offsets[ring] == (ring < rings ? first : UINT32_MAX));
            first += counts[ring];
        }
    }
    using mkwvk::sim_turf_population::AutoFade;
    using mkwvk::sim_turf_population::Limits;
    constexpr Limits roomy{34'000'000, 35'000'000, 36'000'000};
    static_assert(roomy.capacity() == 34'000'000);
    constexpr uint32_t limit = 65'535;
    using namespace mkwvk::sim_turf_population;
    static_assert(default_settings.density == 55 && default_settings.reach == 41 && default_settings.fade_start == 0);
    constexpr auto off = preset_settings(0, {70, 57, 12});
    static_assert(off.density == 0 && off.reach == 57 && off.fade_start == 12);
    static_assert(matching_preset(off) == 0);
    static_assert(matching_preset({30, 20, 0}) == 1);
    // Finer-pitch atlases (e.g. Market_Child's 0.125 vs Overworld Field's 0.25) scale quota by area (pitch / 0.25)^2.
    assert(pitch_scaled_quota(150, 0.25f, true) == 150);
    assert(pitch_scaled_quota(150, 0.125f, true) == 38);
    assert(pitch_scaled_quota(55, 0.125f, true) == 14);
    assert(pitch_scaled_quota(150, 0.50f, true) == 150);
    assert(pitch_scaled_quota(150, 0.0f, false) == 150);
    assert(pitch_scaled_quota(1, 0.125f, true) == 1);
    assert(pitch_scaled_quota(0, 0.125f, true) == 0);
    static_assert(matching_preset(default_settings) == default_preset);
    static_assert(matching_preset({150, 50, 20}) == 3);
    static_assert(matching_preset({150, 100, 43}) == preset_count - 1);
    static_assert(matching_preset({70, 35}) == custom_preset);
    static_assert(matching_preset({30, 20, 12}) == custom_preset);
    static_assert(matching_preset({55, 41, 12}) == custom_preset);
    static_assert(matching_preset({150, 50, 0}) == custom_preset);
    static_assert(matching_preset({150, 100, 20}) == custom_preset);
    static_assert(preset_settings(1, {70, 57, 12}).fade_start == 0);
    static_assert(preset_settings(default_preset, {70, 57, 12}).fade_start == 0);
    static_assert(preset_settings(3, {55, 41, 12}).fade_start == 20);
    static_assert(preset_settings(4, {55, 41, 12}).fade_start == 43);
    static_assert(step_preset(custom_preset, 1) == 0 && step_preset(custom_preset, -1) == preset_count - 1);
    static_assert(step_preset(0, -1) == preset_count - 1 && step_preset(preset_count - 1, 1) == 0);
    constexpr auto key = pack_settings(default_settings);
    constexpr auto later_start = pack_settings({55, 41, 12});
    static_assert(key != later_start && pack_settings({0, 1, 0}) != 0);
    constexpr auto decoded = unpack_settings(later_start);
    static_assert(decoded.density == 55 && decoded.reach == 41 && decoded.fade_start == 12);
    static_assert(applied_fade_power(2) > applied_fade_power(1));
    AutoFade fade;
    assert(fade.begin(key, 100) == 1);
    fade.observe(key, 1, 100, limit - 1, limit);
    fade.observe(key, 1, 101, limit, limit);
    assert(fade.begin(key, 102) == 1 && fade.trigger_groups == 0);
    fade.observe(key, 1, 102, limit + 1, limit);
    assert(fade.begin(key, 103) == 2 && fade.trigger_groups == limit + 1);
    fade.observe(key, 1, 102, 70'000, limit);  // queued sample from the old curve
    assert(fade.begin(key, 103) == 2);
    for (uint frame : {281u, 461u, 10'000u}) {
        fade.observe(key, 2, frame, 30'000, limit);
        assert(fade.begin(key, frame + 1) == 2);
    }
    fade.observe(key, 2, 10'001, limit + 50, limit);
    assert(fade.begin(key, 10'002) == 3 && fade.trigger_groups == limit + 1);
    assert(fade.begin(later_start, 10'003) == 1);
    fade.observe(key, 1, 10'003, limit + 1, limit);  // queued sample from the old settings
    assert(fade.begin(later_start, 10'004) == 1 && fade.trigger_groups == 0);
    std::puts("PASS: percentage fade, footprint scaling, storage capacity, and automatic workgroup ceiling");
}
"""

SNAPSHOT_DRIVER = r"""
namespace mkwvk::cxx_escape {
void spawn_needed(const char*, void(*)()) {}
}
namespace snapshot_test {
@ACTOR@;
enum JobKind { JOB_SUBMIT };
struct nvn_tex {};
struct nvn_view {};
struct nvn_samp_par {};
struct nvn_prog {};
@JOB@;

float live_x = 0;
bool live_valid = false;
bool actor_path = true, asynchronous = false, ordered = true;
int reads = 0;
int read_actor(float position[3]) {
    reads++;
    if (!live_valid) return 0;
    position[0] = live_x;
    position[1] = live_x + 1;
    position[2] = live_x + 2;
    return 1;
}
struct Host { uint32_t version = 81; int (*turf_actor_position)(float[3]) = read_actor; } test_host, *host = &test_host;
bool sim_turf_pools_on() { return actor_path; }
bool async_on() { return asynchronous; }
bool sync_waits_on() { return ordered; }
struct FpsRender {};
struct ReplayPin {};
std::mutex sync_order_mu, submit_order_mu;
std::map<uint64_t, uint64_t> q_last, value_queue;
uint64_t q_values = 0;
void memory_capture_submit() { live_x += 100; live_valid = false; }
uint64_t memory_check_capture_seq() { return 0; }
void memory_check_expect_capture(uint64_t) {}
void gf_note_value(uint64_t) {}
void sync_watch() {}
void update_blocked() {}
void bh_note_waits(const uint64_t*, int) {}
TurfActorSnapshot synchronous_snapshot;
void submit_job(std::vector<uint64_t>&, uint64_t, uint64_t, const TurfActorSnapshot& snapshot) {
    synchronous_snapshot = snapshot;
}
void do_submit(const uint64_t*, int, const TurfActorSnapshot& snapshot) { synchronous_snapshot = snapshot; }
Job pending{JOB_SUBMIT};
void enqueue(Job job) { pending = std::move(job); }
@SUBMIT@

void check() {
    const uint64_t commands = 123;
    live_x = 10;
    live_valid = true;
    submit_q(&commands, 1, 7);
    assert(synchronous_snapshot.valid && synchronous_snapshot.position[0] == 10 &&
           synchronous_snapshot.position[1] == 11 && synchronous_snapshot.position[2] == 12);
    ordered = false;
    live_x = 20;
    live_valid = true;
    submit_q(&commands, 1, 7);
    assert(synchronous_snapshot.valid && synchronous_snapshot.position[0] == 20);
    asynchronous = true;
    live_x = 30;
    live_valid = true;
    submit_q(&commands, 1, 7);
    const Job first = std::move(pending);
    submit_q(&commands, 1, 7);
    assert(first.turf_actor.actor_turf && first.turf_actor.valid && first.turf_actor.position[0] == 30 &&
           first.handles[0] == commands);
    assert(pending.turf_actor.actor_turf && !pending.turf_actor.valid);
    actor_path = false;
    submit_q(&commands, 1, 7);
    assert(reads == 4 && !pending.turf_actor.actor_turf && !pending.turf_actor.valid);
}
}

namespace pool_writer_test {
using snapshot_test::TurfActorSnapshot;
struct NvnState { uint64_t first, second; };
struct Stage {};
struct Pool { uint64_t addr; bool actor_contents = false; };
std::vector<Pool> sim_turf_private[2]{{}, {{0x1000}, {0x2000}, {0x3000}, {0x4000}}};
std::map<uint64_t, TurfActorSnapshot> sim_turf_blade_writers;
std::atomic<bool> sim_turf_actor_seen{false};
std::mutex sim_turf_mu;
void logf(const char*, ...) {}
uint64_t turf_list_address(const NvnState& s, const Stage&, uint32_t offset) {
    assert(offset == 0x60 || offset == 0x70);
    return offset == 0x60 ? s.first : s.second;
}
@WRITER@

void check() {
    constexpr NvnState first{0x1000, 0x2000}, second{0x3000, 0x4000};
    const Stage stage;
    const TurfActorSnapshot stock, actor{{1.0f, 2.0f, 3.0f}, true, true};
    const uint64_t blade1 = 0x6000, blade2 = 0x7000;
    assert(!turf_select_blade_writer(blade1, stock));
    assert(!turf_blade_writer(blade1).actor_turf);
    assert(turf_select_blade_writer(blade1, actor));
    assert(turf_select_blade_writer(blade2, actor));
    assert(turf_blade_writer(blade1).valid && turf_blade_writer(blade1).position[1] == 2.0f);
    assert(!turf_select_blade_writer(blade1, stock));
    assert(!turf_blade_writer(blade1).actor_turf && turf_blade_writer(blade2).actor_turf);
    assert(!turf_select_blade_writer(0, actor) && !turf_blade_writer(0).actor_turf);

    turf_note_pool_writer(first, stage, false);
    assert(!turf_mesh_uses_actor(0x1000));
    turf_note_pool_writer(first, stage, true);
    assert(turf_mesh_uses_actor(0x1000) && turf_mesh_uses_actor(0x2000));
    assert(!turf_mesh_uses_actor(0) && !turf_mesh_uses_actor(0x3000) && !turf_mesh_uses_actor(0x5000));
    turf_note_pool_writer(second, stage, true);
    turf_note_pool_writer(first, stage, false);
    assert(!turf_mesh_uses_actor(0x1000) && !turf_mesh_uses_actor(0x2000));
    assert(turf_mesh_uses_actor(0x3000) && turf_mesh_uses_actor(0x4000));
    turf_note_pool_writer(first, stage, true);
    assert(turf_mesh_uses_actor(0x1000) && turf_mesh_uses_actor(0x2000));
}
}
"""


def cut_replay_snapshot():
    replay = (RENDERER / "vk_replay.cpp").read_text(encoding="utf-8")
    draw = (RENDERER / "vk_draw.cpp").read_text(encoding="utf-8")
    turf = block(draw, "bool turf_populate(")
    if "host->turf_actor_position" in turf:
        raise SystemExit("FAIL: actor turf reads Hero's live position during replay")
    submit = block(replay, "void submit_q(")
    job = block(replay, "void submit_job(")
    run = block(replay, "bool run_submit(")
    resume = block(replay, "void resume_queue(")
    for name, source, markers in (
        ("submitting thread", submit, ("capture_turf_actor()", "submit_job(h, value, queue, turf_actor)",
                                       "return do_submit(handles, n, turf_actor)", "j.turf_actor = capture_turf_actor()")),
        ("replay thread", replay, ("submit_job(j.handles, j.value, j.queue, j.turf_actor)",)),
        ("blocked queue", job, ("push_back({std::move(handles), value, turf_actor})",)),
        ("stopped submission", run, ("q.turf_actor = turf_actor", "replay_handle(cmd,", "turf_actor, may_stop);")),
        ("resume", resume, ("q.turf_actor, q.cb", "s.turf_actor, 0")),
        ("benchmark", block(replay, "void bench_replay("), ("submit.turf_actor",)),
        ("population", draw, ("if (turf_select_blade_writer(list, turf_actor)) return;",
                              "turf_populate(cmd, s, *turf_pool, indirect, blade_writer")),
    ):
        if any(marker not in source for marker in markers):
            raise SystemExit(f"FAIL: actor turf snapshot is missing from {name}")
    header = (RENDERER / "vk_draw.h").read_text(encoding="utf-8")
    capture = block(replay, "TurfActorSnapshot capture_turf_actor(")
    return (SNAPSHOT_DRIVER.replace("@ACTOR@", block(header, "struct TurfActorSnapshot {"))
            .replace("@JOB@", block(replay, "struct Job {"))
            .replace("@SUBMIT@", capture + "\n" + submit)
            .replace("@WRITER@", "\n".join(block(draw, sig) for sig in
                                          ("bool turf_select_blade_writer(", "TurfActorSnapshot turf_blade_writer(",
                                           "bool turf_mesh_uses_actor(", "void turf_note_pool_writer("))))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="clang++")
    args = parser.parse_args()
    snapshot = cut_replay_snapshot()
    source = SHADER.read_text(encoding="utf-8")
    constants = "\n".join(line for line in source.splitlines()
                          if line.startswith(("const uint ring_capacity ", "const uint dither_bins ",
                                              "const uint footprint_bins ")))
    functions = "\n".join(block(source, name, where=SHADER) for name in (
        "float density_at(", "uint blade_count(", "uint footprint_bin(", "float footprint_density(",
        "void assign_ring_offsets("))
    with tempfile.TemporaryDirectory(prefix="turf-budget-") as tmp:
        src = Path(tmp) / "budget.cpp"
        exe = Path(tmp) / ("budget.exe" if os.name == "nt" else "budget")
        src.write_text(DRIVER.replace("@CONSTANTS@", constants).replace("@SHADER@", functions)
                       .replace("@SNAPSHOT@", snapshot), encoding="utf-8")
        env = os.environ.copy()
        env["PATH"] = str(Path(args.cxx).resolve().parent) + os.pathsep + env.get("PATH", "")
        subprocess.run([args.cxx, "-std=c++20", "-O2", "-I", str(RENDERER), str(src), "-o", str(exe)], check=True, env=env)
        subprocess.run([str(exe)], check=True, env=env)


if __name__ == "__main__":
    main()
