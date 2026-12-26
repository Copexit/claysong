"""RX_VK_P2_OCC_SKIP / RX_VK_P2_OCC_BOX / RX_VK_P2_OCC_PRE_MDI (gpu/vk/p2_occ.h): tests/p2_occ_test.cpp runs the table, and this checks the
wiring: the replay's occlusion runs go through it, counts are learnt, frames end, and both are live flags.
python -I -B tests/test_p2_occ.py [--cxx c++]
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default=os.environ.get("CXX", "c++"))
    args = parser.parse_args()
    cxx = shutil.which(args.cxx)
    if not cxx:
        raise SystemExit("C++ compiler not found: " + args.cxx)
    draw = (ROOT / "gpu" / "vk" / "vk_draw.cpp").read_text(encoding="utf-8")
    replay = (ROOT / "gpu" / "vk" / "vk_replay.cpp").read_text(encoding="utf-8")
    flags = (ROOT / "gpu" / "vk" / "vk_live_flags.h").read_text(encoding="utf-8")
    problems = [what for what, ok in [
        ("vk_replay.cpp does not include p2_occ.h", '#include "p2_occ.h"' in replay),
        ("occ_take does not ask p2occ_skip", replay.count("p2occ_skip(s, geo, &hidden)") == 2),
        ("occ_take does not ask p2occ_group", "p2occ_group(s, hidden && !color && !gc_on());" in replay),
        ("occ_collect does not batch a group's shared query", "p2_occ::batch_next(first, end, o.first, o.n)" in replay),
        ("occ_collect drops a bench replay's queries still on the GPU (nothing learnt in RX_VK_REPLAY_AB)",
         "occ_values_reached = true;" in replay and "if (!all && occ_values_reached)" in replay),
        ("a query begin does not ask for sysmem", draw.count("p2_occ_sysmem(cmd);") == 2),
        ("the wave 3 flags are not replay-safe", "LF_P2_OCC_GROUP, LF_P2_OCC_SYSMEM," in replay),
        ("RX_VK_P2_OCC_GROUP is not a live flag", '"RX_VK_P2_OCC_GROUP"' in flags),
        ("RX_VK_P2_OCC_SYSMEM is not a live flag", '"RX_VK_P2_OCC_SYSMEM"' in flags),
        ("occ_collect does not learn the counts", "p2occ.learn(o.p2key, sum)" in replay),
        ("p2_frame_end does not end the runs' frame", "p2_occ_frame_end();" in draw),
        ("the flags are not replay-safe", "LF_P2_OCC_SKIP, LF_P2_OCC_BOX," in replay),
        ("RX_VK_P2_OCC_SKIP is not a live flag", '"RX_VK_P2_OCC_SKIP"' in flags),
        ("RX_VK_P2_OCC_BOX is not a live flag", '"RX_VK_P2_OCC_BOX"' in flags),
        # (17.cpu: exact CPU switches in the harvest)
        ("RX_VK_P2_OCC_LAZY is not a live flag", '"RX_VK_P2_OCC_LAZY"' in flags),
        ("RX_VK_P2_TL_ONCE is not a live flag", '"RX_VK_P2_TL_ONCE"' in flags),
        ("occ_collect's lazy read does not cover each report before it is looked at",
         "if (lazy && to > read_to) {" in replay and "std::max(to, read_to + chunk)" in replay),
        ("occ_collect still reads the whole pool when lazy", "} else if (!lazy) {\n        pool_read(0, end - first);" in replay),
        ("the collects do not share one timeline query", "occ_mdi_collect(dq);" in replay and replay.count("dq.get()") == 3),
        ("RX_VK_P2_TL_ONCE does not keep the highest value", "(live_flag(LF_TL_CACHE) || live_flag(LF_P2_TL_ONCE))" in replay),
        # (wave 5) the occlusion MDI batch: known-visible query-only runs left out, and depth-writing draws not offered
        ("the occlusion MDI batch does not ask p2occ_mdi at a report", "p2occ_mdi.run(p2_occ::kBox, geo, mdi_skip_n, skip, &p2last)" in replay),
        ("a left-out MDI run's boxes stay drawn", "items.resize(run_item_begin);" in replay),
        ("a left-out MDI run's report does not read its last count (both write paths)", replay.count("r.p2count ? r.p2count") == 2),
        ("a batch of only left-out runs is not taken", "return total_fzero_draws + n_mdi_skipped;" in replay),
        ("occ_mdi_collect does not learn what the game read", "p2occ_mdi.learn(o.p2key, put)" in replay),
        ("occ_mdi_collect reads a bench replay's MDI counts before their copy lands (false 0: main draws culled)",
         "p2_occ::mdi_count_ready(occ_mdi_batch_available(o.batch_id), occ_values_reached, o.value, done)" in replay
         and "p2_occ::mdi_slots_free(occ_mdi_batch_available(" in replay),
        ("the MDI pending report has no key", "occ_batch_id, rec_cur_value, seq, r.p2key});" in replay),
        ("RX_VK_P2_OCC_MDI_PRE does not refuse depth-writing draws before the eligibility walk",
         "if (want_occ_mdi && s.ds.dt && s.ds.dw && s.rt.depth && live_flag(LF_P2_OCC_MDI_PRE))" in replay),
        ("the wave 5 flags are not replay-safe", "LF_P2_OCC_MDI_SKIP, LF_P2_OCC_MDI_PRE," in replay),
        ("RX_VK_P2_OCC_MDI_SKIP is not a live flag", '"RX_VK_P2_OCC_MDI_SKIP"' in flags),
        ("RX_VK_P2_OCC_MDI_PRE is not a live flag", '"RX_VK_P2_OCC_MDI_PRE"' in flags),
        # (wave 6) RX_VK_P2_OCC_PRE_MDI: the depth-writing runs counted by the occlusion MDI batch, whole, with their depth writes
        ("the occlusion MDI eligibility does not take depth-writing draws with the flag",
         "(depth_writes_enabled(s, at) && !occ_pre) || stencil_only_writes_enabled(s, at)" in draw),
        ("a depth-writing occlusion MDI draw may have a fragment shader that changes more than colour",
         "if (occ_pre && cp->stages.size() == 2 && !fs_can_strip_depth_only(cp->stages[1])) return false;" in draw),
        ("a depth-writing occlusion MDI batch may be drawn in part, or past the pass's 64 copied batches",
         "if (dbp.uses_occ_mdi && ((used_n < count && s.ds.dt && s.ds.dw) ||" in draw
         and "(pass().occ_mdi_batch_count >= 64u && live_flag(LF_P2_OCC_PRE_MDI)))) {" in draw),
        ("a depth-writing draw is offered without the pre_offer check", "p2_occ::pre_offer(s.occ_draws, s.occ_next - s.occ_first," in replay),
        ("RX_VK_P2_OCC_MDI_PRE does not stand down for PRE_MDI",
         "} else if (want_occ_mdi && s.ds.dt && s.ds.dw && s.rt.depth && live_flag(LF_P2_OCC_MDI_PRE)) {" in replay),
        ("the box tests may leave depth-writing draws out",
         "const bool occ_hybrid_vram = occ_mdi_mode && occ_hybrid_vram_active() && !occ_pre;" in replay
         and replay.count("occ_mdi_mode && !occ_pre && occ_mdi_aabb_exceeds_max_px(") == 2),
        ("the scan does not note its last report", "if (occ_pre && qh.op == NOP_REPORT_COUNTER)" in replay),
        ("a depth-writing batch is not cut at its last report", "if (!p2_occ::pre_cut(took, pre_at)) return 0;" in replay
         and "item_end_cand[took.items - 1] = took.ops;" in replay),
        ("a depth-writing batch does not close its last run", "(void)occ_close(s, true);" in replay),
        ("RX_VK_P2_OCC_PRE_MDI is not replay-safe", "    LF_P2_OCC_PRE_MDI,\n" in replay),
        ("RX_VK_P2_OCC_PRE_MDI is not a live flag", '"RX_VK_P2_OCC_PRE_MDI"' in flags),
        ("RX_VK_P2_OCC_PRE_MDI has no census", "vk: RX_VK_P2_OCC_PRE_MDI=%d, a frame: depth-writing occlusion runs counted" in replay),
    ] if not ok]
    with tempfile.TemporaryDirectory(prefix="claysong-p2-occ-") as folder:
        exe = Path(folder) / "t"
        r = subprocess.run([cxx, "-std=c++17", "-O0", "-Wall", "-Wextra", "-Werror", str(ROOT / "tests" / "p2_occ_test.cpp"),
                            "-o", str(exe)], capture_output=True, text=True, timeout=120)
        if r.returncode:
            raise SystemExit("FAIL: p2_occ_test.cpp does not compile\n" + r.stdout + r.stderr)
        r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)
        print(r.stdout, end="")
        if r.returncode:
            problems.append("p2_occ_test failed")
    if problems:
        raise SystemExit("FAIL:\n  " + "\n  ".join(problems))
    print("PASS: the occlusion skip table and its wiring")


if __name__ == "__main__":
    main()
