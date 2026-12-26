"""What each PC gets by being what it is (gpu/vk/device_policy.h), on made-up PCs, and where the renderer fills and reads it.

device_policy() is compiled with the Vulkan headers and run on the facts of PCs players have: NVIDIA's driver on Linux
and Windows (4, 6, 8 and 24 GB cards), NVK, AMD's Windows driver in its two compiler branches, on a Navi 22 card and on
the graphics in a Ryzen 7000 desktop CPU, RADV on an RDNA 2 card, on a GCN card and on the Steam Deck, AMDVLK, Intel's
Windows driver on an integrated GPU with 4 threads, on Lunar Lake's Arc 140V and on three Arc cards, ANV, llvmpipe. For each PC the check names
every field of DevicePolicy: the yes/no fields that are on (every other one must be off) and every number. A rule that
leaks to a PC it is not for, or a new field no PC here expects, fails by name.

The values are the rules as the renderer has them, which device_policy() holds for the sites that read it and repeats for
those that still decide for themselves. Four rules were corrected when they moved here (the PCs' comments say "corrected":
Compute for mesh programs by RADV and not by "AMD off Windows"; one program's builds serial by AMD's Windows driver and
compute builds serial by Intel's, not by the vendors; batched submits' GCN by the one definition). Where the study of these
rules doubts another one, the PC's comment says so and the value is today's all the same. The sizes are in whole MB.

Then the settings over the defaults (device_policy_settings: the system/developer mod's hidden settings, each a choice,
0 Auto, 1 Off, 2 On, or a number, 0 Auto, held to its range; the two that can only turn their rule off; what follows the
mirrors follows the setting), and the three switches still over them (device_policy_env: RX_VK_ASTC_CPU,
RX_VK_QUEUE_PRIORITY) through their one rule, on made-up environments: unset or empty is the PC's default,
0, off, false and no are off, any other value on; a number that is none in its range is ignored and named in the notes.

Then the rules' edges (policy_rule), the log block (six "vk: policy:" lines a PC, each under 900 characters, whatever
the driver calls itself), and the source: create_device fills the facts and makes the policy before the device, the start
logs the block, the sites that moved read the policy, the header is no file of the shader translation's stamp, and each
field the translation reads (vk_shader.cpp, the one stamped file that does) is folded into the program cache's stamp.

    python -I -B tests/test_device_policy.py --headers <Vulkan-Headers/include> [--cxx g++]
"""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block   # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu" / "vk"

# The yes/no fields, in DevicePolicy's order
BOOLS = """fetch_bounds nan_bits mesh_fallback_strict_fmul bc_copy_per_layer a2c_in_pipeline bc_array_no_cube gather_offset frag_shuffle_fallback position_invariant mesh_no_optimizer
amd_retry_no_optimizer amd_cloth_no_optimizer fault_gate_serial task_mesh_fallback intel_compile_gate compute_builds_serial
pcache_fetch_lock split_before_draw astc_on_cpu inline_greattree_web_loads networks_left_out dma_buf_imports nv_checkpoints
maxwell_bc4_pass_split
allowance_at_count_rule
mirrors ub_snapshot split_ub_flush native_float_add warp64 mesh_shared_warp batch_submits mma_unroll_try mma_stage_b_try global_table_loop occ_copy
intel_side_by_side_auto fsr4_tune fsr4_arrays_to_buffer fsr4_postpass_wave64 fsr4_compact_builds gpu_clock_peak readback_late_newest acquire_ahead pcache_small_pc bc_small_runs small_vram_textures astc_bc_all
room_in_blocks_rule squeeze_damped linux_hold_caps_budget dlss_cnn auto_render_third rtx rdna4 threaded_auto_render
threaded_auto_recorder drop_modules_small_ram native_zstd_keep_core""".split()
# The numbers: the field and how the fixture prints it (sizes in whole MB; -1: no limit)
NUMS = [
    ("equal_depth_bias", "(long long)p.equal_depth_bias"),
    ("mesh_mode", "(long long)p.mesh_mode"),
    ("fallback_phi_limit", "(long long)p.fallback_phi_limit"),
    ("retired_mode", "(long long)p.retired_mode"),
    ("idle_import_high_pct", "(long long)p.idle_import_high_pct"),
    ("import_chunk_mb", "(long long)p.import_chunk_mb"),
    ("texture_budget", "mbs(p.texture_budget)"),
    ("mirror_budget", "mbs(p.mirror_budget)"),
    ("target_pool_mb", "(long long)p.target_pool_mb"),
    ("compact_min_free", "mbs(p.compact_min_free)"),
    ("wb_shadow_cap", "mbs(p.wb_shadow_cap)"),
    ("cap_spare_max", "mbs(p.cap_spare_max)"),
    ("staging_keep", "mbs(p.staging_keep)"),
    ("image_blocks_at_start", "(long long)p.image_blocks_at_start"),
    ("vma_block", "mbs(p.vma_block)"),
    ("target_block", "mbs(p.target_block)"),
    ("count_line_pct", "(long long)p.count_line_pct"),
    ("auto_tier", "(long long)p.auto_tier"),
    ("workers", "(long long)p.workers"),
    ("capture_helpers", "(long long)p.capture_helpers"),
    ("texture_threads", "(long long)p.texture_threads"),
    ("texture_gather_threads", "(long long)p.texture_gather_threads"),
    ("program_workers_in_play", "(long long)p.program_workers_in_play"),
    ("replay_queue_priority", "queue_priority_of(p)"),
]
NUM_NAMES = [n for n, _ in NUMS]

INTEL = 101 << 14   # (Intel's Windows driverVersion: 101 << 14 | the build)
AMD_OLD = "(AMD proprietary shader compiler)"

# The facts' columns, in the fixture's struct D's order:
#   vendor, device, driver id, driver version, device type, driverInfo, the GPU's name, windows, SteamDeck=1,
#   VRAM heap MB, allowed at the start MB, RAM MB, CPUs, usable CPUs, the physical cores among those (SMT siblings once:
#   Threaded rendering's Auto counts by them, the render thread and the recorder thread from 4),
#   mesh shaders, buffer device addresses, float add, cooperative matrices, NV checkpoints, 16-bit stage inputs,
#   dynamic indexing of storage buffer arrays, lanes, most lanes, the stages pinned to 32
# num: the numbers in NUM_NAMES' order:
#   equal depth bias, mesh mode, phi limit, retired mode (1 at once, 2 after a wait), idle imports' high %, import chunk MB,
#   textures MB, mirrors MB, target pool MB, compaction from MB, shadows MB, spare captures MB (-1 none), staging kept MB,
#   blocks at the start, VMA block MB, target block MB, count line %, auto tier,
#   workers, capture helpers, texture threads, gather threads, program workers in play,
#   the replay's queue's global priority (VkQueueGlobalPriorityKHR: 128 low; 0 none asked, the driver's own. The table's
#   PCs start without frame generation: FG_LEVELS and FGENV below have them with it)
PCS = [
    dict(name="RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads",
         facts=(0x10DE, 0x2204, "NVIDIA_PROPRIETARY", 0, "DISCRETE_GPU", "580.105.08", "NVIDIA GeForce RTX 3090", 0, 0,
                24576, 24000, 32768, 24, 24, 12, 1, 1, 1, 1, 1, 1, 1, 32, 32, 0),
         on="bc_small_runs acquire_ahead inline_greattree_web_loads nv_checkpoints allowance_at_count_rule mirrors split_ub_flush native_float_add "
            "room_in_blocks_rule rtx threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 1, 85, 4, 11000, 3072, 768, 512, 3000, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0)),
    # (an 8 GB card: every large ASTC texture as BC3, the squeeze damped, 12 blocks at the start and the 32 MB blocks)
    dict(name="RTX 4070 Laptop (8 GB), NVIDIA's Windows driver",
         facts=(0x10DE, 0x2860, "NVIDIA_PROPRIETARY", 0, "DISCRETE_GPU", "581.57", "NVIDIA GeForce RTX 4070 Laptop GPU", 1, 0,
                8188, 7400, 16200, 16, 16, 8, 1, 1, 1, 1, 1, 1, 1, 32, 32, 0),
         on="bc_small_runs acquire_ahead inline_greattree_web_loads nv_checkpoints allowance_at_count_rule mirrors split_ub_flush native_float_add "
            "astc_bc_all room_in_blocks_rule squeeze_damped rtx threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 1, 85, 4, 4776, 2047, 616, 462, 925, -1, 256, 12, 32, 16, 97, 3, 6, 4, 8, 6, 4, 0)),
    # (a 4 GB card. The rules that ask the vendor take NVK for NVIDIA's compiler: no invariant positions, no fetch bounds,
    # the GreatTree web's loads inlined; the study doubts each. And it doubts the mirrors' 1365 MB here,
    # a third of the card, where mirror_budget.h argues for 256)
    dict(name="GTX 1650 (4 GB), NVK",
         facts=(0x10DE, 0x1F82, "MESA_NVK", 0, "DISCRETE_GPU", "Mesa 26.0.1", "NVIDIA GeForce GTX 1650 (NVK TU117)", 0, 0,
                4096, 3900, 16000, 8, 8, 4, 0, 1, 0, 0, 0, 1, 1, 32, 32, 0),
         on="acquire_ahead inline_greattree_web_loads dma_buf_imports allowance_at_count_rule mirrors split_ub_flush "
            "small_vram_textures astc_bc_all room_in_blocks_rule squeeze_damped dlss_cnn threaded_auto_render "
            "threaded_auto_recorder drop_modules_small_ram",
         num=(0, 0, 0, 1, 85, 4, 2200, 1365, 325, 243, 487, 32, 128, 10, 32, 16, 97, 1, 2, 2, 4, 4, 2, 0)),
    # (Navi 22: task + mesh draws on the compute fallback, and with it the retry without the optimizer)
    dict(name="RX 6700 XT, AMD's Windows driver (RDNA 2 compiler)",
         facts=(0x1002, 0x73DF, "AMD_PROPRIETARY", 0x800161, "DISCRETE_GPU", "26.10.1 " + AMD_OLD, "AMD Radeon RX 6700 XT", 1, 0,
                12272, 11500, 32600, 12, 12, 6, 1, 1, 0, 0, 0, 1, 1, 64, 64, 0xFF),
         on="bc_small_runs acquire_ahead fetch_bounds networks_left_out nan_bits mesh_fallback_strict_fmul bc_copy_per_layer gather_offset frag_shuffle_fallback position_invariant mesh_no_optimizer "
            "amd_retry_no_optimizer amd_cloth_no_optimizer fault_gate_serial task_mesh_fallback allowance_at_count_rule "
            "mirrors split_ub_flush warp64 fsr4_tune fsr4_arrays_to_buffer fsr4_compact_builds room_in_blocks_rule threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 2, 0, 4, 7158, 2048, 768, 512, 1437, -1, 256, 24, 64, 32, 97, 4, 4, 4, 6, 6, 3, 0)),
    # (the card has the float add, but no run on AMD has shown it right: the loop. RDNA 4 tries the software matrix
    # multiplies' unrolled forms on AMD's proprietary driver; the study doubts the fragment shuffles' fallback and the
    # unoptimized mesh programs on LLPC, where neither was measured)
    dict(name="RX 9070 XT, AMD's Windows driver (LLPC)",
         facts=(0x1002, 0x7550, "AMD_PROPRIETARY", 0x800161, "DISCRETE_GPU", "26.10.1 (LLPC)", "AMD Radeon RX 9070 XT", 1, 0,
                16304, 15300, 32600, 16, 16, 8, 1, 1, 1, 1, 0, 1, 1, 64, 64, 0xFF),
         on="bc_small_runs acquire_ahead fetch_bounds networks_left_out bc_copy_per_layer gather_offset frag_shuffle_fallback position_invariant mesh_no_optimizer amd_cloth_no_optimizer "
            "fault_gate_serial allowance_at_count_rule mirrors split_ub_flush warp64 mma_unroll_try fsr4_tune fsr4_postpass_wave64 fsr4_compact_builds room_in_blocks_rule rdna4 "
            "threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 2, 0, 4, 11000, 3072, 768, 512, 1912, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0)),
    # (detected by device ID 0x7551 even though the name lacks "RX 9" and "GFX12")
    dict(name="Radeon AI PRO R9700, AMD's Windows driver (LLPC)",
         facts=(0x1002, 0x7551, "AMD_PROPRIETARY", 0x800161, "DISCRETE_GPU", "26.10.1 (LLPC)", "AMD Radeon AI PRO R9700", 1, 0,
                16304, 15300, 32600, 16, 16, 8, 1, 1, 1, 1, 0, 1, 1, 64, 64, 0xFF),
         on="bc_small_runs acquire_ahead fetch_bounds networks_left_out bc_copy_per_layer gather_offset frag_shuffle_fallback position_invariant mesh_no_optimizer amd_cloth_no_optimizer "
            "fault_gate_serial allowance_at_count_rule mirrors split_ub_flush warp64 mma_unroll_try fsr4_tune fsr4_postpass_wave64 fsr4_compact_builds room_in_blocks_rule rdna4 "
            "threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 2, 0, 4, 11000, 3072, 768, 512, 1912, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0)),
    # (AMDGPU-PRO on Linux reports VK_DRIVER_ID_AMD_PROPRIETARY as well: mma_unroll_try follows the proprietary driver ID)
    dict(name="Radeon AI PRO R9700, AMD's proprietary driver on Linux (AMDGPU-PRO)",
         facts=(0x1002, 0x7551, "AMD_PROPRIETARY", 0x800161, "DISCRETE_GPU", "26.10.1 (LLPC)", "AMD Radeon AI PRO R9700", 0, 0,
                16304, 15300, 32600, 16, 16, 8, 1, 1, 1, 1, 0, 1, 1, 64, 64, 0xFF),
         on="acquire_ahead fetch_bounds networks_left_out gather_offset frag_shuffle_fallback position_invariant mesh_no_optimizer "
            "fault_gate_serial dma_buf_imports allowance_at_count_rule mirrors split_ub_flush warp64 mma_unroll_try fsr4_tune room_in_blocks_rule rdna4 "
            "threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 1, 85, 4, 11000, 3072, 768, 512, 1912, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0)),
    # (Compute for its mesh programs, with no Mesa version that ends it, which the study doubts.
    # Corrected: fault_gate_serial is off, as issue 996 is AMD's Windows driver's; by the vendor it was on here)
    dict(name="RX 6800 XT, RADV",
         facts=(0x1002, 0x73BF, "MESA_RADV", 0, "DISCRETE_GPU", "Mesa 26.2.5", "AMD Radeon RX 6800 XT (RADV NAVI21)", 0, 0,
                16368, 16000, 32000, 16, 16, 8, 1, 1, 1, 0, 0, 1, 1, 64, 64, 0xFF),
         on="bc_small_runs acquire_ahead fetch_bounds networks_left_out gather_offset position_invariant dma_buf_imports allowance_at_count_rule mirrors "
            "split_ub_flush warp64 batch_submits mma_unroll_try mma_stage_b_try fsr4_tune room_in_blocks_rule "
            "threaded_auto_render threaded_auto_recorder",
         num=(0, 2, 0, 1, 85, 4, 11000, 3072, 768, 512, 2000, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0)),
    # (RDNA 4 on RADV: no batched submits, the gaps between held submits let its clock drop)
    dict(name="RX 9070 XT, RADV",
         facts=(0x1002, 0x7550, "MESA_RADV", 0, "DISCRETE_GPU", "Mesa 26.2.6", "AMD Radeon RX 9070 XT (RADV GFX1201)", 0, 0,
                16304, 15300, 32600, 16, 16, 8, 1, 1, 1, 0, 0, 1, 1, 64, 64, 0xFF),
         on="acquire_ahead bc_small_runs fetch_bounds networks_left_out gather_offset position_invariant dma_buf_imports allowance_at_count_rule mirrors "
            "split_ub_flush warp64 mma_unroll_try mma_stage_b_try fsr4_tune room_in_blocks_rule rdna4 "
            "threaded_auto_render threaded_auto_recorder",
         num=(0, 2, 0, 1, 85, 4, 11000, 3072, 768, 512, 1912, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0)),
    # (GCN: no batched submits, the phi limit. Its heap is 8192 MB exactly: the small blocks (<= 8 GB) and the large
    # card's 15% of blocks at the start (< 8 GB is the other branch), the two comparators the study names.
    # Corrected: fault_gate_serial is off on RADV. Its compute stages run at 64 lanes only, but RADV compiles and draws the
    # mesh fallback right on the subgroup: no shared warp here, tests/test_gcn_mesh_shared_warp.py)
    dict(name="RX 580 (8 GB), RADV on GCN",
         facts=(0x1002, 0x67DF, "MESA_RADV", 0, "DISCRETE_GPU", "Mesa 26.2.5", "AMD Radeon RX 580 Series (RADV POLARIS10)", 0, 0,
                8192, 8000, 16000, 8, 8, 4, 0, 1, 1, 0, 0, 0, 1, 64, 64, 0),
         on="bc_small_runs acquire_ahead fetch_bounds networks_left_out gather_offset position_invariant dma_buf_imports allowance_at_count_rule mirrors "
            "split_ub_flush warp64 mma_unroll_try fsr4_tune astc_bc_all room_in_blocks_rule squeeze_damped "
            "threaded_auto_render threaded_auto_recorder drop_modules_small_ram",
         num=(0, 2, 50000, 1, 85, 4, 4778, 2048, 666, 500, 1000, -1, 256, 24, 32, 16, 97, 1, 2, 2, 4, 4, 2, 0)),
    # (corrected: batched submits are on. Vega is GFX9, not GCN 1-4: it has 16-bit stage inputs, which is the one
    # definition of GCN (DeviceFacts::radv_gcn); batch_on's own, no stage pinned to 32 lanes and 64-lane waves, took it
    # for GCN and left them off. Nothing was measured on Vega either way. Its CPU here has 8 cores without SMT: Threaded
    # rendering's Auto gives it both threads, as it does 8 threads of 4 cores (the RX 580's, the same count))
    dict(name="RX Vega 64 (8 GB), RADV on GFX9",
         facts=(0x1002, 0x687F, "MESA_RADV", 0, "DISCRETE_GPU", "Mesa 26.2.5", "AMD Radeon RX Vega (RADV VEGA10)", 0, 0,
                8176, 7900, 16000, 8, 8, 8, 0, 1, 1, 0, 0, 1, 1, 64, 64, 0),
         on="bc_small_runs acquire_ahead fetch_bounds networks_left_out gather_offset position_invariant dma_buf_imports allowance_at_count_rule mirrors split_ub_flush "
            "warp64 batch_submits mma_unroll_try fsr4_tune astc_bc_all room_in_blocks_rule squeeze_damped "
            "threaded_auto_render threaded_auto_recorder drop_modules_small_ram",
         num=(0, 2, 0, 1, 85, 4, 4769, 2044, 658, 493, 987, -1, 256, 12, 32, 16, 97, 1, 2, 2, 4, 4, 2, 0)),
    # (no mirrors, so 16 MB chunks; the mirrors' budget is worked out all the same, by the heap. Uniform updates are still
    # written at each part's end and no snapshot is taken, which the study doubts for every GPU without mirrors.
    # Corrected: fault_gate_serial is off on RADV. Its 4 cores and 8 threads: Threaded rendering's Auto by the 4 cores is the
    # render thread and the recorder thread, which the menu then turns off all the same, as the pools have no mirrors)
    dict(name="Steam Deck (LCD), RADV",
         facts=(0x1002, 0x163F, "MESA_RADV", 0, "INTEGRATED_GPU", "Mesa 25.1.0", "AMD Custom GPU 0405 (RADV VANGOGH)", 0, 1,
                7168, 6800, 14800, 8, 8, 4, 1, 1, 1, 0, 0, 1, 1, 64, 64, 0xFF),
         on="bc_small_runs acquire_ahead fetch_bounds networks_left_out gather_offset position_invariant dma_buf_imports allowance_at_count_rule "
            "split_ub_flush warp64 batch_submits mma_unroll_try mma_stage_b_try fsr4_tune gpu_clock_peak readback_late_newest small_vram_textures astc_bc_all "
            "squeeze_damped linux_hold_caps_budget threaded_auto_render threaded_auto_recorder drop_modules_small_ram",
         num=(0, 2, 0, 1, 85, 16, 2560, 1792, 566, 425, 512, -1, 256, 0, 32, 16, 90, 1, 2, 2, 4, 4, 2, 0)),
    # (corrected, twice: mesh_mode is Automatic (0), so its own mesh shaders, as the deadlock of issue 2245 is RADV's and
    # the rule now asks for RADV; "AMD off Windows" gave AMDVLK Compute. And fault_gate_serial is off, as on RADV.
    # LLPC's task and mesh programs still go unoptimized here, which the study doubts)
    dict(name="RX 6800, AMDVLK",
         facts=(0x1002, 0x73BF, "AMD_OPEN_SOURCE", 0, "DISCRETE_GPU", "2025.Q2.1 (LLPC)", "AMD Radeon RX 6800", 0, 0,
                16368, 16000, 32000, 12, 12, 6, 1, 1, 0, 0, 0, 1, 1, 64, 64, 0xFF),
         on="acquire_ahead fetch_bounds networks_left_out gather_offset position_invariant mesh_no_optimizer dma_buf_imports "
            "allowance_at_count_rule mirrors split_ub_flush warp64 fsr4_tune room_in_blocks_rule "
            "threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 1, 85, 4, 11000, 3072, 768, 512, 2000, -1, 256, 24, 64, 32, 97, 5, 4, 4, 6, 6, 3, 0)),
    # (4 threads beside an integrated GPU: Auto's 33%. It reports the float add, but its family is not on the list. The
    # part split before a plain draw is on though it has no mesh shaders, which the study doubts)
    dict(name="UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver",
         facts=(0x8086, 0x9A78, "INTEL_PROPRIETARY_WINDOWS", INTEL | 7088, "INTEGRATED_GPU", "101.7088", "Intel(R) UHD Graphics", 1, 0,
                8100, 7402, 16100, 4, 4, 2, 0, 1, 1, 0, 0, 1, 1, 32, 32, 0xFF),
         on="acquire_ahead fetch_bounds networks_left_out gather_offset position_invariant intel_compile_gate compute_builds_serial pcache_fetch_lock "
            "split_before_draw allowance_at_count_rule ub_snapshot small_vram_textures astc_bc_all squeeze_damped "
            "auto_render_third native_zstd_keep_core",
         num=(64, 0, 0, 2, 0, 16, 2560, 2025, 616, 462, 512, -1, 256, 0, 32, 16, 90, 1, 2, 2, 2, 2, 2, 0)),
    # (Lunar Lake's Arc 140V, the facts its log gives. No margin on the colour passes' EQUAL: with the game's EQUAL the
    # ground has no holes in Forest Village, and the margin's LESS_OR_EQUAL drew the ivy's, leaves' and grass's whole quads)
    dict(name="Arc 140V (Core Ultra 7 258V, Lunar Lake), Intel's Windows driver 101.8991",
         facts=(0x8086, 0x64A0, "INTEL_PROPRIETARY_WINDOWS", INTEL | 8991, "INTEGRATED_GPU", "101.8991", "Intel(R) Arc(TM) 140V GPU (16GB)",
                1, 0, 18409, 17641, 32297, 8, 8, 8, 1, 1, 1, 1, 0, 1, 1, 32, 32, 0xE0),
         on="acquire_ahead fetch_bounds networks_left_out gather_offset position_invariant intel_compile_gate compute_builds_serial "
            "pcache_fetch_lock split_before_draw allowance_at_count_rule ub_snapshot native_float_add astc_bc_all "
            "threaded_auto_render threaded_auto_recorder native_zstd_keep_core",
         num=(0, 0, 0, 2, 0, 16, 4096, 3072, 768, 512, 512, -1, 256, 0, 64, 32, 90, 1, 2, 2, 4, 4, 2, 0)),
    # (Battlemage from 101.9154: side by side, so no gate, and the float add; equal_depth_bias stays 0 so alpha-tested
    # Z-prepass cutouts do not render opaque. Compute builds stay one at a time though the gate is open, which the study
    # doubts and a B580 would have to say)
    dict(name="Arc B580, Intel's Windows driver 101.9154",
         facts=(0x8086, 0xE20B, "INTEL_PROPRIETARY_WINDOWS", INTEL | 9154, "DISCRETE_GPU", "101.9154", "Intel(R) Arc(TM) B580 Graphics",
                1, 0, 12216, 11600, 32500, 20, 20, 14, 1, 1, 1, 0, 0, 1, 1, 32, 32, 0xFF),
         on="acquire_ahead fetch_bounds networks_left_out gather_offset position_invariant compute_builds_serial pcache_fetch_lock split_before_draw "
            "allowance_at_count_rule mirrors ub_snapshot split_ub_flush native_float_add occ_copy intel_side_by_side_auto "
            "room_in_blocks_rule threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 2, 0, 4, 7126, 2048, 768, 512, 1450, -1, 256, 24, 64, 32, 97, 4, 6, 4, 8, 6, 4, 0)),
    # (Battlemage Arc B570 on Windows 101.9175: equal_depth_bias stays 0 so Z-prepass alpha cutouts do not render opaque)
    dict(name="Arc B570, Intel's Windows driver 101.9175",
         facts=(0x8086, 0xE20C, "INTEL_PROPRIETARY_WINDOWS", INTEL | 9175, "DISCRETE_GPU", "101.9175", "Intel(R) Arc(TM) B570 Graphics",
                1, 0, 10074, 9305, 16311, 12, 12, 6, 1, 1, 1, 0, 0, 1, 1, 32, 32, 0xFF),
         on="acquire_ahead fetch_bounds networks_left_out gather_offset position_invariant compute_builds_serial pcache_fetch_lock split_before_draw "
            "allowance_at_count_rule mirrors ub_snapshot split_ub_flush native_float_add occ_copy intel_side_by_side_auto "
            "room_in_blocks_rule threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 2, 0, 4, 5876, 2048, 768, 512, 1163, -1, 256, 24, 64, 32, 97, 3, 4, 4, 6, 6, 3, 0)),
    # (an Arc A card: the gate, and the loop for float adds, which the study doubts on Intel's Windows driver)
    dict(name="Arc A750, Intel's Windows driver 101.9175",
         facts=(0x8086, 0x56A1, "INTEL_PROPRIETARY_WINDOWS", INTEL | 9175, "DISCRETE_GPU", "101.9175", "Intel(R) Arc(TM) A750 Graphics",
                1, 0, 8128, 7700, 16200, 12, 12, 6, 1, 1, 1, 0, 0, 1, 1, 32, 32, 0xFF),
         on="acquire_ahead fetch_bounds networks_left_out gather_offset position_invariant intel_compile_gate compute_builds_serial pcache_fetch_lock "
            "split_before_draw allowance_at_count_rule mirrors ub_snapshot split_ub_flush occ_copy astc_bc_all "
            "room_in_blocks_rule squeeze_damped threaded_auto_render threaded_auto_recorder",
         num=(64, 0, 0, 2, 0, 4, 4741, 2032, 641, 481, 962, -1, 256, 12, 32, 16, 97, 3, 4, 4, 6, 6, 3, 0)),
    # (corrected: compute_builds_serial is off, as issue 496 is the compiler of Intel's Windows driver; by the vendor it
    # was on here. No equal-depth margin either: the game's EQUAL holds on Mesa's compiler (Iris Xe, Mesa 26.2.7:
    # HillVillage, the VolcanoPeak gate and trail without a hole), and the margin's LESS_OR_EQUAL let the terrain draw
    # in front of the canyon's rocks on VolcanoPeak Trail, a flat wall where the depth pass had none. The part split
    # still asks the vendor and reaches Mesa's driver: its site names no driver, so a run on ANV has to say, and the
    # study doubts it)
    dict(name="Iris Xe, ANV",
         facts=(0x8086, 0x9A49, "INTEL_OPEN_SOURCE_MESA", 0, "INTEGRATED_GPU", "Mesa 26.0.1", "Mesa Intel(R) Xe Graphics (TGL GT2)", 0, 0,
                11850, 10000, 15800, 8, 8, 4, 0, 1, 1, 0, 0, 1, 1, 32, 32, 0xFF),
         on="acquire_ahead fetch_bounds networks_left_out gather_offset position_invariant split_before_draw dma_buf_imports "
            "allowance_at_count_rule ub_snapshot mesh_shared_warp global_table_loop small_vram_textures astc_bc_all linux_hold_caps_budget "
            "threaded_auto_render threaded_auto_recorder drop_modules_small_ram native_zstd_keep_core",
         num=(0, 0, 20000, 1, 85, 16, 2560, 2048, 768, 512, 512, -1, 256, 0, 64, 32, 90, 1, 2, 2, 4, 4, 2, 0)),
    # (neither discrete nor integrated: no mirrors, yet a dedicated card's budgets, blocks at the start and 97% line.
    # The study doubts it: the two tests are not a partition)
    dict(name="llvmpipe",
         facts=(0x10005, 0, "MESA_LLVMPIPE", 0, "CPU", "Mesa 26.0.1 (LLVM 20.1.8)", "llvmpipe (LLVM 20.1.8, 256 bits)", 0, 0,
                32000, 25600, 32000, 16, 16, 8, 0, 1, 0, 0, 0, 1, 1, 8, 8, 0),
         on="acquire_ahead fetch_bounds networks_left_out position_invariant dma_buf_imports allowance_at_count_rule split_ub_flush room_in_blocks_rule "
            "threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 1, 85, 16, 11000, 3072, 768, 512, 3200, -1, 256, 24, 64, 32, 97, 1, 6, 4, 8, 6, 4, 0)),
    # (a 6 GB card: the small spares and staging, the CNN model. The study doubts its 1700 MB of mirrors, set before
    # mirror_budget.h's rule is reached)
    dict(name="RTX 3060 Laptop (6 GB), NVIDIA's Windows driver",
         facts=(0x10DE, 0x2520, "NVIDIA_PROPRIETARY", 0, "DISCRETE_GPU", "581.57", "NVIDIA GeForce RTX 3060 Laptop GPU", 1, 0,
                6144, 5700, 16200, 16, 16, 8, 1, 1, 1, 1, 1, 1, 1, 32, 32, 0),
         on="bc_small_runs acquire_ahead inline_greattree_web_loads nv_checkpoints allowance_at_count_rule mirrors split_ub_flush native_float_add "
            "astc_bc_all room_in_blocks_rule squeeze_damped dlss_cnn rtx "
            "threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 1, 85, 4, 3584, 1700, 475, 356, 712, 32, 128, 12, 32, 16, 97, 2, 6, 4, 8, 6, 4, 0)),
    dict(name="RTX 4090 (24 GB), NVIDIA's Windows driver",
         facts=(0x10DE, 0x2684, "NVIDIA_PROPRIETARY", 0, "DISCRETE_GPU", "581.57", "NVIDIA GeForce RTX 4090", 1, 0,
                24564, 23500, 65000, 32, 32, 16, 1, 1, 1, 1, 1, 1, 1, 32, 32, 0),
         on="bc_small_runs acquire_ahead inline_greattree_web_loads nv_checkpoints allowance_at_count_rule mirrors split_ub_flush native_float_add "
            "room_in_blocks_rule rtx threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 1, 85, 4, 11000, 3072, 768, 512, 2937, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0)),
    # (Polaris on AMD's Windows driver, Claysong issue 2520: alpha-to-coverage in the pipeline, the BC arrays without cube
    # compatibility; no mesh shaders)
    dict(name="RX 580 2048SP (8 GB), AMD's Windows driver (GCN)",
         facts=(0x1002, 0x6FDF, "AMD_PROPRIETARY", 0x800117, "DISCRETE_GPU", "26.5.2 " + AMD_OLD, "AMD Radeon RX 580 2048SP", 1, 0,
                8176, 7378, 16300, 12, 12, 6, 0, 1, 0, 0, 0, 1, 1, 64, 64, 0),
         on="bc_small_runs acquire_ahead fetch_bounds networks_left_out nan_bits mesh_fallback_strict_fmul bc_copy_per_layer a2c_in_pipeline "
            "bc_array_no_cube gather_offset frag_shuffle_fallback position_invariant mesh_no_optimizer mesh_shared_warp amd_cloth_no_optimizer "
            "fault_gate_serial allowance_at_count_rule mirrors split_ub_flush warp64 fsr4_tune fsr4_arrays_to_buffer fsr4_compact_builds astc_bc_all "
            "room_in_blocks_rule squeeze_damped threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 2, 0, 4, 4769, 2044, 614, 461, 922, -1, 256, 12, 32, 16, 97, 1, 4, 4, 6, 6, 3, 0)),
    # (no mesh shaders: Minimum, and no task + mesh fallback to choose)
    dict(name="RX 5700 (8 GB), AMD's Windows driver (RDNA 1 compiler)",
         facts=(0x1002, 0x731F, "AMD_PROPRIETARY", 0x800161, "DISCRETE_GPU", "25.9.1 " + AMD_OLD, "AMD Radeon RX 5700", 1, 0,
                8176, 7378, 16300, 12, 12, 6, 0, 1, 0, 0, 0, 1, 1, 64, 64, 0x20),
         on="bc_small_runs acquire_ahead fetch_bounds networks_left_out nan_bits mesh_fallback_strict_fmul bc_copy_per_layer gather_offset frag_shuffle_fallback position_invariant mesh_no_optimizer "
            "amd_cloth_no_optimizer fault_gate_serial allowance_at_count_rule mirrors split_ub_flush warp64 fsr4_tune fsr4_arrays_to_buffer fsr4_compact_builds "
            "astc_bc_all room_in_blocks_rule squeeze_damped threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 2, 0, 4, 4769, 2044, 614, 461, 922, -1, 256, 12, 32, 16, 97, 1, 4, 4, 6, 6, 3, 0)),
    # (ASTC on the GPU in bounded chunks: 4,096 MB cap for 32 GB RAM; RX_VK_ASTC_CPU=1 raises it to 7,162 MB. The process may
    # use 8 of the PC's 24 threads: the workers go by the 24, Threaded rendering's Auto by the 4 cores of those 8 (both
    # threads), which the study names as two ways of counting)
    dict(name="Ryzen 9 7900X's graphics (32 GB), AMD's Windows driver, on 8 of 24 threads",
         facts=(0x1002, 0x164E, "AMD_PROPRIETARY", 0x800161, "INTEGRATED_GPU", "26.10.1 " + AMD_OLD, "AMD Radeon(TM) Graphics", 1, 0,
                16300, 10232, 32600, 24, 8, 4, 1, 1, 0, 0, 0, 1, 1, 64, 64, 0xFF),
         on="bc_small_runs acquire_ahead fetch_bounds networks_left_out nan_bits mesh_fallback_strict_fmul bc_copy_per_layer gather_offset frag_shuffle_fallback position_invariant mesh_no_optimizer "
            "amd_cloth_no_optimizer fault_gate_serial allowance_at_count_rule split_ub_flush warp64 fsr4_tune fsr4_arrays_to_buffer fsr4_compact_builds "
            "astc_bc_all threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 2, 0, 16, 4096, 3072, 768, 512, 512, -1, 256, 0, 64, 32, 90, 1, 6, 4, 8, 6, 4, 0)),
    # (Krackan Point gfx1152: native mesh and native float atomics from 0x8001a0 on Windows)
    dict(name="Radeon 860M (0x1002:0x1114), AMD's Windows driver 26.10.1 (LLPC)",
         facts=(0x1002, 0x1114, "AMD_PROPRIETARY", 0x8001a0, "INTEGRATED_GPU", "26.10.1 (LLPC)", "AMD Radeon(TM) 860M Graphics", 1, 0,
                6144, 12288, 26283, 16, 16, 8, 1, 1, 1, 1, 0, 1, 1, 64, 64, 0xF0),
         on="bc_small_runs acquire_ahead fetch_bounds networks_left_out bc_copy_per_layer gather_offset frag_shuffle_fallback position_invariant mesh_no_optimizer "
            "amd_cloth_no_optimizer fault_gate_serial allowance_at_count_rule split_ub_flush native_float_add warp64 fsr4_tune fsr4_postpass_wave64 fsr4_compact_builds "
            "astc_bc_all dlss_cnn threaded_auto_render threaded_auto_recorder",
         num=(0, 0, 0, 2, 0, 16, 4096, 1700, 768, 512, 512, -1, 256, 0, 32, 16, 90, 1, 6, 4, 8, 6, 4, 0)),
]

# The switches (device_policy_env). The fields a switch can set, in the Sw enum's order (its bit in set_by_switch), and what
# else the cases look at: the import chunk (which follows the mirrors) and the texture budget (which follows astc_on_cpu)
SW = ["astc_on_cpu", "batch_submits", "compute_builds_serial", "pcache_fetch_lock", "split_before_draw", "ub_snapshot",
      "split_ub_flush", "occ_copy", "mirrors", "fsr4_tune", "position_invariant", "equal_depth_bias", "cap_spare_max",
      "staging_keep", "workers", "acquire_ahead", "mesh_fallback_strict_fmul", "bc_copy_per_layer",
      "a2c_in_pipeline", "replay_queue_priority", "fetch_bounds", "nan_bits", "gather_offset"]
# (the settings device_policy_settings reads, by key: its choices (0 Auto, 1 Off, 2 On; the two that only turn their rule
# off: 0 Auto, 1 Off) and its numbers (0 Auto). A case's lower-case keys are these, its upper-case ones switches)
SETTINGS = ["buffer_mirrors", "split_ub_flush", "ub_snapshot", "batch_submits", "compute_builds_serial", "pcache_fetch_lock",
            "split_before_draw", "occlusion_copy", "acquire_ahead", "mesh_strict_fmul", "bc_copy_per_layer", "a2c_in_pipeline",
            "fsr4_tune", "position_invariant", "capture_spare_mb", "staging_keep_mb", "background_workers", "fetch_bounds",
            "nan_bits", "gather_offset", "equal_depth_bias"]
NUMBER_SETTINGS = {"capture_spare_mb", "staging_keep_mb", "background_workers", "equal_depth_bias"}
ENV_FIELDS = SW + ["import_chunk_mb", "texture_budget"]


def case_sets(environment):
    """A case's environment and settings as the fixture's statements: its switches (upper case) into env, its settings
    (lower case, SETTINGS) into settings, both cleared first"""
    out = "env.clear(); settings = LsSettings{};"
    for k, v in environment.items():
        out += (' settings.%s = %d;' % (k, v)) if k.islower() else (' env["%s"] = "%s";' % (k, v))
    return out


def shown(key, value):
    """How the notes name a setting's or a switch's value: a choice's name, a number, a switch's text"""
    if not key.islower():
        return value
    if key in NUMBER_SETTINGS:
        return str(max(1, min(value, 16 if key == "background_workers" else 10000 if key == "equal_depth_bias" else 8192)))
    return {1: "Off", 2: "On"}.get(value, "?")
GCN_WIN = "RX 580 2048SP (8 GB), AMD's Windows driver (GCN)"
NVIDIA, RADV, B580, UHD, AMD_WIN, RAPHAEL, SMALL = (
    "RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads", "RX 6800 XT, RADV", "Arc B580, Intel's Windows driver 101.9154",
    "UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver", "RX 6700 XT, AMD's Windows driver (RDNA 2 compiler)",
    "Ryzen 9 7900X's graphics (32 GB), AMD's Windows driver, on 8 of 24 threads", "RTX 3060 Laptop (6 GB), NVIDIA's Windows driver")
# Each: the PC, the environment, the fields that differ from the PC's defaults (PCS), the fields marked as set by a switch,
# and the switches whose value must be named as ignored. "was": what the value did before the one rule
ENV = [
    (NVIDIA, {}, {}, [], []),
    # a choice: 0 Auto (the PC's default), 1 Off, 2 On; a value no choice has is Auto
    (NVIDIA, {"batch_submits": 2}, {"batch_submits": 1}, ["batch_submits"], []),
    (RADV, {"batch_submits": 1}, {"batch_submits": 0}, ["batch_submits"], []),
    (RADV, {"batch_submits": 0}, {}, [], []),
    (RADV, {"batch_submits": 3}, {}, [], []),
    (NVIDIA, {"compute_builds_serial": 2}, {"compute_builds_serial": 1}, ["compute_builds_serial"], []),
    (UHD, {"compute_builds_serial": 1}, {"compute_builds_serial": 0}, ["compute_builds_serial"], []),
    (UHD, {"compute_builds_serial": 0}, {}, [], []),
    (AMD_WIN, {"mesh_strict_fmul": 1}, {"mesh_fallback_strict_fmul": 0}, ["mesh_fallback_strict_fmul"], []),
    (NVIDIA, {"mesh_strict_fmul": 2}, {"mesh_fallback_strict_fmul": 1}, ["mesh_fallback_strict_fmul"], []),
    (AMD_WIN, {"bc_copy_per_layer": 1}, {"bc_copy_per_layer": 0}, ["bc_copy_per_layer"], []),
    (AMD_WIN, {"bc_copy_per_layer": 0}, {}, [], []),
    (NVIDIA, {"bc_copy_per_layer": 2}, {"bc_copy_per_layer": 1}, ["bc_copy_per_layer"], []),
    (GCN_WIN, {"a2c_in_pipeline": 1}, {"a2c_in_pipeline": 0}, ["a2c_in_pipeline"], []),
    (GCN_WIN, {"a2c_in_pipeline": 0}, {}, [], []),
    (AMD_WIN, {"a2c_in_pipeline": 2}, {"a2c_in_pipeline": 1}, ["a2c_in_pipeline"], []),
    (NVIDIA, {"pcache_fetch_lock": 2, "split_before_draw": 2, "ub_snapshot": 2},
     {"pcache_fetch_lock": 1, "split_before_draw": 1, "ub_snapshot": 1}, ["pcache_fetch_lock", "split_before_draw", "ub_snapshot"], []),
    (B580, {"pcache_fetch_lock": 1, "split_before_draw": 1, "ub_snapshot": 1, "occlusion_copy": 1},
     {"pcache_fetch_lock": 0, "split_before_draw": 0, "ub_snapshot": 0, "occ_copy": 0},
     ["pcache_fetch_lock", "split_before_draw", "ub_snapshot", "occ_copy"], []),
    (B580, {"pcache_fetch_lock": 0, "split_before_draw": 0, "ub_snapshot": 0, "occlusion_copy": 0}, {}, [], []),
    (NVIDIA, {"occlusion_copy": 2}, {"occ_copy": 1}, ["occ_copy"], []),
    # the mirrors, and what follows them: the import chunk, and on Intel the uniform updates at each part's end
    (NVIDIA, {"buffer_mirrors": 1}, {"mirrors": 0, "import_chunk_mb": 16}, ["mirrors"], []),
    (B580, {"buffer_mirrors": 1}, {"mirrors": 0, "import_chunk_mb": 16, "split_ub_flush": 0}, ["mirrors"], []),
    (B580, {"buffer_mirrors": 1, "split_ub_flush": 2}, {"mirrors": 0, "import_chunk_mb": 16}, ["mirrors", "split_ub_flush"], []),
    (UHD, {"buffer_mirrors": 2}, {"mirrors": 1, "import_chunk_mb": 4, "split_ub_flush": 1}, ["mirrors"], []),
    (UHD, {"split_ub_flush": 2}, {"split_ub_flush": 1}, ["split_ub_flush"], []),
    (NVIDIA, {"split_ub_flush": 1}, {"split_ub_flush": 0}, ["split_ub_flush"], []),
    (NVIDIA, {"split_ub_flush": 0}, {}, [], []),
    # the two that only turn their rule off (0 Auto, 1 Off; 2 is no value of theirs: Auto)
    (AMD_WIN, {"fsr4_tune": 1}, {"fsr4_tune": 0}, ["fsr4_tune"], []),
    (AMD_WIN, {"fsr4_tune": 2}, {}, [], []),
    (NVIDIA, {"fsr4_tune": 2}, {}, [], []),                                            # (never on off AMD's GPUs)
    (AMD_WIN, {"position_invariant": 1}, {"position_invariant": 0}, ["position_invariant"], []),
    (AMD_WIN, {"position_invariant": 2}, {}, [], []),
    (AMD_WIN, {"position_invariant": 0}, {}, [], []),
    # numbers: 0 Auto, else the value held to the range
    (NVIDIA, {"background_workers": 1}, {"workers": 1}, ["workers"], []),
    (NVIDIA, {"background_workers": 16}, {"workers": 16}, ["workers"], []),
    (NVIDIA, {"background_workers": 17}, {"workers": 16}, ["workers"], []),
    (NVIDIA, {"background_workers": 0}, {}, [], []),
    (NVIDIA, {"background_workers": -3}, {}, [], []),
    (SMALL, {"capture_spare_mb": 65}, {"cap_spare_max": 64}, ["cap_spare_max"], []),
    (SMALL, {"capture_spare_mb": 1}, {"cap_spare_max": -1}, ["cap_spare_max"], []),   # (the old 0: no limit)
    (SMALL, {"capture_spare_mb": 0}, {}, [], []),
    (SMALL, {"staging_keep_mb": 257}, {"staging_keep": 256}, ["staging_keep"], []),
    (SMALL, {"staging_keep_mb": 1}, {"staging_keep": 0}, ["staging_keep"], []),
    (SMALL, {"staging_keep_mb": 0}, {}, [], []),
    # acquire ahead: on by default with every driver; Off turns it off, On marks it set (the A/B runs' On)
    (AMD_WIN, {"acquire_ahead": 1}, {"acquire_ahead": 0}, ["acquire_ahead"], []),
    (AMD_WIN, {"acquire_ahead": 2}, {}, ["acquire_ahead"], []),
    (AMD_WIN, {"acquire_ahead": 0}, {}, [], []),
    (NVIDIA, {"acquire_ahead": 1}, {"acquire_ahead": 0}, ["acquire_ahead"], []),
    (SMALL, {"acquire_ahead": 2}, {}, ["acquire_ahead"], []),
    (RADV, {"acquire_ahead": 1}, {"acquire_ahead": 0}, ["acquire_ahead"], []),
    (UHD, {"acquire_ahead": 1}, {"acquire_ahead": 0}, ["acquire_ahead"], []),
    # the translation's three fixes, either way on any GPU
    (NVIDIA, {"fetch_bounds": 2, "nan_bits": 2, "gather_offset": 2}, {"fetch_bounds": 1, "nan_bits": 1, "gather_offset": 1},
     ["fetch_bounds", "nan_bits", "gather_offset"], []),
    (AMD_WIN, {"fetch_bounds": 1, "gather_offset": 1}, {"fetch_bounds": 0, "gather_offset": 0}, ["fetch_bounds", "gather_offset"], []),
    (AMD_WIN, {"fetch_bounds": 0, "nan_bits": 0, "gather_offset": 0}, {}, [], []),
    # the switches still: ASTC on the CPU (a kill switch), by the one rule
    (RAPHAEL, {"RX_VK_ASTC_CPU": "1"}, {"astc_on_cpu": 1, "texture_budget": 7162}, ["astc_on_cpu"], []),
    (RAPHAEL, {"RX_VK_ASTC_CPU": "0"}, {}, ["astc_on_cpu"], []),
    (RAPHAEL, {"RX_VK_ASTC_CPU": ""}, {}, [], []),                                     # (empty is the default)
    (UHD, {"RX_VK_ASTC_CPU": "1"}, {"astc_on_cpu": 1}, ["astc_on_cpu"], []),           # (<= 16 GB RAM: budget cap stays 2560 MB)
    (NVIDIA, {"RX_VK_ASTC_CPU": "yes"}, {"astc_on_cpu": 1}, ["astc_on_cpu"], []),
    (NVIDIA, {"RX_VK_ASTC_CPU": " OFF "}, {}, ["astc_on_cpu"], []),
    # the equal depth bias (equal_depth_bias, once RX_VK_EQ_BIAS): 0 Auto, else whole units plus one (1: off, the old 0)
    (NVIDIA, {"equal_depth_bias": 33}, {"equal_depth_bias": "32"}, ["equal_depth_bias"], []),
    (UHD, {"equal_depth_bias": 1}, {"equal_depth_bias": "0"}, ["equal_depth_bias"], []),
    (UHD, {"equal_depth_bias": 10000}, {"equal_depth_bias": "9999"}, ["equal_depth_bias"], []),
    (UHD, {"equal_depth_bias": 20000}, {"equal_depth_bias": "9999"}, ["equal_depth_bias"], []),   # (held to the range)
    (UHD, {"equal_depth_bias": 0}, {}, [], []),
    (UHD, {"equal_depth_bias": -1}, {}, [], []),
    # the replay's queue's global priority: none asked by default without frame generation at the start (FGENV below has
    # it); the off words ask none, a level's name (any case, spaces around it not counted) asks that level, anything else
    # is ignored
    (SMALL, {"RX_VK_QUEUE_PRIORITY": "0"}, {"replay_queue_priority": 0}, ["replay_queue_priority"], []),
    (SMALL, {"RX_VK_QUEUE_PRIORITY": "off"}, {"replay_queue_priority": 0}, ["replay_queue_priority"], []),
    (SMALL, {"RX_VK_QUEUE_PRIORITY": "medium"}, {"replay_queue_priority": 256}, ["replay_queue_priority"], []),
    (SMALL, {"RX_VK_QUEUE_PRIORITY": "low"}, {"replay_queue_priority": 128}, ["replay_queue_priority"], []),
    (SMALL, {"RX_VK_QUEUE_PRIORITY": ""}, {}, [], []),
    (SMALL, {"RX_VK_QUEUE_PRIORITY": "lowest"}, {}, [], ["RX_VK_QUEUE_PRIORITY"]),
    (SMALL, {"RX_VK_QUEUE_PRIORITY": "1"}, {}, [], ["RX_VK_QUEUE_PRIORITY"]),
    (NVIDIA, {"RX_VK_QUEUE_PRIORITY": "low"}, {"replay_queue_priority": 128}, ["replay_queue_priority"], []),
    (RADV, {"RX_VK_QUEUE_PRIORITY": "high"}, {"replay_queue_priority": 512}, ["replay_queue_priority"], []),
    (AMD_WIN, {"RX_VK_QUEUE_PRIORITY": " Low "}, {"replay_queue_priority": 128}, ["replay_queue_priority"], []),
    (UHD, {"RX_VK_QUEUE_PRIORITY": "REALTIME"}, {"replay_queue_priority": 1024}, ["replay_queue_priority"], []),
    # a switch of a rule that still decides at its site is not read here
    (NVIDIA, {"RX_VK_MESH_OPT": "1", "RX_VK_NATIVE_FADD": "0", "RX_VK_VRAM_MB": "1"}, {}, [], []),
]

# Frame generation at the start (DeviceFacts::framegen: the menu's multiplier, 0 off, 1 Auto, 2 to 8 fixed) and the Debug
# tab's Game queue priority row (DeviceFacts::game_queue_low: Off by default, Low). With the row at Off, none is asked on
# any PC, as on main. At Low the replay's queue asks low with NVIDIA's driver on Windows at a fixed 2x or more, measured on
# an RTX 4090 (the game frame's present waited for the replay's work); nothing elsewhere, and nothing with Auto, which was
# not measured. Every PC at these levels, the row at Off and at Low:
FG_LEVELS = (0, 1, 2, 8)
# and with the switch over it: (a PC, frame generation at the start, the row at Low, the switches, the priority, whether
# its switch set it)
RTX4090 = "RTX 4090 (24 GB), NVIDIA's Windows driver"
FGENV = [
    (RTX4090, 2, True, {}, 128, False),
    (RTX4090, 1, True, {}, 0, False),
    (SMALL, 3, True, {}, 128, False),
    (RTX4090, 2, True, {"RX_VK_QUEUE_PRIORITY": "0"}, 0, True),           # (the witness: none asked with frame generation on)
    (RTX4090, 0, True, {"RX_VK_QUEUE_PRIORITY": "low"}, 128, True),       # (low without it)
    (RTX4090, 4, True, {"RX_VK_QUEUE_PRIORITY": "medium"}, 256, True),
    (RTX4090, 2, True, {"RX_VK_QUEUE_PRIORITY": "lowest"}, 128, False),   # (ignored: the row's Low stays)
    (NVIDIA, 2, True, {}, 0, False),                                       # (NVIDIA's Linux driver: not measured)
    (AMD_WIN, 2, True, {}, 0, False),
    # (the row at Off, by default: none asked, the switch over it either way)
    (RTX4090, 2, False, {}, 0, False),
    (SMALL, 8, False, {}, 0, False),
    (RTX4090, 2, False, {"RX_VK_QUEUE_PRIORITY": "low"}, 128, True),
    (RTX4090, 2, False, {"RX_VK_QUEUE_PRIORITY": "off"}, 0, True),
    (RTX4090, 2, False, {"RX_VK_QUEUE_PRIORITY": "lowest"}, 0, False),    # (ignored: the row's Off stays)
]

# The rules at their edges: the fixture's expression, and its value (sizes in whole MB; -1: no limit)
MB = "* policy_rule::kMB"
RULES = [
    ("([](const auto& f) { const auto p = device_policy(f); if constexpr (requires { p.maxwell_bc4_pass_split; }) return (long long)p.maxwell_bc4_pass_split; else return 0LL; }([] { DeviceFacts f{}; f.vendor_id = 0x10DE; f.device_id = 0x13b0; f.driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY; return f; }()))", 1),
    ("([](const auto& f) { const auto p = device_policy(f); if constexpr (requires { p.maxwell_bc4_pass_split; }) return (long long)p.maxwell_bc4_pass_split; else return 0LL; }([] { DeviceFacts f{}; f.vendor_id = 0x10DE; f.device_id = 0x13b0; f.driver_id = VK_DRIVER_ID_MESA_NVK; return f; }()))", 0),
    ("(long long)[] { DeviceFacts f{}; f.device_id = 0x13b0; f.driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY; f.windows = true; return device_policy(f).maxwell_bc4_pass_split; }()", 0),
    ("(long long)[] { DeviceFacts f{}; f.device_id = 0x13b1; f.driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY; return device_policy(f).maxwell_bc4_pass_split; }()", 0),
    ("mbs(policy_rule::cap_spare_max(0))", -1),                       # (allowance not known: no limit)
    ("mbs(policy_rule::cap_spare_max(6656 %s))" % MB, 32),
    ("mbs(policy_rule::cap_spare_max(6656 %s + 1))" % MB, -1),
    ("mbs(policy_rule::staging_keep(0))", 256),
    ("mbs(policy_rule::staging_keep(6656 %s))" % MB, 128),
    ("mbs(policy_rule::staging_keep(6656 %s + 1))" % MB, 256),
    ("(long long)policy_rule::small_vram_textures(4608 %s, false, 0)" % MB, 1),
    ("(long long)policy_rule::small_vram_textures(4608 %s + 1, false, 0)" % MB, 0),
    ("(long long)policy_rule::small_vram_textures(0, false, 0)", 0),
    ("(long long)policy_rule::small_vram_textures(0, true, 16384 %s)" % MB, 1),
    ("(long long)policy_rule::small_vram_textures(0, true, 16384 %s + 1)" % MB, 0),
    ("(long long)policy_rule::small_vram_textures(0, true, 0)", 0),   # (RAM not known: not small by it)
    ("mbs(policy_rule::wb_shadow_cap(0, false))", 512),
    ("mbs(policy_rule::wb_shadow_cap(8000 %s, true))" % MB, 512),
    ("mbs(policy_rule::wb_shadow_cap(2048 %s, true))" % MB, 256),
    ("mbs(policy_rule::wb_shadow_cap(16000 %s, false))" % MB, 2000),
    ("mbs(policy_rule::mirror_budget(0))", 3072),
    ("mbs(policy_rule::mirror_budget(6656 %s))" % MB, 1700),
    ("mbs(policy_rule::mirror_budget(6660 %s))" % MB, 1665),          # (past 6.5 GB: mirror_budget.h's quarter)
    ("mbs(policy_rule::integrated_texture_budget(3000 %s, 0))" % MB, 1024),   # (RAM not known: as 8 GB, the 1 GB floor)
    ("mbs(policy_rule::integrated_texture_budget(512 %s, 32768 %s))" % (MB, MB), 512),   # (never more than the share)
    ("mbs(policy_rule::integrated_texture_budget(6144 %s, 65536 %s))" % (MB, MB), 6144),
    ("mbs(call_integrated_texture_budget(8192 %s, 16384 %s, false))" % (MB, MB), 2560),
    ("mbs(call_integrated_texture_budget(8192 %s, 16384 %s, true))" % (MB, MB), 2560),
    ("mbs(call_integrated_texture_budget(8192 %s, 24576 %s, false))" % (MB, MB), 3584),
    ("mbs(call_integrated_texture_budget(8192 %s, 24576 %s, true))" % (MB, MB), 6144),
    ("mbs(call_integrated_texture_budget(8192 %s, 26283 %s, false))" % (MB, MB), 4096),
    ("mbs(call_integrated_texture_budget(8192 %s, 26283 %s, true))" % (MB, MB), 8192),
    ("mbs(policy_rule::vma_block(8192 %s))" % MB, 32),
    ("mbs(policy_rule::vma_block(8192 %s + 1))" % MB, 64),
    ("mbs(policy_rule::target_block(8192 %s))" % MB, 16),
    ("mbs(policy_rule::target_block(8192 %s + 1))" % MB, 32),
    # (the workers' steps: 2 up to 8 threads, 4 at 15 and 6 at 16, which the study doubts)
    ("(long long)policy_rule::workers(0)", 2),
    ("(long long)policy_rule::workers(8)", 2),
    ("(long long)policy_rule::workers(9)", 3),
    ("(long long)policy_rule::workers(15)", 4),
    ("(long long)policy_rule::workers(16)", 6),
    ("(long long)policy_rule::capture_helpers(11)", 2),
    ("(long long)policy_rule::capture_helpers(12)", 4),
    ("(long long)policy_rule::texture_threads(0)", 1),
    ("(long long)policy_rule::texture_threads(64)", 8),
    ("(long long)policy_rule::texture_gather_threads(64)", 6),
    ("(long long)policy_rule::program_workers_in_play(0, 1)", 1),     # (never more than the process may use)
    ("(long long)policy_rule::program_workers_in_play(24, 24)", 4),
    ("(long long)policy_rule::program_workers_in_play(4, 4)", 2),
    # (the float add's list: NVIDIA's driver; Intel's Windows driver by family, from the driver that was run)
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_NVIDIA_PROPRIETARY, 0x2204, 0, false)", 1),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_MESA_NVK, 0x2204, 0, false)", 0),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x7D55, 101u << 14 | 9175u, true)", 1),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x7D55, 101u << 14 | 9174u, true)", 0),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xE20B, 101u << 14 | 9153u, true)", 0),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xB080, 101u << 14 | 9150u, true)", 1),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xB080, 101u << 14 | 9149u, true)", 0),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x64A0, 101u << 14 | 8991u, true)", 1),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x64A0, 101u << 14 | 8990u, true)", 0),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x56A1, 101u << 14 | 9999u, true)", 0),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA, 0x7D55, 0xFFFFFFFFu, false)", 0),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x1114, 0x8001a0u, true)", 1),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x1114, 0x8001a0u, false)", 0),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x1114, 0x80019fu, true)", 0),
    ("(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x7550, 0xFFFFFFFFu, true)", 0),
    ("(long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.device_id = 0x1114; f.driver_version = 0x8001a0; f.float32_atomic_add = true; f.windows = false; return device_policy(f).native_float_add; }()", 0),
    ("(long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.device_id = 0x1114; f.driver_version = 0x8001a0; f.float32_atomic_add = true; f.windows = true; return device_policy(f).native_float_add; }()", 1),
    # (equal_depth_bias: 0 on discrete Battlemage 0xE2xx and Mesa ANV; 64 on older/integrated Intel Windows families)
    ("(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xE20Cu)", 0),
    ("(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xE20Bu)", 0),
    ("(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x64A0u)", 0),   # (Lunar Lake)
    ("(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x56A1u)", 64),
    ("(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x9A78u)", 64),
    ("(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xB080u)", 64),
    ("(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA, 0x9A49u)", 0),
    ("(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_NVIDIA_PROPRIETARY, 0x2204u)", 0),
    # (DeviceFacts::arch() / amd_win() end-to-end, including AMD proprietary Windows GCN without radv_gcn)
    ("(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67B0; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.amd_win() && !f.radv_gcn() && f.arch() == GpuArch::AmdGcn; }()", 1),
    # (a2c_in_pipeline and bc_array_no_cube: AMD's Windows driver on GCN only, Polaris 20's 0x6FDF included; not RDNA, not RADV on GCN, not another OS)
    ("(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x6FDF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline && p.bc_array_no_cube; }()", 1),
    ("(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline && p.bc_array_no_cube; }()", 1),
    ("(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x73DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline || p.bc_array_no_cube; }()", 0),
    ("(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = false; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline || p.bc_array_no_cube; }()", 0),
    ("(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.windows = false; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline || p.bc_array_no_cube; }()", 0),
    ("(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x73DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.amd_win() && f.rdna2() && !f.rdna3() && !f.rdna4(); }()", 1),
    ("(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x73DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = false; return f.amd_win(); }()", 0),
    ("(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x731F; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.rdna1(); }()", 1),
    ("(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x1114; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.rdna3(); }()", 1),
    ("(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x130F; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.storage_io16 = false; return f.radv_gcn() && f.arch() == GpuArch::AmdGcn; }()", 1),
    # (frame generation at the start: the menu's multiplier, RX_VK_FRAMEGEN=0 keeping it off for the run, and so does a run
    # with no window (the last argument, HOS_HEADLESS); 1 does not turn it on)
    ('(long long)policy_rule::framegen_at_start(3, nullptr, false)', 3),
    ('(long long)policy_rule::framegen_at_start(3, "0", false)', 0),
    ('(long long)policy_rule::framegen_at_start(1, "0", false)', 0),
    ('(long long)policy_rule::framegen_at_start(3, "1", false)', 3),
    ('(long long)policy_rule::framegen_at_start(0, "1", false)', 0),
    ('(long long)policy_rule::framegen_at_start(3, nullptr, true)', 0),
    ('(long long)policy_rule::framegen_at_start(1, nullptr, true)', 0),
    ('(long long)policy_rule::framegen_at_start(3, "1", true)', 0),
    # (whether the replay's queue's level follows frame generation: the Game queue priority row at Low, NVIDIA's Windows
    # driver, its switch unset, frame generation not kept off by RX_VK_FRAMEGEN nor by a run with no window. follows():
    # the row, then replay_priority_follows_framegen's own arguments)
    ("follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false)", 1),
    ('follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "1", false)', 1),
    ('follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "0", false)', 0),
    ("follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, true, nullptr, false)", 0),
    ("follows(true, false, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false)", 0),
    ("follows(true, true, VK_DRIVER_ID_AMD_PROPRIETARY, false, nullptr, false)", 0),
    ("follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, true)", 0),
    ('follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "1", true)', 0),
    ("follows(false, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false)", 0),   # (the row at Off: never)
    ('follows(false, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "1", false)', 0),
    # (why the row's Low asks nothing, low_unused(): 0 it may (low asked, or looked for with frame generation off or at Auto
    # at the start), 1 its switch chooses, 2 not NVIDIA's driver on Windows, 3 frame generation kept off for the run; 0 with
    # the row at Off, nothing to say. Arguments as follows())
    ("low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false)", 0),
    ('low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "1", false)', 0),
    ("low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, true, nullptr, false)", 1),
    ('low_unused(true, false, VK_DRIVER_ID_AMD_PROPRIETARY, true, "0", true)', 1),      # (the switch first)
    ("low_unused(true, false, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false)", 2),
    ("low_unused(true, true, VK_DRIVER_ID_AMD_PROPRIETARY, false, nullptr, false)", 2),
    ("low_unused(true, true, VK_DRIVER_ID_MESA_NVK, false, nullptr, false)", 2),
    ('low_unused(true, false, VK_DRIVER_ID_AMD_PROPRIETARY, false, "0", false)', 2),    # (then the driver)
    ('low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "0", false)', 3),
    ("low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, true)", 3),
    ("low_unused(false, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, true, nullptr, false)", 0),
    ('low_unused(false, false, VK_DRIVER_ID_AMD_PROPRIETARY, false, "0", true)', 0),
    # (one queue's global priority as create_device handles it, queue_step: the level looked for x 8, + 4 looked for only,
    # + 2 asked (chained onto the queue's create info), + 1 frame generation's row takes a restart. Arguments: the level
    # asked, whether it follows frame generation, frame generation's level, whether the family lists the level)
    ("queue_step(128, true, 128, true)", 128 * 8 + 2 + 1),     # (2x at the start: low asked, the row takes a restart)
    ("queue_step(0, true, 128, true)", 128 * 8 + 4 + 1),       # (Off or Auto at the start: low looked for, not asked)
    ("queue_step(0, true, 128, false)", 128 * 8 + 4),          # (and the family without low: no restart either)
    ("queue_step(128, true, 128, false)", 128 * 8),            # (2x, the family without low: not asked, no restart)
    ("queue_step(256, false, 128, true)", 256 * 8 + 2),        # (its switch's medium: asked, frame generation not followed)
    ("queue_step(0, false, 128, true)", 0),                    # (its switch's none)
    ("queue_step(0, false, 0, true)", 0),                      # (a PC whose default does not follow frame generation)
    ("queue_step(1024, false, 128, true)", 1024 * 8 + 2),      # (the presents' own queue's realtime: never follows)
]

FIXTURE = r"""
#include <cstdio>
#include <cstring>
#include <atomic>
#include <map>
#include <string>
#include "device_policy.h"
using namespace mkwvk;
namespace draw_fixture {
struct { DevicePolicy policy; } dev;
struct Program { uint64_t key; };
bool open;
std::string events;
void logf(const char*, ...) {}
void end_pass(int) { if (open) { events += 'E'; open = false; } }
void draw(bool enabled, uint64_t key) {
    dev.policy.maxwell_bc4_pass_split = enabled;
    Program program{key};
    Program* cp = &program;
    int cmd = 0;
@@DRAW_HOOK@@
    if (!open) { events += 'B'; open = true; }
    events += 'D';
}
}
struct D {
    const char* name;
    uint32_t vendor, device;
    VkDriverId driver;
    uint32_t version;
    VkPhysicalDeviceType type;
    const char* info;
    const char* gpu;
    int windows, deck;
    uint64_t vram_mb, allowed_mb, ram_mb;
    unsigned cpus, usable, cores;
    int mesh, bda, fadd, coop, checkpoints, io16, dynamic;
    uint32_t lanes, lanes_max, sg32;
};
static DeviceFacts facts_of(const D& d) {
    DeviceFacts f;
    f.vendor_id = d.vendor, f.device_id = d.device, f.driver_version = d.version;
    f.driver_id = d.driver, f.device_type = d.type, f.driver_info = d.info, f.device_name = d.gpu;
    f.windows = d.windows != 0, f.steam_deck_env = d.deck != 0;
    f.vram_heap = d.vram_mb << 20, f.allowed_at_start = d.allowed_mb << 20, f.ram = d.ram_mb << 20;
    f.cpus_all = d.cpus, f.cpus_usable = d.usable, f.cores_usable = d.cores;
    f.mesh_shader = d.mesh != 0, f.mesh_queries = d.mesh != 0, f.buffer_device_address = d.bda != 0;
    f.float32_atomic_add = d.fadd != 0, f.coop_matrix_ext = d.coop != 0, f.nv_checkpoints_ext = d.checkpoints != 0;
    f.storage_io16 = d.io16 != 0, f.storage_buffer_array_dynamic_indexing = d.dynamic != 0, f.robust_image_access = true;
    f.subgroup_size = d.lanes, f.subgroup_max = d.lanes_max, f.sg32_stages = d.sg32;
    return f;
}
static long long mbs(uint64_t bytes) { return bytes == ~0ull ? -1 : (long long)(bytes >> 20); }
template <class B = bool>
static uint64_t call_integrated_texture_budget(uint64_t share, uint64_t ram, B astc_on_cpu) {
    if constexpr (requires(B cpu) { policy_rule::integrated_texture_budget(share, ram, cpu); }) {
        return policy_rule::integrated_texture_budget(share, ram, astc_on_cpu);
    } else {
        (void)astc_on_cpu;
        return policy_rule::integrated_texture_budget(share, ram);
    }
}
// One queue's global priority as create_device handles it (vk_main.cpp): the level looked for x 8, + 4 where it is only
// looked for, + 2 where it is asked (chained), + 1 where frame generation's row takes a restart
static long long queue_step(uint32_t asked, bool follows, uint32_t framegen_level, bool listed) {
    const policy_rule::QueuePriorityLook l = policy_rule::queue_priority_look(asked, follows, framegen_level);
    return (long long)l.level * 8 + (l.unasked ? 4 : 0) + (policy_rule::queue_priority_chained(l, listed) ? 2 : 0) +
           (policy_rule::queue_priority_restart(l, follows, listed) ? 1 : 0);
}
// Whether the replay's queue's level follows frame generation, the Game queue priority row at Low (row) or Off, where the
// rule takes the row (before it, low followed frame generation on NVIDIA's Windows driver whatever a row said)
template <class R = bool>
static long long follows(R row, bool windows, VkDriverId driver, bool switch_set, const char* env, bool windowless) {
    if constexpr (requires { policy_rule::replay_priority_follows_framegen(row, windows, driver, switch_set, env, windowless); }) {
        return policy_rule::replay_priority_follows_framegen(row, windows, driver, switch_set, env, windowless);
    } else {
        return policy_rule::replay_priority_follows_framegen((R)windows, driver, switch_set, env, windowless);
    }
}
// Why the row's Low asks nothing (policy_rule::game_queue_low_unused, its reason by what it names): 0 none, 1 its switch
// chooses, 2 not NVIDIA's driver on Windows, 3 frame generation kept off for the run, 9 another; -1 with no such rule
static long long low_unused(bool row, bool windows, VkDriverId driver, bool switch_set, const char* env, bool windowless) {
#ifdef NO_LOW_UNUSED
    (void)row, (void)windows, (void)driver, (void)switch_set, (void)env, (void)windowless;
    return -1;
#else
    const char* why = policy_rule::game_queue_low_unused(row, windows, driver, switch_set, env, windowless);
    return !why                                        ? 0
           : std::strstr(why, "RX_VK_QUEUE_PRIORITY") ? 1
           : std::strstr(why, "NVIDIA")               ? 2
           : std::strstr(why, "kept off")             ? 3
                                                       : 9;
#endif
}
// The Game queue priority row at Low, where the facts have it (none before: the PC then asked low as the row's Low does)
template <class F = DeviceFacts>
static void set_row(F& f, bool low) {
    if constexpr (requires(F& g) { g.game_queue_low = low; }) {
        f.game_queue_low = low;
    } else {
        (void)f, (void)low;
    }
}
static void log_block(int k, const DevicePolicy& p, const DeviceFacts& f) {
    device_policy_log(p, f, [&](const char* line) { std::printf("LOG %d %zu %s\n", k, std::strlen(line), line); });
}
static std::map<std::string, std::string> env;   // (a case's environment, in place of the process's)
static LsSettings settings{};   // (a case's settings as the run started: all 0, Auto, but what the case sets)
static const char* get(const char* name) {
    auto it = env.find(name);
    return it == env.end() ? nullptr : it->second.c_str();
}
// The replay's queue's global priority, 0 where the policy has no such field (none asked, the driver's own)
template <class P = DevicePolicy>
static long long queue_priority_of(const P& p) {
    if constexpr (requires(const P& q) { q.replay_queue_priority; }) {
        return (long long)p.replay_queue_priority;
    } else {
        (void)p;
        return 0;
    }
}
// Frame generation at the start, where the facts have it (none before: the PC starts without it)
template <class F = DeviceFacts>
static void set_framegen(F& f, int fg) {
    if constexpr (requires(F& g) { g.framegen = fg; }) {
        f.framegen = fg;
    } else {
        (void)f, (void)fg;
    }
}
// A PC with frame generation at the start and the case's environment over it: the priority, the switches' bits, the block
static void fg_case(int i, const D& d, int fg, bool row) {
    DeviceFacts f = facts_of(d);
    set_framegen(f, fg);
    set_row(f, row);
    DevicePolicy p = device_policy(f);
    device_policy_settings(p, f, settings);
    device_policy_env(p, f, get);
    std::printf("FGENV %d %lld %u\n", i, queue_priority_of(p), (unsigned)p.set_by_switch);
    log_block(2000 + i, p, f);
}
// A PC's policy with the case's environment over it: the fields a switch can set, the bits of those one did, and the notes
static void env_case(int i, const D& d) {
    const DeviceFacts f = facts_of(d);
    DevicePolicy p = device_policy(f);
    device_policy_settings(p, f, settings);
    device_policy_env(p, f, get);
    std::printf("ENV %d astc_on_cpu=%d batch_submits=%d compute_builds_serial=%d pcache_fetch_lock=%d split_before_draw=%d "
                "ub_snapshot=%d split_ub_flush=%d occ_copy=%d mirrors=%d fsr4_tune=%d position_invariant=%d equal_depth_bias=%g "
                "cap_spare_max=%lld staging_keep=%lld workers=%u acquire_ahead=%d mesh_fallback_strict_fmul=%d bc_copy_per_layer=%d a2c_in_pipeline=%d "
                "replay_queue_priority=%lld fetch_bounds=%d nan_bits=%d gather_offset=%d import_chunk_mb=%u texture_budget=%lld set=%u "
                "notes=%s\n",
                i, (int)p.astc_on_cpu, (int)p.batch_submits, (int)p.compute_builds_serial, (int)p.pcache_fetch_lock,
                (int)p.split_before_draw, (int)p.ub_snapshot, (int)p.split_ub_flush, (int)p.occ_copy, (int)p.mirrors, (int)p.fsr4_tune,
                (int)p.position_invariant, (double)p.equal_depth_bias, mbs(p.cap_spare_max), mbs(p.staging_keep), p.workers, (int)p.acquire_ahead,
                (int)p.mesh_fallback_strict_fmul, (int)p.bc_copy_per_layer, (int)p.a2c_in_pipeline, queue_priority_of(p),
                (int)p.fetch_bounds, (int)p.nan_bits, (int)p.gather_offset, (unsigned)p.import_chunk_mb, mbs(p.texture_budget), (unsigned)p.set_by_switch, p.switch_notes);
    if (i == 0 || p.set_by_switch) log_block(1000 + i, p, f);   // (the block with switches set: still six lines under their length)
}
template <class P>
static void print_policy(int k, const P& p) {
    std::printf("POLICY %d", k);
@@PRINTS@@
    std::printf("\n");
}
int main() {
    for (int i = 0; i < 4; ++i) {
        draw_fixture::open = true;
        draw_fixture::events.clear();
        draw_fixture::draw(i != 2, i == 1 ? 0xdc5db6b9f2ab0da2ull : 0xdc5db6b9f2ab0da3ull);
        std::printf("HOOK %d %s\n", i, draw_fixture::events.c_str());
    }
    const D devices[] = {
@@DEVICES@@
    };
    int k = 0;
    for (const D& d : devices) {
        const DeviceFacts f = facts_of(d);
        const DevicePolicy p = device_policy(f);
        print_policy(k, p);
        log_block(k, p, f);
        k++;
    }
    {   // (a driver that says a lot about itself: the lines stay under their length)
        DeviceFacts f = facts_of(devices[0]);
        const std::string wordy(300, 'x');
        f.driver_info = wordy.c_str();
        log_block(-1, device_policy(f), f);
    }
    {   // (a PC nothing is known of: the defaults do not divide by a count or a size that is 0)
        const DeviceFacts none{};
        const DevicePolicy p = device_policy(none);
        std::printf("NONE %d %d %u %lld %lld\n", (int)p.mirrors, p.auto_tier, p.workers, mbs(p.texture_budget), mbs(p.mirror_budget));
    }
    {   // (every setting and switch set at once, the switches with long values: the notes are cut, not overrun)
        env.clear();
        const std::string wordy(200, '9');
        for (const char* name : {"RX_VK_ASTC_CPU", "RX_VK_EQ_BIAS", "RX_VK_QUEUE_PRIORITY"}) env[name] = wordy;
        settings = LsSettings{};
@@ALL_SETTINGS@@
        const DeviceFacts f = facts_of(devices[0]);
        DevicePolicy p = device_policy(f);
        device_policy_settings(p, f, settings);
        device_policy_env(p, f, get);
        std::printf("NOTES %zu\n", std::strlen(p.switch_notes));
        log_block(-2, p, f);
    }
@@ENV@@
    {   // (frame generation at the start and the Game queue priority row: every PC's replay queue's priority by them, no
        // switch set)
        int k = 0;
        for (const D& d : devices) {
            for (int fg : {@@FG_LEVELS@@})
                for (int row : {0, 1}) {
                    DeviceFacts f = facts_of(d);
                    set_framegen(f, fg);
                    set_row(f, row != 0);
                    std::printf("FG %d %d %d %lld\n", k, fg, row, queue_priority_of(device_policy(f)));
                }
            k++;
        }
    }
@@FGENV@@
@@RULES@@
    {   // (the number switch's parser alone)
        double v = 7;
        std::string got;
        const auto say = [&](bool ok) { got += ok ? '1' : '0'; };
        say(policy_rule::parse_decimal("0.5", 10, v));
        say(v == 0.5);
        say(policy_rule::parse_decimal("10", 10, v));
        say(policy_rule::parse_decimal("10.5", 10, v));
        say(policy_rule::parse_decimal(".5", 10, v));
        say(policy_rule::parse_decimal("1.2.3", 10, v));
        say(policy_rule::parse_decimal("-1", 10, v));
        std::printf("PARSE %s\n", got.c_str());
    }
    return 0;
}
"""


def stamp_files(vk):
    """The files of the shader translation's stamp, as the builder lists them (builder/crates/build-compile/src/generated/
    shader_stamp.rs DIRS and FILES): every file of those folders of gpu/vk, and those files"""
    rs = (ROOT / "builder" / "crates" / "build-compile" / "src" / "generated" / "shader_stamp.rs").read_text(encoding="utf-8")
    dirs, files = (re.findall(r'"([^"]+)"', re.search(r"^const %s: \[&str; \d+\] = \[([^\]]*)\]" % k, rs, re.M).group(1))
                   for k in ("DIRS", "FILES"))
    out = [str(Path(d) / f) for top in dirs for d, _, fs in os.walk(vk / top) for f in fs]
    if not out or not files:
        raise SystemExit("FAIL: shader_stamp.rs's DIRS and FILES were not found")
    return sorted(out) + [str(vk / f) for f in files]


def check_source():
    main = (VK / "vk_main.cpp").read_text(encoding="utf-8")
    create = block(main, "bool create_device() {")
    for text, why in (
        ("DeviceFacts& pf = dev.facts;", "the facts are not filled in dev.facts"),
        ("dev.policy = device_policy(pf);", "the policy is not made from the facts"),
        ("pf.driver_info = dev.driver.driverInfo;", "the facts' driverInfo does not point into the device's own copy"),
    ):
        if text not in create:
            raise SystemExit("FAIL: create_device: %s" % why)
    if "pf.cores_usable = usable_cores();" not in create:
        raise SystemExit("FAIL: create_device: the facts' cores are not usable_cores (Threaded rendering's Auto counts by "
                         "them)")
    if not create.index("pf.sg32_stages = dev.sg32_stages;") < create.index("dev.policy = device_policy(pf);") \
            < create.index("device_policy_env(dev.policy, pf,") < create.index("vkCreateDevice(dev.physical, &ci"):
        raise SystemExit("FAIL: create_device: the policy is not made once every fact is filled, then the switches read, "
                         "before the device")
    # (the replay's queue's global priority is the policy's, asked once the switches are read, before the device)
    if not create.index("device_policy_env(dev.policy, pf,") < create.find("dev.policy.replay_queue_priority") \
            < create.index("vkCreateDevice(dev.physical, &ci"):
        raise SystemExit("FAIL: create_device: the replay's queue's global priority is not the policy's, asked after the "
                         "switches are read and before the device")
    # (frame generation at the start is a fact before the policy is made, and once the device is made with the priority it
    # asked by it, the menu's frame generation row takes a restart)
    if not 0 <= create.find('pf.framegen = policy_rule::framegen_at_start(opts.framegen, getenv("RX_VK_FRAMEGEN"), '
                            'env_on("HOS_HEADLESS"));') < create.index("dev.policy = device_policy(pf);"):
        raise SystemExit("FAIL: create_device: frame generation at the start (framegen_at_start: the menu's, RX_VK_FRAMEGEN and a "
                         "run with no window over it) is not in the facts before the policy is made")
    # (and so is the Debug tab's Game queue priority as the run started, RX_VK_QUEUE_PRIORITY over it: Low asks low
    # where the rules let it, Off nothing)
    if not 0 <= create.find("pf.game_queue_low = settings_start().game_queue_priority != 0;") < create.index("dev.policy = device_policy(pf);"):
        raise SystemExit("FAIL: create_device: the Game queue priority (the start's game_queue_priority) is not in the facts "
                         "(game_queue_low) before the policy is made")
    if not create.index("vkCreateDevice(dev.physical, &ci") \
            < create.find("if (fg_restart && menu_row_takes_restart(&opts.framegen)) framegen_hold();"):
        raise SystemExit("FAIL: create_device: the menu's frame generation row is not made to take a restart, where the "
                         "replay's queue's level follows it, once the device is made with it, and frame generation then "
                         "held to the start's kind where the row took one (vk_framegen.cpp framegen_hold)")
    # (the device refused the level and made again without it: the replay's queue at the driver's own, and frame
    # generation's row takes no restart, none having the level. No driver refused it here: the branch runs with
    # tests/test_queue_priority.py's made-up driver, and its text is checked here. A device that failed otherwise with the
    # level asked is made again without it all the same, so both logs come before the two lines, and the retry after them)
    refused_at = create.find("vkCreateDevice refused the queues' global priority")
    failed_at = create.find("vkCreateDevice failed (VkResult %d) with the global priority asked", refused_at)
    remade_at = create.find("made = vkCreateDevice(dev.physical, &ci", refused_at) if refused_at >= 0 else -1
    refused = create[max(refused_at, failed_at):remade_at] if remade_at >= 0 and failed_at >= 0 else ""
    for text in ("dev.policy.replay_queue_priority = 0;", "fg_restart = false;"):
        if text not in refused:
            raise SystemExit("FAIL: create_device: the device made again without the queues' global priority it refused, "
                             "or failed with, does not do without it: no %s after both logs" % text)
    # (each queue's level as the rules above have it: looked for, asked, the row's restart; queue_step's cases. Only the
    # replay's queue, k 0, follows frame generation: the presents' own queue asks its switch's level or none)
    steps = ("policy_rule::replay_priority_follows_framegen(",
             'pf.game_queue_low, pf.windows, pf.driver_id, dev.policy.set(Sw::replay_queue_priority), getenv("RX_VK_FRAMEGEN"),',
             "const bool follows = k == 0 && follows_fg;",
             "policy_rule::queue_priority_look(asked[k], follows, fg_level);",
             "policy_rule::queue_priority_restart(look, follows, in_list);",
             "policy_rule::queue_priority_chained(look, in_list);", "if (restart) fg_restart = true;", "if (!chained) continue;",
             "x.pNext = &queue_priority[k];", "vkCreateDevice(dev.physical, &ci")
    at = [create.find(s) for s in steps]
    if -1 in at:
        raise SystemExit("FAIL: create_device: the queues' global priority is not asked, nor frame generation's row's restart "
                         "taken, by device_policy.h's queue_priority_look, _restart and _chained: no %s" % steps[at.index(-1)])
    if at != sorted(at):
        raise SystemExit("FAIL: create_device: the queues' global priority's steps are out of order: %s" % ", ".join(steps))
    # (corrected: Compute for mesh programs by the driver the deadlock is in, asked before the rule; tests/test_mesh_mode_switch.py)
    if "if (mesh_mode_used == 0 && fadd_driver.driverID == VK_DRIVER_ID_MESA_RADV) mesh_mode_used = 2;" not in create:
        raise SystemExit("FAIL: create_device: Automatic's Compute is not RADV's, as device_policy.h's mesh_mode has it")
    if "device_policy_log(dev.policy, dev.facts," not in main:
        raise SystemExit("FAIL: vk_main.cpp does not log the policy block at the start")
    if main.index("device_policy_log(dev.policy, dev.facts,") < main.index('logf("vk: create_device failed");'):
        raise SystemExit("FAIL: the policy block is logged before the device is made")
    # (the sites that moved read the policy: the rule and the switch are device_policy.h's, and no site reads its switch again)
    sources = {}
    for path, marker, needs in (
        ("vk_texture.cpp", "bool astc_on_cpu() {", ("const bool v = dev.policy.astc_on_cpu;",)),
        ("vk_texture.cpp", "uint32_t bc_small_layers() {", (": dev.policy.bc_small_runs ? kBcLayers : 1u;",)),
        ("vk_texture.cpp", "void bc_encode_into(VkCommandBuffer cmd,", ("if (dev.policy.bc_copy_per_layer &&",)),
        ("vk_texture.cpp", "void texture_frame(uint64_t completed)",
         ("if (dev.policy.set(Sw::staging_keep)) return dev.policy.staging_keep;",
          "return policy_rule::staging_keep(vram_usage(&used, &allowed) ? allowed : 0);",
          # (of what is left of the excess once the pools gave theirs back: the budget's arbiter, account_ask)
          "policy_rule::squeeze_damped(allowed) ? (left / 4) : left;",
          "texture_rule::integrated_bytes(a, device_vram_bytes(), astc_on_cpu())",
          "own = policy_rule::integrated_texture_budget(driver_budget, system_ram, astc_on_cpu());")),
        ("vk_replay.cpp", "bool batch_on() {", ("const bool v = dev.policy.batch_submits;",)),
        ("vk_replay.cpp", "static bool acquire_ahead_on() {",
         ("const bool v = dev.policy.acquire_ahead;", "if (dev.policy.set(Sw::acquire_ahead))")),
        ("vk_replay.cpp", "static bool acquire_ahead_counted() {",
         ("acquire_ahead_on() && dev.policy.set(Sw::acquire_ahead)",)),
        ("vk_replay.cpp", "bool occ_copy_wanted() {", ("return dev.policy.occ_copy;",)),
        ("vk_replay.cpp", "bool part_ends_before_draw() {", ("return dev.policy.split_before_draw;",)),
        ("vk_replay.cpp", "void split_part(VkCommandBuffer& cmd) {", ("const bool part_flush = dev.policy.split_ub_flush;",)),
        ("vk_memory.cpp", "uint64_t cap_spare_max() {",
         ("if (dev.policy.set(Sw::cap_spare_max)) return dev.policy.cap_spare_max;",
          "policy_rule::cap_spare_max(vram_usage(&used, &allowed) ? allowed : 0)")),
        ("vk_memory.cpp", "bool mirror_on() {", ("const int v = dev.policy.mirrors;",)),
        ("vk_draw.cpp", "bool pcache_fetch_lock_on() {", ("static const bool on = dev.policy.pcache_fetch_lock;",)),
        ("vk_draw.cpp", "bool serial_builds_on() {", ("static const bool on = dev.policy.compute_builds_serial;",)),
        ("vk_draw.cpp", "bool ub_snapshot_wanted() {", ("return dev.policy.ub_snapshot;",)),
        ("vk_draw.cpp", "bool prepare_run(", ("std::min(dev.policy.program_workers_in_play, cpus)",)),
        ("vk_coopmat.cpp", "void coopmat_init() {", ("Shader::Backend::SPIRV::position_invariant = dev.policy.position_invariant;",)),
        ("vk_jobs.cpp", "void start() {", ("const unsigned n = dev.policy.workers;",)),
    ):
        text = sources.setdefault(path, (VK / path).read_text(encoding="utf-8"))
        body = block(text, marker)
        for need in needs:
            if need not in body:
                raise SystemExit("FAIL: %s: %s no longer has %s" % (path, marker.split("(")[0].split()[-1], need))
    for path, need in (("vk_fsr4.cpp", "static const bool v = dev.policy.fsr4_tune;"),
                       ("vk_fsr4.cpp", "dev.policy.fsr4_arrays_to_buffer"),
                       ("vk_fsr4.cpp", "dev.policy.fsr4_postpass_wave64"),
                       ("vk_fsr4.cpp", "dev.policy.fsr4_compact_builds"),
                       ("vk_draw.cpp", "static const float eq_bias = dev.policy.equal_depth_bias;"),
                       ("vk_draw.cpp", "q.set_serial(driver_faults_mode() == 2 || dev.policy.fault_gate_serial);"),
                       # (the Intel families' list written once: native_fadd_wanted asks policy_rule's)
                       ("vk_main.cpp", "return policy_rule::native_fadd_listed(driver, device, version, windows);")):
        if need not in sources.setdefault(path, (VK / path).read_text(encoding="utf-8")):
            raise SystemExit("FAIL: %s no longer has %s" % (path, need))
    if "0x7D00u" in main or "0xE200u" in main:
        raise SystemExit("FAIL: vk_main.cpp has the float add's families again: device_policy.h's list is the one")
    if "1536ull << 20" in sources["vk_texture.cpp"]:
        raise SystemExit("FAIL: vk_texture.cpp has the integrated GPUs' RAM table again: device_policy.h's is the one")
    # (the settings device_policy_settings reads are the check's, each a hidden setting of a system mod (the developer mod or
    # an area's settings mod: renderer-, memory-, thread-settings, ...); a switch device_policy_env reads is read nowhere
    # else: one rule for what its values mean; together they set every field of Sw)
    header = (VK / "device_policy.h").read_text(encoding="utf-8")
    by_settings = block(header, "inline void device_policy_settings(")
    keys = re.findall(r'\bs\.([a-z0-9_]+)\b', by_settings)
    if sorted(keys) != sorted(SETTINGS):
        raise SystemExit("FAIL: device_policy_settings reads %s, the check knows %s" % (sorted(keys), sorted(SETTINGS)))
    system_mods = [(ROOT / "game" / "mods" / name / "mod.toml").read_text(encoding="utf-8")
                   for name in ("developer", "renderer-settings", "memory-settings", "thread-settings", "upscaling-settings",
                                "host-settings")]
    for key in keys:
        decl = next((m.split('id = "%s"' % key, 1)[1].split("[[settings]]", 1)[0] for m in system_mods
                     if 'id = "%s"\n' % key in m), "")
        if "hidden = true" not in decl or 'abi = ["renderer"]' not in decl:
            raise SystemExit("FAIL: %s is no hidden setting of a system mod for the renderer" % key)
    env = block(header, "template <class Get> void device_policy_env(")
    switches = sorted(set(re.findall(r'"(RX_VK_[A-Z0-9_]+)"', env)))
    if len(switches) + len(keys) != len(SW):
        raise SystemExit("FAIL: device_policy_env reads %d switches and device_policy_settings %d settings, and the check "
                         "knows %d fields: %s" % (len(switches), len(keys), len(SW), switches))
    for path in sorted(VK.glob("*.cpp")) + sorted(VK.glob("*.h")):
        # (vk_shader.cpp names switches only to hash their text into the translator's stamp: it decides nothing by them)
        if path.name in ("device_policy.h", "vk_shader.cpp"):
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        code = "\n".join(line.split("//")[0] for line in text.splitlines())
        for name in switches:
            if '"%s"' % name in code:
                raise SystemExit("FAIL: %s reads %s itself: device_policy_env does, by the one rule" % (path.name, name))
    # (the header reads the environment through what it is handed only, and it is no file of the translator's stamp: an
    # edit to it must not have every player translate again. The builder's shader_stamp.rs lists the stamp's files)
    if "getenv(" in header:
        raise SystemExit("FAIL: device_policy.h calls getenv: device_policy_env is handed its reader")
    internal = (VK / "vk_internal.h").read_text(encoding="utf-8")
    if "DeviceFacts facts{};" not in internal or "DevicePolicy policy{};" not in internal:
        raise SystemExit("FAIL: vk_internal.h's Device does not hold the facts and the policy")
    # (the translation's own rules are read from the policy by vk_shader.cpp, and by no other file of the stamp. A rule
    # changed in device_policy.h does not change CLAYSONG_SHADER_STAMP, so it reaches the program cache only through the
    # values translator_stamp folds: each field vk_shader.cpp reads is folded there, itself or as the profile's value
    # made from it and its switch)
    folded = {
        "warp64": ("p.warp_size_potentially_larger_than_guest = dev.policy.warp64;",
                   "profile().warp_size_potentially_larger_than_guest ? 1u : 0u"),
        "frag_shuffle_fallback": ("p.has_broken_spirv_fragment_shuffle = dev.policy.frag_shuffle_fallback;",
                                  "profile().has_broken_spirv_fragment_shuffle ? 1u : 0u"),
        "gather_offset": ("p.need_gather_subpixel_offset = dev.policy.gather_offset;",
                          "profile().need_gather_subpixel_offset ? 64u : 0u"),
        "inline_greattree_web_loads": ("vrt.inline_global_128_loads = dev.policy.inline_greattree_web_loads && vsc->key == kDekuWebVertexCode;",
                                  "dev.policy.inline_greattree_web_loads ? 1u : 0u"),
        "networks_left_out": ("(Shader::Backend::SPIRV::mma_software || (dev.policy.networks_left_out && "
                              "!(Shader::Backend::SPIRV::mma_wmma16 && "
                              "Shader::Backend::SPIRV::Wmma16Fits(profile_pinned(uint64_t(wg[0]) * wg[1] * wg[2]), t->program))))",
                              "dev.policy.networks_left_out ? 1u : 0u"),
    }
    for path in stamp_files(VK):
        text = Path(path).read_text(encoding="utf-8", errors="replace")
        if Path(path).name == "device_policy.h":
            raise SystemExit("FAIL: device_policy.h is in the shader translation's stamp")
        if Path(path).name != "vk_shader.cpp":
            if "dev.policy" in text or "dev.facts" in text or '"device_policy.h"' in text:
                raise SystemExit("FAIL: %s is in the shader translation's stamp and uses the device policy: vk_shader.cpp "
                                 "reads it for the translation, and folds what it reads into the stamp" % path)
            continue
        if "dev.facts" in text:
            raise SystemExit("FAIL: vk_shader.cpp reads the device's facts: a rule by them is device_policy.h's")
        stamp = block(text, "uint64_t translator_stamp() {")
        read = sorted(set(re.findall(r"dev\.policy\.(\w+)", text)))
        if read != sorted(folded):
            raise SystemExit("FAIL: vk_shader.cpp reads the policy's %s and the check knows %s: a field the translation reads "
                             "is folded into translator_stamp and named here" % (", ".join(read), ", ".join(sorted(folded))))
        for name, (site, fold) in folded.items():
            if site not in text:
                raise SystemExit("FAIL: vk_shader.cpp no longer has %s" % site)
            if fold not in stamp:
                raise SystemExit("FAIL: translator_stamp does not fold %s (%s): programs made by one PC's rule would be kept "
                                 "for another's" % (name, fold))


def c_row(pc):
    (vendor, device, driver, version, kind, info, gpu, windows, deck, vram, allowed, ram, cpus, usable, cores, mesh, bda, fadd,
     coop, checkpoints, io16, dynamic, lanes, lanes_max, sg32) = pc["facts"]
    return ('        {"%s", 0x%X, 0x%X, VK_DRIVER_ID_%s, 0x%Xu, VK_PHYSICAL_DEVICE_TYPE_%s, "%s", "%s", %d, %d, %dull, %dull, %dull, '
            '%du, %du, %du, %d, %d, %d, %d, %d, %d, %d, %du, %du, 0x%Xu},'
            % (pc["name"], vendor, device, driver, version, kind, info, gpu, windows, deck, vram, allowed, ram, cpus, usable,
               cores, mesh, bda, fadd, coop, checkpoints, io16, dynamic, lanes, lanes_max, sg32))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--headers", type=Path, required=True)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    for pc in PCS:   # (the table itself: every number given, every name on the list)
        if len(pc["num"]) != len(NUM_NAMES) or len(pc["facts"]) != 25:
            raise SystemExit("FAIL: the table's row for %s is short or long" % pc["name"])
        unknown = set(pc["on"].split()) - set(BOOLS)
        if unknown:
            raise SystemExit("FAIL: the table's row for %s names %s, no yes/no field" % (pc["name"], ", ".join(sorted(unknown))))
    prints = "\n".join(
        '    if constexpr (requires(const P& dp) { dp.%s; }) std::printf(" %s=%%d", (int)p.%s); else std::printf(" %s=-1");'
        % (n, n, n, n) for n in BOOLS
    ) + "\n" + "\n".join('    std::printf(" %s=%%lld", %s);' % (n, e) for n, e in NUMS)
    rules = "\n".join('    std::printf("RULE %d %%lld\\n", %s);' % (i, e) for i, (e, _) in enumerate(RULES))
    names = [pc["name"] for pc in PCS]
    cases = []
    for i, (pc, environment, changed, marked, ignored) in enumerate(ENV):
        unknown = (set(changed) - set(ENV_FIELDS)) | (set(marked) - set(SW)) | \
                  {k for k in environment if k.islower() and k not in SETTINGS}
        if unknown or any(isinstance(v, str) and ('"' in v or "\\" in v) for v in environment.values()):
            raise SystemExit("FAIL: the switches' case %d names %s, or a value the fixture cannot hold" % (i, sorted(unknown)))
        cases.append("    %s env_case(%d, devices[%d]);" % (case_sets(environment), i, names.index(pc)))
    draw = block((VK / "vk_draw.cpp").read_text(encoding="utf-8"), "void draw(VkCommandBuffer cmd, NvnState& s, const DrawArgs& d) {")
    hook = block(draw, "if (dev.policy.maxwell_bc4_pass_split")
    if not draw.index("cp = program_for(") < draw.index(hook) < draw.index("begin_pass(cmd, at);") < draw.index("vkCmdDraw"):
        raise SystemExit("FAIL: the Maxwell hook must be in draw after program selection and before the pass and draw")
    fg_cases = []
    for i, (pc, fg, row, environment, _, _) in enumerate(FGENV):
        fg_cases.append("    %s fg_case(%d, devices[%d], %d, %s);" % (case_sets(environment), i, names.index(pc), fg,
                                                                      "true" if row else "false"))
    all_settings = "\n".join("        settings.%s = %d;" % (k, 1000000 if k in NUMBER_SETTINGS else 2) for k in SETTINGS)
    source = FIXTURE.replace("@@DRAW_HOOK@@", hook).replace("@@DEVICES@@", "\n".join(c_row(pc) for pc in PCS)).replace("@@PRINTS@@", prints) \
                    .replace("@@RULES@@", rules).replace("@@ENV@@", "\n".join(cases)) \
                    .replace("@@FG_LEVELS@@", ", ".join(str(fg) for fg in FG_LEVELS)).replace("@@FGENV@@", "\n".join(fg_cases)) \
                    .replace("@@ALL_SETTINGS@@", all_settings)
    if "game_queue_low_unused(" not in (VK / "device_policy.h").read_text(encoding="utf-8"):
        source = "#define NO_LOW_UNUSED 1   /* (no rule says why the row's Low asks nothing: low_unused fails) */\n" + source
    with tempfile.TemporaryDirectory(prefix="device-policy-") as tmp:
        tmp = Path(tmp)
        cpp, exe = tmp / "fixture.cpp", tmp / "fixture"
        cpp.write_text(source, encoding="utf-8")
        r = subprocess.run([args.cxx, "-std=c++20", "-O1", "-Wall", "-I" + str(VK), "-I" + str(args.headers), str(cpp), "-o", str(exe)],
                           capture_output=True, text=True, timeout=300)
        if r.returncode:
            print(r.stdout + r.stderr)
            raise SystemExit("the fixture did not build")
        out = subprocess.run([str(exe)], capture_output=True, text=True, timeout=30, check=True).stdout.splitlines()

    failures = []
    policies = {}
    logs = {}
    rule_values = {}
    hooks = {}
    none = None
    envs = {}
    fgs = {}
    fgenvs = {}
    notes_length = parsed = None
    for line in out:
        word, _, rest = line.partition(" ")
        if word == "ENV":
            head, _, notes = rest.partition(" notes=")
            i, _, fields = head.partition(" ")
            envs[int(i)] = (dict(f.split("=") for f in fields.split()), notes)
        elif word == "FG":
            k, fg, row, level = rest.split()
            fgs[(int(k), int(fg), int(row))] = int(level)
        elif word == "FGENV":
            i, level, mask = rest.split()
            fgenvs[int(i)] = (int(level), int(mask))
        elif word == "NOTES":
            notes_length = int(rest)
        elif word == "PARSE":
            parsed = rest
        elif word == "POLICY":
            k, _, fields = rest.partition(" ")
            policies[int(k)] = dict(f.split("=") for f in fields.split())
        elif word == "LOG":
            k, n, text = rest.split(" ", 2)
            logs.setdefault(int(k), []).append((int(n), text))
        elif word == "RULE":
            i, value = rest.split()
            rule_values[int(i)] = int(value)
        elif word == "HOOK":
            i, events = rest.split()
            hooks[int(i)] = events
        elif word == "NONE":
            none = rest.split()
        else:
            failures.append("a line the check does not know: %s" % line[:80])

    if hooks != {0: "EBD", 1: "D", 2: "D", 3: "EBD"}:
        failures.append("Maxwell draw hook: %s, expected a boundary before each matching retained draw only" % hooks)
    # (every field of the struct is one the fixture prints: a field added to DevicePolicy without a row here fails)
    header = (VK / "device_policy.h").read_text(encoding="utf-8")
    struct = block(header, "struct DevicePolicy {")
    for name in BOOLS + NUM_NAMES:
        if not any(("%s%s" % (name, end)) in struct for end in (" =", ",", ";")):
            failures.append("DevicePolicy has no field %s" % name)
    declared = 0
    for line in struct.splitlines():
        code = line.split("//")[0].strip()
        if "set_by_switch" in code or "switch_notes" in code:   # (which switches set a field: no decision of their own)
            continue
        if code.endswith(";") and "=" in code and "(" not in code.split("=")[0]:
            declared += code.count("=")
    if declared != len(BOOLS) + len(NUM_NAMES):
        failures.append("DevicePolicy declares %d fields and the check names %d: add the new one to BOOLS or NUMS, with its "
                        "value on every PC" % (declared, len(BOOLS) + len(NUM_NAMES)))

    for k, pc in enumerate(PCS):
        got = policies.get(k)
        if got is None:
            failures.append("%s: no policy printed" % pc["name"])
            continue
        on = set(pc["on"].split())
        for name in BOOLS:
            if got.get(name) != ("1" if name in on else "0"):
                failures.append("%s: %s is %s, expected %s" % (pc["name"], name, got.get(name), "on" if name in on else "off"))
        for name, want in zip(NUM_NAMES, pc["num"]):
            if got.get(name) != str(want):
                failures.append("%s: %s is %s, expected %d" % (pc["name"], name, got.get(name), want))
    # (the switches: every field a switch can set, on the PC's defaults but where the case says; which were set; what was ignored)
    for i, (pc_name, environment, changed, marked, ignored) in enumerate(ENV):
        what = "%s with %s" % (pc_name, environment or "nothing set")
        if i not in envs:
            failures.append("%s: nothing printed" % what)
            continue
        got, notes = envs[i]
        pc = PCS[names.index(pc_name)]
        on, nums = set(pc["on"].split()), dict(zip(NUM_NAMES, pc["num"]))
        for name in ENV_FIELDS:
            want = str(changed[name]) if name in changed else ("1" if name in on else "0") if name in BOOLS else str(nums[name])
            if got.get(name) != want:
                failures.append("%s: %s is %s, expected %s" % (what, name, got.get(name), want))
        mask = sum(1 << SW.index(name) for name in marked)
        if got.get("set") != str(mask):
            failures.append("%s: set by a switch %s, expected %d (%s)" % (what, got.get("set"), mask, ", ".join(marked) or "none"))
        for name in ignored:
            if "%s=%s ignored (" % (name, environment[name]) not in notes:
                failures.append("%s: the notes do not say %s was ignored: %s" % (what, name, notes))
        if notes.count(" ignored (") != len(ignored):
            failures.append("%s: the notes say more was ignored than was: %s" % (what, notes))
        for name in marked:   # (a setting or a switch that set a field is named with its value)
            if not any("%s=%s" % (k, shown(k, v)) in notes for k, v in environment.items()):
                failures.append("%s: the notes do not name the switch that set %s: %s" % (what, name, notes))
        if (i == 0 or marked) and len(logs.get(1000 + i, [])) != 6:
            failures.append("%s: its log block is not six lines" % what)
        if marked and "*" not in "".join(text for _, text in logs.get(1000 + i, [])[:5]):
            failures.append("%s: the log block marks no value as set by its switch" % what)
    # (frame generation at the start: with the Game queue priority row at Low, low with NVIDIA's driver on Windows at a
    # fixed 2x or more, none elsewhere; with the row at Off, by default, none on every PC)
    for k, pc in enumerate(PCS):
        nvidia_windows = pc["facts"][2] == "NVIDIA_PROPRIETARY" and pc["facts"][7] == 1
        for fg in FG_LEVELS:
            for row in (0, 1):
                want = 128 if row and nvidia_windows and fg >= 2 else 0
                if fgs.get((k, fg, row)) != want:
                    failures.append("%s with frame generation %d at the start, the Game queue priority row %s: the replay's "
                                    "queue's priority is %s, expected %d"
                                    % (pc["name"], fg, ("Off", "Low")[row], fgs.get((k, fg, row)), want))
    bit = 1 << SW.index("replay_queue_priority")
    for i, (pc_name, fg, row, environment, want, marked) in enumerate(FGENV):
        what = "%s with frame generation %d at the start, the Game queue priority row %s and %s" % (
            pc_name, fg, "Low" if row else "Off", environment or "nothing set")
        got = fgenvs.get(i)
        if got is None or got[0] != want or bool(got[1] & bit) != marked:
            failures.append("%s: the replay's queue's priority, set by its switch: %s, expected (%d, %s)"
                            % (what, got and (got[0], bool(got[1] & bit)), want, marked))
        text = "".join(t for _, t in logs.get(2000 + i, []))
        if "frame generation %d at the start" % fg not in text:
            failures.append("%s: the facts' line does not say frame generation was %d at the start" % (what, fg))
        if "the Game queue priority row at %s" % ("Low" if row else "Off") not in text:
            failures.append("%s: the facts' line does not say the Game queue priority row was at %s"
                            % (what, "Low" if row else "Off"))
        name = {0: "none", 128: "low", 256: "medium"}[want]
        if "replay_queue_priority=%s%s" % (name, "*" if marked else "") not in text:
            failures.append("%s: the log block does not say replay_queue_priority=%s%s" % (what, name, "*" if marked else ""))
    if "*" in "".join(text for _, text in logs.get(1000, [])[:5]):
        failures.append("the log block marks a value as set by its switch with no switch set")
    if notes_length != 319:
        failures.append("every switch set with a long value: the notes are %s characters, expected 319 (cut at their room)" % notes_length)
    if parsed != "1110000":
        failures.append("parse_decimal: %s, expected 1110000" % parsed)
    for k in list(range(len(PCS))) + [-1, -2] + [1000 + i for i in range(len(ENV)) if 1000 + i in logs] + \
             [2000 + i for i in range(len(FGENV))]:
        lines = logs.get(k, [])
        if len(lines) != 6:
            failures.append("PC %d: %d log lines, expected 6" % (k, len(lines)))
        for n, text in lines:
            if not text.startswith("vk: policy: ") or n != len(text) or n >= 900:
                failures.append("PC %d: a log line of %d characters that is not a 'vk: policy: ' line under 900: %s" % (k, n, text[:60]))
    # (a driver's fix that is on says the version it was seen on, beside the driver's own: the Navi 22 card's fallback)
    amd = "".join(text for _, text in logs.get(names.index(AMD_WIN), []))
    if "on driver version 0x800161:" not in amd or "task_mesh_fallback=1(seen on 0x800161)" not in amd:
        failures.append("the log block does not say the driver's version and the one task_mesh_fallback was seen on: %s" % amd[:300])
    # (every FSR 4 tuning policy field is logged on both RDNA 2 proprietary and RDNA 3.5 LLPC)
    for tok in ("fsr4_arrays_to_buffer=1", "fsr4_postpass_wave64=0", "fsr4_compact_builds=1"):
        if tok not in amd:
            failures.append("%s: log block missing %s" % (AMD_WIN, tok))
    amd_llpc = "".join(text for _, text in logs.get(names.index("Radeon 860M (0x1002:0x1114), AMD's Windows driver 26.10.1 (LLPC)"), []))
    for tok in ("fsr4_arrays_to_buffer=0", "fsr4_postpass_wave64=1", "fsr4_compact_builds=1"):
        if tok not in amd_llpc:
            failures.append("Radeon 860M: log block missing %s" % tok)
    # (DeviceFacts::arch() / arch_name() end-to-end on the facts log line across representative PCs)
    for pc_name, want_arch in (
        (NVIDIA, "nvidia_ampere"),
        ("RTX 4070 Laptop (8 GB), NVIDIA's Windows driver", "nvidia_ada"),
        ("GTX 1650 (4 GB), NVK", "nvidia_turing"),
        (AMD_WIN, "amd_rdna2"),
        ("RX 9070 XT, AMD's Windows driver (LLPC)", "amd_rdna4"),
        ("RX 580 (8 GB), RADV on GCN", "amd_gcn"),
        ("RX Vega 64 (8 GB), RADV on GFX9", "amd_vega"),
        ("Steam Deck (LCD), RADV", "amd_rdna2"),
        ("RX 5700 (8 GB), AMD's Windows driver (RDNA 1 compiler)", "amd_rdna1"),
        ("Radeon 860M (0x1002:0x1114), AMD's Windows driver 26.10.1 (LLPC)", "amd_rdna3"),
        (UHD, "intel_gen12"),
        (B580, "intel_battlemage"),
        ("Arc A750, Intel's Windows driver 101.9175", "intel_alchemist"),
        ("llvmpipe", "unknown"),
    ):
        facts_line = logs.get(names.index(pc_name), [(0, "")])[0][1]
        if "(arch %s)" % want_arch not in facts_line:
            failures.append("%s: facts line missing (arch %s): %s" % (pc_name, want_arch, facts_line[:200]))
    for i, (expr, want) in enumerate(RULES):
        if rule_values.get(i) != want:
            failures.append("%s is %s, expected %d" % (expr, rule_values.get(i), want))
    # (nothing known: no mirrors, Minimum (no mesh shaders), 2 workers, 4 GB of textures, 3 GB of mirrors, as the rules say)
    if none != ["0", "1", "2", "4096", "3072"]:
        failures.append("a PC nothing is known of: %s, expected 0 1 2 4096 3072" % none)
    if failures:
        raise SystemExit("FAIL:\n  " + "\n  ".join(failures))
    check_source()
    print("ok: %d PCs, each of DevicePolicy's %d fields as the rules have it; %d environments through the switches' one rule; "
          "the replay's queue's priority by frame generation at the start on every PC, and %d cases with its switch; "
          "%d rule edges; the log block under 900 characters a line; the facts filled before the device and the moved sites "
          "reading the policy" % (len(PCS), len(BOOLS) + len(NUM_NAMES), len(ENV), len(FGENV), len(RULES)))


if __name__ == "__main__":
    main()
