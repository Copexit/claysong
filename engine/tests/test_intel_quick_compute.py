"""On Intel's one-at-a-time compute builds a dispatch's pipeline is made first without the optimizer, then with it.

A UHD Graphics (i3-1115G4, 2 cores, 4 threads, 16 GB shared) took 0.3 s to 6.5 min with the optimizer for each of 37 of the
game's dispatches, 22 minutes on the one serial thread, and every pass over the scene (its light, its exposure) was left
out until its turn: the Great Tree's dialogue drawn blown out. The first build is made without the optimizer; the optimized
one is queued behind the builds asked for first and bound once made, the first kept for the session. The Debug tab's Intel
quick compute builds row (Intel graphics on Windows, as the Intel shader compiles row), or a run's
LONGSHOT_SET over it, turns that off. The same tab's Set up for a weak laptop button (integrated graphics) sets that laptop's rows at once.

python -I -B tests/test_intel_quick_compute.py
"""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
import sys  # noqa: E402
sys.path.insert(0, str(ROOT / "tests"))
from menu_model_fixture import menu_sources  # noqa: E402
from area_settings import setting  # noqa: E402


def block(text, marker, start_at=0):
    start = text.index(marker, start_at)
    end = text.index("{", start) + 1
    depth = 1
    while depth:
        depth += (text[end] == "{") - (text[end] == "}")
        end += 1
    return text[start:end]


def need(cond, why):
    if not cond:
        raise SystemExit("FAIL: " + why)


def main():
    draw = (ROOT / "gpu/vk/vk_draw.cpp").read_text(encoding="utf-8")
    dispatch = block(draw, "void dispatch(VkCommandBuffer cmd, NvnState& s, uint32_t x, uint32_t y, uint32_t z, uint64_t indirect,")
    build = dispatch[dispatch.index("auto build = [job, on_worker, made_how] {"):dispatch.index("if (serial) jobs_push_serial(std::move(build)")]
    need("const bool quick = serial && intel_quick_compute() && !(ci.flags & VK_PIPELINE_CREATE_DISABLE_OPTIMIZATION_BIT);" in build,
         "the quick build is not limited to the serial builds and the row")
    need("if (quick) ci.flags |= VK_PIPELINE_CREATE_DISABLE_OPTIMIZATION_BIT;" in build, "the first build keeps the optimizer")
    made = build[build.index("std::atomic_ref<VkPipeline>(q.compute_pipeline).store(made, std::memory_order_release);"):]
    need(made.index("if (quick) jobs_push_serial([job] { compute_optimize(const_cast<Program&>(*job)); });") <
         made.index("const int64_t ms"), "the optimized build is not queued once the quick one is made")
    need("jobs_push_serial([job] { compute_optimize(const_cast<Program&>(*job)); }, " not in build,
         "the optimized build is queued in the front lane, ahead of the passes still to be built")
    # (bound once made, the quick one kept: a recording may hold it)
    need("const VkPipeline optimized = p.compute_optimized.load(std::memory_order_acquire);" in dispatch and
         "vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, optimized ? optimized : pipe);" in dispatch,
         "the dispatch does not bind the optimized pipeline once made")
    opt = block(draw, "void compute_optimize(Program& q) {")
    need("compute_pipeline_info(q, true)" in opt and "DISABLE_OPTIMIZATION" not in opt, "the second build is not the optimized one")
    need("q.compute_optimized.store(made, std::memory_order_release);" in opt, "the optimized pipeline is not published")
    need("vkDestroyPipeline" not in opt and "compute_pipeline =" not in opt,
         "the pipeline without the optimizer is destroyed or replaced under a recording")
    shader = (ROOT / "gpu/vk/vk_shader.h").read_text(encoding="utf-8")
    need("std::atomic<VkPipeline> compute_optimized{VK_NULL_HANDLE};" in shader, "Program has no slot for the optimized pipeline")

    # (before play, the same: the preparation at the build and a start's precompile ask for the pipeline the dispatch's first
    # build asks for. With the optimizer one build took 389.5 s, past the preparation's 300 s with nothing finished: it was
    # stopped, claysong_prepare_skipped left, and every later start built each shader in play)
    quick = block(draw, "bool precompile_compute_quick(VkComputePipelineCreateInfo& ci) {")
    need("if (!serial_builds_on() || !intel_quick_compute() || (ci.flags & VK_PIPELINE_CREATE_DISABLE_OPTIMIZATION_BIT)) return false;"
         in quick and "ci.flags |= VK_PIPELINE_CREATE_DISABLE_OPTIMIZATION_BIT;" in quick,
         "the precompile's quick build is not limited to the serial builds and the row")
    warm = block(draw, "void precompile_warm(void (*progress)(size_t done, size_t total)) {")
    warm_computes = warm[warm.index("program_cache_borrow(computes[i]"):]
    need(warm_computes.index("compute_pipeline_info(p, true)") < warm_computes.index("precompile_compute_quick(ci);") <
         warm_computes.index("cached_compute(&ci, &made)"), "the warm builds the optimized pipeline on Intel")
    run = block(draw, "void precompile_run(void (*progress)(size_t done, size_t total)) {")
    run_computes = run[run.index("Program& p = *computes[i];"):run.index("} else if (i < computes.size() + fallbacks.size()) {")]
    need(run_computes.index("VkPipeline made = compute_pipeline_cached(p, false);") <
         run_computes.index("quick = precompile_compute_quick(ci);") < run_computes.index("cached_compute(&ci, &made)"),
         "the precompile does not take a cached optimized pipeline before building a quick one")
    owed = run_computes[run_computes.index("if (!pre->abandoned) {"):]
    need("if (made && quick) p.optimize_owed.store(true, std::memory_order_release);" in owed and
         owed.index("p.optimize_owed") < owed.index("} else if (made) vkDestroyPipeline"),
         "the precompile's quick pipeline owes no optimized build, or owes it once abandoned")
    need("jobs_push" not in run_computes, "the precompile queues optimized builds for programs never dispatched")
    need("std::atomic<bool> optimize_owed{false};" in shader, "Program has no flag for the owed optimized build")
    first = dispatch[dispatch.index("if (p.optimize_owed.load(std::memory_order_relaxed)"):]
    need(first.index("p.optimize_owed.exchange(false, std::memory_order_acq_rel)") < first.index(
         "jobs_push_serial([q] { compute_optimize(*q); });") < first.index("const VkPipeline optimized ="),
         "the first dispatch of a precompiled quick pipeline does not queue its optimized build once, before binding")

    # (#2434 f: the row is system/graphics' declaration on the Debug tab, on by default, shown on Intel graphics on Windows
    # (needs "intel": LS_CAP_INTEL from intel_compiler_row); LONGSHOT_SET's system/developer:intel_quick_compute_builds over it for a run)
    menu = menu_sources(ROOT)
    row = setting("intel_quick_compute_builds")
    need(row is not None and row.get("type") == "toggle" and row.get("default") is True and row.get("needs") == "intel"
         and row["place"]["tab"] == "debug", "no Intel quick compute builds row, on by default, for Intel graphics only")
    need("bool intel_quick_compute() { return settings_now().intel_quick_compute_builds != 0 && intel_compiler_row(); }" in menu,
         "the quick builds do not follow the game's row, or run where it is hidden (Mesa's ANV ignores DISABLE_OPTIMIZATION)")

    # (the weak laptop button: a declaration of the game's, integrated graphics only (needs "laptop": LS_CAP_LAPTOP); its
    # press is the game's (settings_host: the SettingsAtStart weak_laptop), its rows a preset of engine_rules' own)
    button = setting("weak_laptop")
    need(button is not None and button.get("type") == "button" and button.get("needs") == "laptop",
         "no Set up for a weak laptop button")
    need("if (dev.props.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU) bits |= LS_CAP_LAPTOP;" in menu,
         "the weak laptop button shows on a dedicated card")
    rules = (ROOT / "game/crates/longshot-game/src/engine_rules.rs").read_text(encoding="utf-8")
    lines = block(rules, "pub fn weak_laptop_lines() ")
    for want, why in (('("frame_pacing", 1)', "Minimum's frame pacing"), ('("handheld_profile", 1)', "the handheld profile"),
                      ('("memory_budget", 1)', "Minimum's mip trimming"),
                      ('("resolution", snap_render(up::GAME, 6))', "Render resolution near 33%"),
                      ('("upscaling", 0)', "the plain window scale"), ('("frame_generation", 0)', "frame generation off"),
                      ('("intel_shader_compiles", 2)', "Intel's shaders one at a time"),
                      ('("intel_quick_compute_builds", 1)', "quick compute builds"),
                      ('("quality_preset", 0)', "the Quality preset left on Custom")):
        need(want in lines, "the weak laptop button does not set " + why)
    host = (ROOT / "game/crates/api/src/services/settings_host.rs").read_text(encoding="utf-8")
    need('key == "weak_laptop" && self.hosts().at_start.is_some_and(|a| a.weak_laptop())' in host,
         "the weak laptop press is not the game's")
    print("PASS: Intel's serial compute builds draw without the optimizer first, and the weak laptop button sets the lightest rows")


if __name__ == "__main__":
    main()
