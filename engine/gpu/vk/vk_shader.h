// NVN2 programs as SPIR-V modules (vk_shader.cpp) and what the pipelines need of them.
#pragma once

#include <array>
#include <atomic>
#include <cstdlib>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <unordered_set>
#include <utility>
#include <vector>

#include "shader_recompiler/runtime_info.h"
#include "shader_recompiler/shader_info.h"

#include "vk_internal.h"
#include "vk_state.h"
#include "program_hooks.h"   // (claysong: program_hooks::Curve)

namespace mkwvk {

struct Stage {
    int nvn_stage = 0;   // 0 vertex, 1 fragment, 5 compute (what its banks are read for)
    VkShaderStageFlagBits vk_stage = VK_SHADER_STAGE_VERTEX_BIT;
    VkShaderModule module = VK_NULL_HANDLE;
    VkShaderModule module_no_ps = VK_NULL_HANDLE;
    VkShaderModule module_early_z_ro = VK_NULL_HANDLE;
    Shader::Info info;
    std::vector<uint8_t> c1;   // its c1 constants (the code area's tail)
    // (claysong) its SPIR-V's OpPhi instructions (fallback_size_policy.h), noted where the SPIR-V is written to or read from the
    // program cache (vk_progcache.cpp), which every translated program passes. Not in vk_shader.cpp, whose bytes are part of
    // the translator's stamp: a change there translates every player's programs again
    mutable uint32_t phis = 0;
    mutable uint32_t calls = 0;   // (claysong) its OpFunctionCall instructions, noted with the phis (fallback_size_policy.h)
    // (claysong) where its SPIR-V is in longshot_programs.bin, and how many words (0: compressed or translated in this run, so
    // its module stays): once precompile_run has built its pipelines, its module can be let go on Linux and made again from the
    // file if play ever builds a new pipeline state variant for this program
    int64_t code_at = 0;
    mutable uint64_t code_words = 0;
    // (claysong) its SPIR-V's hash in the shader store (spirv_pack.h), when code_at is a place there: read only with it
    uint64_t code_hash_a = 0, code_hash_b = 0;
    // (claysong) the record it was read from (its payload's position and stored size): its head is checked before code_at is read
    // again (program_cache_complete_graphics). Here and not in Program, whose size is part of the translator's stamp
    int64_t record_at = 0;
    uint64_t record_size = 0;
    // (claysong) whether its SPIR-V has nothing that depends on the subgroup it runs in (fallback_lanes.h), noted with the phis
    mutable bool lane_free = false;
    // (RX_VK_COMPUTE_OVERLAP) 0: verified no read of c0+0..0xc (grid[0..2]); 1: reads it; 2: uninspected.
    // Fits in the 3-byte padding after lane_free so sizeof(Stage) stays unchanged.
    mutable uint8_t reads_grid_c0 = 2;
    uint32_t effective_cbuf_used[Shader::Info::MAX_CBUFS]{};
};

inline void stage_init_effective_cbuf_used(Stage& st) {
    for (uint32_t i = 0; i < Shader::Info::MAX_CBUFS; i++)
        st.effective_cbuf_used[i] = st.info.constant_buffer_used_sizes[i];
    if (st.info.uses_global_memory) {
        for (const auto& d : st.info.storage_buffers_descriptors) {
            if (d.cbuf_index < Shader::Info::MAX_CBUFS) {
                st.effective_cbuf_used[d.cbuf_index] =
                    std::max(st.effective_cbuf_used[d.cbuf_index], Shader::SimTurfStorageOrig(d) + d.count * 16u);
            }
        }
    }
}

/// A texture handle the stage reads from a storage buffer: its handle program (Shader::Info::handle_programs, Eden's
/// recompiler) run over the stage's constant banks and storage buffers as the draw has them. element is the descriptor
/// array element it computes, for a program that gives one handle per element of a table (Shader::HandleOp::Index)
uint32_t stage_handle(const NvnState& s, const Stage& st, uint32_t program, uint32_t element = 0);
/// The handles of elements 0 .. count-1 of such a table (one shadow map per light, say), into out: stage_handle for each,
/// with the constant words and storage buffer addresses the program reads read once
/// (key: the program's, for the log line that names which programs a table's count cuts)
void stage_handles(const NvnState& s, const Stage& st, uint32_t program, uint32_t count, uint32_t* out, uint64_t key = 0);
struct StageHandlesKey {
    uint64_t code_hash = 0;
    uint64_t bulk_base = 0;
    uint64_t bulk_size = 0;
    uint32_t off0 = 0;
    uint32_t stride = 0;
    bool valid = false;
};
bool stage_handles_key(const NvnState& s, const Stage& st, uint32_t program, uint32_t count, uint64_t key, StageHandlesKey* out);

struct DepthBatchProgram {
    static constexpr uint32_t kMaxBdaStreams = 4;
    static constexpr uint32_t kMaxMatSlots = 16;
    DepthBatchMode mode = DepthBatchMode::DepthOnly;
    int8_t cbuf_index = 4;
    uint8_t num_slots = 0;
    uint32_t stride_words = 16;
    uint32_t stride_bytes = 64;
    std::array<uint16_t, 64> slot_byte_offsets{};
    std::array<uint8_t, 64> slot_src{}; // 0=VS c4, 1=VS c5, 2=FS c4, 3=FS c5, 4=VS c3, 5=FS alt, 6=VS c6
    bool color_mode = false;
    bool owns_fs_module = false;
    bool uses_bda_vpull = false;
    bool uses_fs_batch_ssbo = false;
    bool uses_c5_vs = false;
    bool uses_c6_vs = false;
    bool uses_c5_fs = false;
    bool uses_c3_fs = false;
    int8_t fs_second_cbuf = -1;
    bool uses_c3_vs = false;
    bool uses_mat_table = false;
    bool uses_occ_mdi = false;
    bool uses_layered_shadow = false;
    bool invariant_position = false;
    uint8_t occ_slot_word = 0xFFu;
    uint8_t mat_slot_word = 0xFFu;
    uint8_t layer_slot_word = 0xFFu;
    uint32_t occ_ssbo_binding = UINT32_MAX;
    uint16_t bda_attr_mask = 0;
    uint16_t bda_stream_mask = 0;
    uint8_t bda_stream_count = 0;
    std::array<uint8_t, kMaxBdaStreams> bda_stream_indices{};
    std::array<uint8_t, kMaxBdaStreams> bda_stream_slots{};
    std::array<uint8_t, 16> bda_req_align{};
    int bda_nvattr = 0;
    std::array<uint32_t, 16> bda_vattr{};
    std::array<uint32_t, 16> bda_vstream_stride{};
    Stage vs_stage{};
    Stage fs_stage{};
    uint32_t vs_binding_count = 0;
    VkDescriptorSetLayout set_layout = VK_NULL_HANDLE;
    VkPipelineLayout layout = VK_NULL_HANDLE;
    bool push = false;
    bool uses_push = false;
    VkShaderStageFlags push_stages = VK_SHADER_STAGE_VERTEX_BIT;
    std::vector<VkDescriptorType> binding_types;
    uint32_t ssbo_binding = 0;
    void* runtime = nullptr;
    void (*destroy_fn)(DepthBatchProgram*) = nullptr;
    ~DepthBatchProgram() {
        if (destroy_fn) destroy_fn(this);
    }
};

struct Program;
struct C3SpecSlot {
    uint64_t hash = 0;
    std::vector<std::pair<uint16_t, uint32_t>> words;
    std::unique_ptr<Program> prog;
};
struct C3SpecTracker {
    std::mutex mu;
    uint64_t warmup_hash = 0;
    uint32_t warmup_hits = 0;
    uint32_t miss_streak = 0;
    bool permanently_disabled = false;
    std::vector<C3SpecSlot> slots;
};

/// A translated program variant: its stages, in descriptor order. The pipeline layout and pipelines made for it live
/// in vk_pipeline.cpp (keyed by key).
struct Program {
    uint64_t key = 0;
    bool compute = false, failed = false;
    std::atomic<bool> ready{false};   // translated (graphics programs are translated on a worker: vk_jobs.h)
    std::vector<Stage> stages;
    std::array<uint32_t, 3> workgroup{1, 1, 1};
    uint32_t shared_memory = 0;
    // made by vk_pipeline.cpp at first use
    VkDescriptorSetLayout set_layout = VK_NULL_HANDLE;
    VkDescriptorSetLayout set1_layout = VK_NULL_HANDLE;   // (w82w: interned Set 1 handle-table layout; not destroyed per-Program)
    VkPipelineLayout layout = VK_NULL_HANDLE;
    std::vector<VkDescriptorType> binding_types;   // by binding (what each descriptor write is)
    // (W72 C1) Per-stage fallback descriptor layout split (Compute Task+Mesh vs Graphics VS+FS)
    VkDescriptorSetLayout fb_cs_set_layout = VK_NULL_HANDLE;
    VkDescriptorSetLayout fb_cs_set1_layout = VK_NULL_HANDLE;
    VkPipelineLayout fb_cs_layout = VK_NULL_HANDLE;
    std::vector<VkDescriptorType> fb_cs_binding_types;
    VkDescriptorSetLayout fb_task_set_layout = VK_NULL_HANDLE;
    VkDescriptorSetLayout fb_task_set1_layout = VK_NULL_HANDLE;
    VkPipelineLayout fb_task_layout = VK_NULL_HANDLE;
    bool fb_task_push = false;
    bool shared_task_pipe = false;
    uint64_t task_spirv_hash = 0;
    uint64_t task_spirv_hash_b = 0;
    uint32_t task_spirv_words = 0;
    VkPipeline compute_pipeline = VK_NULL_HANDLE;
    // (the compute pipeline's build: 0 not started, 1 on a worker, 2 done (compute_pipeline made, or failed): vk_draw.cpp dispatch)
    std::atomic<int> compute_state{0};
    // (w94) non-zero while an Android opt0->opt1 compute/fallback upgrade is queued or running on a worker
    std::atomic<uint32_t> opt0_upgrade_pending{0};
    // (claysong) the optimizer's build of a compute_pipeline made without it first (Intel's one-at-a-time builds), bound in its
    // place once made: vk_draw.cpp compute_optimize. compute_pipeline stays for the session (a recording may hold it)
    std::atomic<VkPipeline> compute_optimized{VK_NULL_HANDLE};
    // (claysong) compute_pipeline was made without the optimizer before play (precompile_run, precompile_compute_quick): its first
    // dispatch queues compute_optimize. Not before: a first start makes every kept compute program's, most never dispatched
    std::atomic<bool> optimize_owed{false};
    mutable std::atomic<bool> dispatched{false};   // (claysong) noted in claysong_computes.bin (vk_draw.cpp compute_note)
    bool push = false;             // its set is pushed (VK_KHR_push_descriptor)
    VkShaderStageFlags push_stages = 0;
    bool fb_cs_push = false;
    VkShaderStageFlags fb_cs_push_stages = 0;
    bool fb_cs_uses_push = false;
    bool uses_front_face = false;  // (R2-6) cached fs.info.loads[FrontFace]
    bool uses_render_area = false;
    bool uses_push = true;   // (a stage reads the push constants: render area or rescaling)
    bool mesh = false;              // task / mesh stages (VK_EXT_mesh_shader)
    std::shared_ptr<const program_hooks::Curve> curve;   // (claysong) a mod's CURVE hook it takes (vk_shader.cpp curve_for; in its key)
    // (claysong) the GPU has no mesh shaders: the task and mesh stages are compute pipelines, and a generated vertex
    // stage reads the records they write. Its stages are (task,) mesh, vertex, fragment.
    bool fallback = false;
    bool fallback_task = false;   // (a task stage before the mesh stage: its payloads are per mesh workgroup)
    bool fallback_indexed = false; // (Indexed layout: uint32 index buffer + Packed4 unique vertices)
    bool fallback_uses_global_pool = false; // (mesh_attributes_global set during SPIR-V emission)
    bool fallback_pack2 = false;            // (RX_VK_MESH_PACK2: 2 guest meshlets packed per Wave64 workgroup)
    bool fallback_loop_direct_out = false;  // (w84c: post-reconverge loop_depth==1 direct-out)
    VkPrimitiveTopology fallback_topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
    uint32_t fallback_vertices_per_workgroup = 1;   // (max primitives x corners: the records of one mesh workgroup)
    uint32_t fallback_record_words = 1;             // (validity, then the vertex and primitive lines)
    uint32_t fallback_payload_words = 0;
    uint32_t fallback_task_threads = 1;             // (mesh workgroups one task workgroup may start)
    std::vector<VkPipeline> fallback_compute;       // (per stage: the mesh program's dispatches)
    // What the translator was told about the bound textures (when it asked: most texture instructions carry their
    // type themselves), by stage and texture descriptor: the variant stands while the textures still answer the same
    struct Answer {
        uint16_t stage, desc;
        uint8_t type;   // Shader::TextureType | 0x80 when the format is integer
        bool image = false;   // (claysong) a storage image descriptor's: only whether its format is integer
    };
    std::vector<Answer> answers;
    uint64_t variant = 0;   // (a hash of the answers: key alone names all the variants of these stages)
    mutable std::atomic<int64_t> wm_sig{-1};   // (claysong: what its write masks are made from, vk_draw.cpp program_wm_sig; -1: not asked yet)
    // (claysong) how many buffer, image and texel view descriptors its stages have, packed (draw_key.h desc_counts_pack); ~0: not counted yet
    mutable std::atomic<uint64_t> desc_counts{~0ull};
    mutable std::atomic<uint64_t> fb_cs_desc_counts{~0ull};
    mutable std::atomic<uint64_t> fb_gfx_desc_counts{~0ull};
    // (w85) 2-bit static MDI ineligibility cache: bit0=depth_inelig, bit1=color_inelig, bit7=computed
    mutable std::atomic<uint8_t> mdi_static_inelig{0};
    // (w85) 1-slot MRU graphics pipeline fast hit (single-thread replay)
    struct W85PipeMru {
        void* pe = nullptr;
        uint64_t gen = 0;
        uint64_t fmt_stamp = 0;
        uint64_t vattr_gen = 0;
        uint64_t vbuf_gen = 0;
        uint64_t blend_gen = 0;
        uint64_t rast_ds_gen = 0;
        uint32_t topo_ez = 0;
    };
    mutable W85PipeMru w85_pipe_mru{};
    // (claysong) the translation's texture questions as answered, in the order asked: what makes this variant again with nothing
    // bound (the pipeline state list, vk_draw.cpp)
    std::vector<uint8_t> questions;
    uint64_t codes[4]{};   // (claysong) its stages' code keys: vertex (mesh), fragment, task, the header-only stage (the state list)
    // (claysong) a compute program read from the cache without its code (vk_progcache.cpp program_cache_read_light): where its
    // SPIR-V is in longshot_programs.bin, and how many words; 0 words: it has its module (program_cache_complete makes it)
    int64_t code_at = 0;
    mutable uint64_t code_words = 0;
    mutable std::atomic<int> depth_batch_state{0};   // 0: unprepared, 1: ready, -1: ineligible, 2: preparing
    mutable std::shared_ptr<DepthBatchProgram> depth_batch;
    mutable std::atomic<int> color_batch_state{0};   // 0: unprepared, 1: ready, -1: ineligible, 2: preparing
    mutable std::shared_ptr<DepthBatchProgram> color_batch;
    mutable std::atomic<int> occ_batch_state{0};     // W82-MDI-1: per-object occlusion-counter MDI
    mutable std::shared_ptr<DepthBatchProgram> occ_batch;
    mutable std::atomic<int> layered_batch_state{0}; // W82-RAD-3: shaderOutputLayer single-pass layered shadow MDI
    mutable std::shared_ptr<DepthBatchProgram> layered_batch;
    mutable std::shared_ptr<C3SpecTracker> c3_spec;
    mutable std::atomic<C3SpecTracker*> c3_spec_fast{nullptr};
    bool cs_pack2_direct = false;
    mutable std::atomic<VkPipeline> cp_unpacked{VK_NULL_HANDLE};
    mutable std::atomic<int> cp_unpacked_state{0};   // 0=unbuilt, 1=building, 2=done
    mutable VkShaderModule mod_unpacked = VK_NULL_HANDLE;
    mutable std::atomic<bool> needs_big_fallback_slot{false};
    mutable std::atomic<bool> proven_compact_indirect{false};
    mutable std::atomic<uint8_t> compact_indirect_ok_frames{0};
    mutable std::atomic<bool> has_built_gfx{false};
    mutable std::atomic<uint32_t> gfx_jobs_pending{0};
    mutable std::atomic<uint8_t> gpl_parts_built{0};   // bit0=part1 (pre-rast), bit1=part2 (fragment)
    mutable std::atomic<const void*> cached_gfx_tpl{nullptr};
    mutable std::atomic<const void*> cached_fb_cs_tpl{nullptr};
    mutable std::atomic<uint64_t> last_used_frame{0};
};

enum class ProgramKind { Graphics, Compute, Mesh };

/// The program variant for the bound state (translated at first use; null when it does not translate).
/// color_types: the attachments' Shader::AttributeType (Float / SignedInt / UnsignedInt), for the fragment outputs.
/// Graphics programs may come back not ready yet (translation queued): the draw leaves itself out or program_wait()s.
const Program* program_for(const NvnState& s, ProgramKind kind, const uint8_t color_types[8], bool actor_turf = false);
bool program_still_valid(const NvnState& s, const Program& p);
uint64_t compute_code_key(const NvnState& s);   // (claysong) the bound compute program's code key, 0: none
std::string program_textures(const NvnState& s, const Program& p);   // (claysong, for logs)
std::string program_code_keys(const NvnState& s);   // (claysong) " stage:key" for each of the bound program's codes
const Program* program_pick(const NvnState& s, ProgramKind kind, const uint8_t color_types[8], bool actor_turf = false);
void program_wait(const Program* p);
uint64_t program_cache_stamp();   // (what the kept programs and pipelines are good for)
uint64_t program_cache_stamp_live();
size_t program_cache_count();
void program_cache_flush();
void program_cache_prune_stale();
bool pipelines_stamp_ok(uint64_t stamp);   // (a pipeline-side file of this translator, any program cache format up to this one)
/// (claysong) RX_VK_MESH_FB_LAYOUT, read once (mesh_mode.h mesh_rule::fb_layout): the compute fallback's record layout
uint32_t mesh_fallback_layout();
bool depth_only_strip_on();
bool fb_split_layout_on();
size_t program_cache_load_some(const std::unordered_set<uint64_t>& wanted, const std::function<void(Program&)>& fn,
                               bool computes = true, bool fallbacks = false);   // (computes: and every kept compute program)
/// The precompile of every shader of the game (longshot_shaders.bin, from builder/crates/build-assets/src/census.rs): how many programs it names, 0: none
size_t seed_open();
std::string seed_path();   // (longshot_shaders.bin, beside the game)
void seed_close();
/// Program i of the seed, translated and kept for the default state (null: kept already, or it does not translate); its modules are yours
std::unique_ptr<Program> seed_program(size_t i, int inputs = 0);
bool seed_is_compute(size_t i);
/// (claysong) Seed program i, a compute program, kept in longshot_programs.bin with every texture variant its questions can make (up
/// to cap variants); made is given each variant not kept before
struct SeedVariants {
    size_t variants = 0, questions = 0;
    bool kept = false, failed = false, capped = false;
};
SeedVariants seed_compute(size_t i, size_t cap, const std::function<void(Program&)>& made);
/// (claysong, the prediction: vk_predict.cpp) a kept graphics program variant as longshot_programs.bin has it: each stage's SPIR-V
struct KeptProgram {
    uint64_t key = 0, variant = 0;
    int64_t at = 0;   // (where its record is in the file: of two records of one variant, the later is the one kept)
    bool mesh = false;
    std::vector<std::pair<VkShaderStageFlagBits, std::vector<uint32_t>>> stages;
};
void program_cache_each(const std::function<void(const KeptProgram&)>& fn);   // (fn: on several threads at once, in no order)
void program_cache_borrow(uint64_t key, const std::function<void(Program&)>& fn);   // (made for fn, then let go; still kept)
void program_cache_borrow_all(uint64_t key, const std::function<void(std::vector<std::unique_ptr<Program>>&)>& fn);   // (every variant at once)
/// (claysong) A compute program read from the cache at its key's first pick has no code yet (vk_progcache.cpp
/// program_cache_load): its SPIR-V is read and its module made here, before the first use of the module (vk_draw.cpp dispatch).
/// True: it is whole (or was). False: its code did not read or made no module; it is marked failed
bool program_cache_complete(Program& p);
/// (claysong) The same without waiting for Intel's compiler gate on Windows (IntelDriverGate): while another thread holds it,
/// *busy is set, false comes back and the program is left as it was, its code still to read (a worker completes it)
bool program_cache_complete_ask(Program& p, bool* busy);
/// (claysong) The graphics stages of a program whose modules were let go after the precompile (program_cache_drop_modules):
/// remade from longshot_programs.bin before play builds a new pipeline variant for it
bool program_cache_complete_graphics(const Program& p);
/// Remakes a single dropped stage module (and optional variant modules) from longshot_programs.bin / shader store without mutating prog.stages.
bool program_cache_remake_module(const Program& prog, size_t stage_idx, VkShaderModule* out_mod,
                                 VkShaderModule* out_early_z_ro = nullptr,
                                 VkShaderModule* out_no_ps = nullptr,
                                 bool base_mod_needed = true);
/// (claysong) Lets go of the VkShaderModules of ready programs whose pipelines are built and whose stages can be remade from
/// longshot_programs.bin (or are compute stages that need no another pipeline); returns how many modules were destroyed
struct DropModulesResult {
    size_t modules = 0;
    size_t spirv_bytes = 0;
    size_t graphics_programs = 0;
    size_t unbuilt_graphics_programs = 0;
    size_t compute_programs = 0;
    bool skipped_cooldown = false;
};
DropModulesResult program_cache_drop_modules_ex();
size_t program_cache_drop_modules();
void program_cache_collect_ready_programs(std::vector<Program*>& out);
/// (claysong) A graphics program the load at create just read (vk_programs.cpp load_work), every noted pipeline of its variant built
/// from the caches: its vertex and fragment modules let go now, as program_cache_drop_modules lets a precompiled one's go, where
/// every stage can be remade from longshot_programs.bin (program_cache_complete_graphics, on the worker that builds a new state
/// variant in play). Not a fallback program's, not one already let go under another program. Returns the modules destroyed
size_t program_cache_drop_loaded_ex(Program& p, size_t* spirv_bytes_out);
size_t program_cache_drop_loaded(Program& p);
/// (claysong) Whether the load at create lets its programs' modules go (RX_VK_DROP_LOADED_MODULES: 1 on, 0 off; on by default)
bool drop_loaded_modules_on();
/// (claysong) Modules made again for programs whose modules were let go (program_cache_complete_graphics), for the log
int64_t program_cache_remade();
/// (claysong) precompile_run built p's noted graphics pipelines before the title: program_cache_drop_modules may let its graphics
/// modules go (an un-noted program or variant keeps them for its first draw in play)
void program_cache_note_built(const Program& p);
/// (claysong) p's graphics modules were let go (program_cache_drop_modules) and not made again yet: no pipeline is built from it
/// until program_cache_complete_graphics has made them
bool program_modules_dropped(const Program& p);
/// (claysong) Pin p's graphics VkShaderModules while build_graphics reads them so concurrent program_cache_drop_loaded cannot
/// destroy them mid-build. Returns false if already dropped. Pair a true return with program_modules_release(p).
bool program_modules_acquire(const Program& p);
void program_modules_release(const Program& p);
/// (claysong) Every kept graphics and mesh program's key, in the file's order, no record read; *loaded: the variants in memory already
std::vector<uint64_t> program_cache_keys(std::vector<Program*>* loaded);
const Program* program_find(uint64_t key, uint64_t variant);
/// (claysong) The pipeline state list's variants, the same on every GPU: the answers with their stages numbered without the mesh
/// fallback's generated vertex stage, and their hash (a graphics or native mesh program's: its own); a loaded variant by that hash
std::vector<Program::Answer> answers_portable(const Program& p);
std::vector<Program::Answer> answers_here(const Program& p, std::vector<Program::Answer> portable);   // (the inverse)
uint64_t answers_hash_of(const std::vector<Program::Answer>& answers);   // (a variant's: Program::variant)
uint64_t portable_variant(const Program& p);
const Program* program_find_portable(uint64_t key, uint64_t variant);
/// (claysong) The pipeline state list (vk_draw.cpp): a program by its stages' code keys (graphics: vertex, fragment; mesh: mesh,
/// fragment, task) and the vertex inputs and colour output types it was drawn with, from the seed (seed_open first): translated
/// and kept unless kept already (null then, or when it does not translate). *key_out: its key, 0 when a stage is not in the seed
std::unique_ptr<Program> seed_program_of(const uint64_t code[3], bool mesh, const uint32_t attributes[16], const uint8_t color_types[8],
                                         uint64_t* key_out);
/// (claysong) The same for a program variant made by other textures' answers: translated with the answers given in the order asked
/// (Program::questions) and taking those answers (Program::answers, numbered as answers_portable has them); kept in memory for the precompile, and in the program cache.
/// Null when a stage is not in the seed or it does not translate
const Program* seed_variant_of(const uint64_t code[3], bool mesh, const uint32_t attributes[16], const uint8_t color_types[8],
                               const std::vector<uint8_t>& questions, const std::vector<Program::Answer>& answers);
/// (claysong) The variant nothing bound makes (each texture as its instruction declares it), kept the same way: what a state list
/// record with variant 0 and no answers or questions stands for (one converted from records that hold no texture answers)
const Program* seed_plain_of(const uint64_t code[3], bool mesh, const uint32_t attributes[16], const uint8_t color_types[8]);
/// (claysong) That variant if it is loaded and ready: every slot answering the type its instruction declares. Its own variant is
/// the hash of those answers, not 0, so program_find_portable(key, 0) does not find it (state_list_prepare looks here first)
const Program* program_find_plain(uint64_t key);
bool program_is_plain(const Program& p);   // (claysong) program_find_plain's test, for a variant not in memory (a borrowed one)
/// The NVN stages of the bound program, for logs (stage field of each control section)
void log_program_stages(const NvnState& s, const char* why);
Shader::AttributeType attribute_type_of(uint32_t vattr);
Shader::TextureType handle_texture_type(uint32_t handle);
void shader_stats(int64_t* translated, int64_t* failed);
/// (claysong) After the preparation's "N failed": a line for each "not translated" line's programs, all of them (those lines stop at 30)
void shader_fail_lines();
double shader_translate_ms();
/// (claysong) The time draws waited for a translation (program_pick's, in place; shader_translate_ms: every translation's,
/// the jobs' behind the game included)
double shader_translate_wait_ms();
void program_released(const nvn_prog* p);
/// (claysong) A guest program as the game makes it (nvnProgramSetShaders), before any draw (vk_programs.cpp): its stages' code keys
/// as Program::codes has them (vertex or mesh, fragment, task, the header-only stage; a compute program's stage in codes[0]),
/// read from the game's memory now and hashed, nothing lowered. ok: it has a stage a draw or dispatch can use
struct CreatedProgram {
    uint64_t codes[4]{};
    bool ok = false, compute = false, mesh = false;
    int stages = 0;
};
CreatedProgram program_created_read(const nvn_prog& prog);   // (the game's thread; kept by the program's serial)
/// The key program_pick will make for that program drawn with these vertex input formats and colour output types (a compute
/// program's: its stage's key); 0: no such serial was read
uint64_t program_created_key(uint64_t serial, const uint32_t vattr[16], const uint8_t color_types[8]);
void program_created_forget(uint64_t serial);
/// Non-mutating lookup of an already-ready, unique compute Program variant for prog (nullptr if unknown/multi-variant/not ready).
const Program* program_peek_ready_compute(const nvn_prog& prog);
void program_peek_cache_invalidate();
int64_t shader_translated();   // (programs translated so far, by any thread)
bool depth_batch_prepare_shader(const NvnState& s, const Program& p, DepthBatchProgram& out,
                                DepthBatchMode mode = DepthBatchMode::DepthOnly);
std::vector<uint32_t> build_occ_mdi_fs_spirv(uint32_t occ_ssbo_binding);
std::vector<uint32_t> build_cs_mesh_mdi_pack_spirv();
int64_t w82_shadow_dead_tex_pruned_count();
bool compute_code_snapshot(const NvnState& s, const Program& base, NvnState* s_out,
                           std::shared_ptr<const void>* code_out);
bool c3_spec_translate(Program& spec_prog, const NvnState& s_snap,
                       const std::shared_ptr<const void>& code_opaque, const Program& base,
                       const std::pair<uint16_t, uint32_t>* spec_words, size_t spec_count);
bool cs_pack2_unpacked_prepare(const NvnState& s, const Program& p, VkShaderModule* out_mod);
void cs_pack2_unpacked_drop_module(const Program& p);

bool early_fragment_tests_on();
bool auto_early_z_on();
inline bool fs_no_writable_storage(const Shader::Info& info) {
    if (info.uses_atomic_image_u32 || info.uses_typeless_image_writes ||
        info.uses_global_increment || info.uses_global_decrement ||
        info.uses_atomic_f32_add || info.uses_atomic_f16x2_add ||
        info.uses_atomic_f16x2_min || info.uses_atomic_f16x2_max ||
        info.uses_atomic_f32x2_add || info.uses_atomic_f32x2_min ||
        info.uses_atomic_f32x2_max || info.uses_atomic_s32_min ||
        info.uses_atomic_s32_max || info.uses_int64_bit_atomics) {
        return false;
    }
    for (const auto& d : info.storage_buffers_descriptors) {
        if (d.is_written) return false;
    }
    for (const auto& d : info.image_descriptors) {
        if (d.is_written) return false;
    }
    for (const auto& d : info.image_buffer_descriptors) {
        if (d.is_written) return false;
    }
    return true;
}
inline bool fs_no_side_effects(const Shader::Info& info) {
    return fs_no_writable_storage(info) &&
           !info.stores_frag_depth && !info.stores_sample_mask && !info.stores_global_memory;
}
inline bool fs_can_early_z_ro(const Shader::Info& info) {
    return info.uses_demote_to_helper_invocation && fs_no_side_effects(info);
}

inline bool nonpoint_strip_ps_on() {
    static const bool on = [] {
        const char* e = std::getenv("RX_VK_STRIP_POINT_SIZE");
#ifdef __ANDROID__
        return !e || (e[0] != '0' && e[0] != '\0');
#else
        return e && e[0] != '0' && e[0] != '\0';
#endif
    }();
    return on;
}

} // namespace mkwvk
