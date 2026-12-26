// Draws and dispatches (vk_draw.cpp).
#pragma once

#include <functional>
#include <memory>
#include <vector>

#include "vk_internal.h"
#include "vk_state.h"

namespace mkwvk {
/// Something other than the draw path pushed or bound descriptors in the recording (its next push is whole)
void descriptors_disturbed();
/// Something other than the draw path bound its own pipeline, layout and descriptors in the recording (a screen effect):
/// what this thread remembers as bound is forgotten, so the next draw binds and pushes all of its own again
void draw_state_disturbed();

/// A graphics pipeline as longshot_pipelines.bin keeps it (the precompile's notes): what built it
struct PipeNote {
    uint64_t key, prog, variant;
    uint32_t topo, n, samples, depth_format, has_depth;
    uint32_t color_format[8];
    NvnState s;
};
/// (vk_predict.cpp) What the prediction left out: pipelines whose vertex layout or targets have types the program was not made for
/// (no draw asks for them), and the program variants left with none; and the notes whose own types do not fit (0: else the rule
/// that leaves them out is wrong)
struct PredictCounts {
    size_t vertex_types = 0, output_types = 0, variants_unfit = 0, notes_unfit = 0;
    size_t refit = 0;   // (program variants whose signature fallback took a less common class, the most common not fitting)
};
/// (vk_predict.cpp) The pipelines the notes predict for the kept graphics program variants no note names. (claysong) Each is its
/// program variant and the two notes it takes its vertex layout and its targets from, made into its note (key 0: not made yet) only
/// as it is built: one note held whole per class (a few hundred), not one ~27 KB note per prediction (tens of thousands, 1-3 GB)
struct Predicted {
    struct One {
        uint64_t prog = 0, variant = 0;
        uint32_t v = 0, o = 0;   // (donors[v] gives the vertex layout and topology, donors[o] the rest)
    };
    std::vector<std::unique_ptr<PipeNote>> donors;
    std::vector<One> list;
    void make(const One& one, PipeNote& out) const;
};
/// notes(fn): every note given to fn, in pipe_note_slots' order (vk_draw.cpp), one at a time. max: at most this many predicted
/// (0: no cap); *capped: set when the memory floor (prepare_memory_floor_ok) stopped it
Predicted predict_pipelines(const std::function<void(const std::function<void(const PipeNote&)>&)>& notes, size_t* programs,
                            PredictCounts* left_out = nullptr, size_t max = 0, bool* capped = nullptr);
/// The colour output types a note's targets give a program (Shader::AttributeType, as a draw's: color_types_of)
void note_color_types(const PipeNote& n, uint8_t types[8]);
}

#include <functional>

#include "vk_internal.h"
#include "vk_state.h"

namespace Shader {
struct Info;
}

namespace mesh_conv {
struct Item;   // (mesh_conv.h)
}

namespace mkwvk {

struct Program;
struct DepthBatchProgram;
struct Texture;

struct DrawArgs {
    int prim = 0;
    bool indexed = false;
    int itype = 0;            // NVNindexType: byte, short, int
    int count = 0, first = 0, base_vertex = 0, base_instance = 0, instances = 1;
    uint64_t ibuf = 0;
    // indirect: arguments at indirect (stride, up to max), their count at count_addr (or 0)
    uint64_t indirect = 0, count_addr = 0;
    int max = 0, stride = 0;
    // mesh shading (NVN2 task / mesh programs): workgroups, or indirect as above
    bool mesh = false;
    int groups[3] = {0, 1, 1};
    uint32_t first_task = 0;   // (claysong: a direct mesh draw's first task workgroup, NVN's DrawMeshTasks(first, count))
    // (claysong) an occlusion query around the draw, inside its pass (vk_replay.cpp, RX_VK_OCC_QUERIES); none when null
    VkQueryPool occ_pool = VK_NULL_HANDLE;
    uint32_t occ_query = 0;
    bool occ_coalesce = false;
    // (RX_VK_OCC_GPU_COND) the draw predicated on the GPU's count: its predicate's word + 1 (vk_replay.cpp occ_gc); 0: none
    uint32_t gc_slot = 0;
    // (claysong) its op in the stream (a mesh draw's: RX_VK_MESH_CONV=2 finds its arguments converted at the barrier before it)
    const void* op = nullptr;
};

/// A recording starts (its slot's descriptor pool and upload stream are reset); value: the timeline value it signals
void draw_begin_recording(int slot, VkCommandBuffer cmd, uint64_t value);
/// Publish CPU writes from this slot's used streams before its commands reach the GPU.
void draw_flush_recording(int slot);
/// The recording's stream still holds [at, at + n) in the mapping at base (a reset starts used over)
bool stream_holds(const uint8_t* base, uint64_t at, uint64_t n);
/// The open render pass ends (before transfers, clears, barriers and the recording's end)
enum class PassEndReason : uint8_t {
    RtChange = 0,
    Dispatch,
    FallbackBurst,
    FallbackSingle,
    DrawHazard,
    DepthLayout,
    Barrier,
    ClearAfterDraws,
    XferCopyClear,
    PartSplit,
    EventOrOther,
    Count,
};
void end_pass(VkCommandBuffer cmd);
void end_pass(VkCommandBuffer cmd, PassEndReason reason);
void end_pass_ex(VkCommandBuffer cmd, bool flush_clears, bool keep_depth_layout = false,
                 PassEndReason reason = PassEndReason::EventOrOther);
bool draw_pass_open();
bool draw_pass_wrote_storage();
bool draw_pass_wrote_image();
struct DeferredXferOp {
    enum Kind : uint8_t { CopyB2B, ClearBuf };
    Kind kind = CopyB2B;
    uint64_t dst_va = 0;
    uint64_t src_va = 0;
    uint64_t size = 0;
    uint32_t clear_val = 0;
    bool in_stream = false;
};
bool defer_midpass_dispatch_on();
bool defer_midpass_xfer_on();
void replay_exec_deferred_xfer(VkCommandBuffer cmd, const DeferredXferOp& op);
bool deferred_midpass_pending();
void deferred_midpass_note_barrier(int32_t eff);
bool deferred_midpass_try_enqueue_xfer(const DeferredXferOp& op);
void deferred_midpass_flush_if_needed(VkCommandBuffer cmd, PassEndReason reason = PassEndReason::XferCopyClear);
void deferred_midpass_flush_on_addr(VkCommandBuffer cmd, uint64_t addr, uint64_t size, bool is_write,
                                    PassEndReason reason = PassEndReason::XferCopyClear);
bool lookahead_dont_care_on();
void draw_defer_event_write(uint64_t gpu, uint32_t v);
void draw_flush_deferred_events(VkCommandBuffer cmd);
void gpu_write(VkCommandBuffer cmd, uint64_t gpu, const void* data, uint64_t n);
#ifdef __ANDROID__
struct PassLookahead {
    bool valid = false;
    bool depth_read = false;
    bool depth_write = false;
    bool stencil_read = false;
    bool stencil_write = false;
    uint32_t color_mask_or = 0;
    bool depth_dont_care_store = false;
    bool stencil_dont_care_store = false;
    uint32_t color_dont_care_store = 0;
    bool scissor_valid = false;
    bool scissor_unbounded = false;
    int32_t sc_x0 = 0, sc_y0 = 0, sc_x1 = 0, sc_y1 = 0;
    bool next_rt_writes_same_depth = false;
    bool uses_a2c = false;
    uint32_t draws = 0;
    uint32_t prefix_no_color_draws[8]{};
    uint32_t total_draws = 0;
};
void set_pass_lookahead(const PassLookahead& la);
bool eager_depth_lookahead_on();
void draw_drop_deferred_color_clear(const Texture* tex);
void draw_flush_deferred_color_clears(VkCommandBuffer cmd);
uint32_t draw_pass_color_dropped_mask();
bool draw_pass_depth_dropped();
void note_degenerate_draw_skip();
#endif
void draw(VkCommandBuffer cmd, NvnState& s, const DrawArgs& d);
/// (claysong) the occlusion queries draw() left unbegun since the last call, by why: the draw returned before drawing, its
/// vertex input was not all bound, a mesh fallback's task batches (vk_replay.cpp's RX_VK_OCC_LOG line)
void occ_draw_counts(uint64_t out[3]);
/// Coalesced occlusion query span helpers (vk_replay.cpp, RX_VK_OCC_COALESCE)
bool occ_span_begin(VkCommandBuffer cmd, NvnState& s, VkQueryPool pool, uint32_t& query, bool& need_begin,
                    bool force_single);
void occ_coalesce_drop(NvnState& s, VkCommandBuffer cmd);
void occ_flush(VkCommandBuffer cmd = VK_NULL_HANDLE);
/// (RX_VK_OCC_GPU_COND, vk_replay.cpp) an occlusion query begun (occ_pool only: a query never begun is not copied with a wait);
/// the predicates of the reports waiting copied, outside a pass, before the next one begins; a draw's conditional rendering
void occ_mark_begun(VkQueryPool pool, uint32_t query);
void occ_gc_before_pass(VkCommandBuffer cmd);
void occ_gc_begin(VkCommandBuffer cmd, uint32_t gc_slot);
void occ_gc_end(VkCommandBuffer cmd);
/// Clears of the bound targets, inside the open pass (NOP_CLEAR_COLOR, NOP_CLEAR_DS)
void clear_color_target(VkCommandBuffer cmd, NvnState& s, int index, const float rgba[4], uint32_t mask);
void clear_depth_stencil(VkCommandBuffer cmd, NvnState& s, float depth, bool depth_mask, uint32_t stencil,
                         uint32_t stencil_mask);
void clear_stats(int64_t* clears, int64_t* masked);
/// (claysong, RX_VK_MESH_CONV: mesh_conv.h) Whether this recording converts the indirect mesh draws after each barrier of the
/// game's at once (2, with mesh shaders); its value; the batch's conversion right after such a barrier, of the draws scanned
/// after it (none: the last batch let go); and the counts since the last call (vk_draw.cpp mesh_conv_stats)
bool mesh_conv_batching();
int mesh_conv_mode();
void mesh_conv_batch(VkCommandBuffer cmd, const mesh_conv::Item* items, size_t n, bool after_barrier = false);
void mesh_conv_stats(int64_t out[9]);
void cs_pack2_batch_submit(VkCommandBuffer cmd, const uint64_t* indirect_addrs, uint32_t count);
void cs_pack2_batch_drop();
#ifdef __ANDROID__
bool fallback_batch_enabled();
int fallback_batch_max_slots();
bool fallback_batch_has(VkCommandBuffer cmd, const void* op);
void fallback_batch_mark_skip(VkCommandBuffer cmd, const void* op);
bool fallback_batch_pending(VkCommandBuffer cmd);
void fallback_burst_begin(VkCommandBuffer cmd);
void fallback_burst_clear_rt_writes();
void fallback_burst_note_rt_write(NvnState& s);
enum class BurstEmit : uint8_t { Emitted, BenignSkip, StopBurst };
bool fallback_burst_would_benign_skip(NvnState& s, const DrawArgs& d);
BurstEmit fallback_burst_emit(VkCommandBuffer cmd, NvnState& s, const DrawArgs& d, int slot_idx, bool check_rt_read = false);
void fallback_burst_finish(VkCommandBuffer cmd);
struct BurstDeferredRes;
bool fallback_draw_writes_memory(NvnState& s, BurstDeferredRes* def = nullptr);
struct BurstResRange {
    uint64_t lo = 0, hi = 0;
};
struct BurstResImg {
    const void* tex = nullptr;
    uint64_t gpu = 0, size = 0;
};
struct BurstDeferredRes {
    std::vector<BurstResRange> read_bufs, written_bufs;
    std::vector<BurstResImg> read_imgs, written_imgs;
    bool empty() const {
        return read_bufs.empty() && written_bufs.empty() && read_imgs.empty() && written_imgs.empty();
    }
    void clear() {
        read_bufs.clear();
        written_bufs.clear();
        read_imgs.clear();
        written_imgs.clear();
    }
};
void fallback_burst_append_img(std::vector<BurstResImg>& dst, uint64_t gpu, uint64_t size);
bool fallback_burst_inspect_dispatch(NvnState& s, BurstDeferredRes& out_accum);
bool fallback_burst_check_mesh_no_overlap(NvnState& s, const DrawArgs& d, const BurstDeferredRes& accum);
#endif
static constexpr uint32_t kDepthBatchMaxWords = 64;
static constexpr uint32_t kDepthBatchMaxMultiStreams = 8;
struct DepthBatchMatEntry {
    uint32_t tex[16]{};
    uint32_t samp[16]{};
};
struct DepthBatchMatTable {
    uint32_t count = 0;
    uint32_t tex_count = 0;
    DepthBatchMatEntry entries[16]{};
};
struct DepthBatchLayeredInfo {
    bool active = false;
    uint32_t min_layer = 0;
    uint32_t layer_count = 1;
};
struct DepthBatchDrawItem {
    DrawArgs d;
    uint64_t vb_addr = 0;
    uint64_t vb_size = 0;
    uint64_t multi_vb_addrs[kDepthBatchMaxMultiStreams]{};
    uint64_t multi_vb_sizes[kDepthBatchMaxMultiStreams]{};
    uint32_t c4_words[kDepthBatchMaxWords]{};
    uint32_t occ_slot = 0;
    uint16_t mat_id = 0;
    uint16_t target_layer = 0;
};
enum class MdiRej : uint8_t {
    RecBlocked = 0,
    Unsupported,
    IndirectOrQuad,
    ProgNotReady,
    ModeOff,
    ShaderInelig,
    NoSecondCand,
    PrepareFail,
    VbModeFail,
    ReadC4Fail,
    LoopState,
    LoopAttr,
    LoopVb,
    LoopVsUbo,
    LoopFsUbo,
    LoopFsTex,
    LoopStopOp,
    DrawPipe,
    DrawIbSplit,
    DrawVbAlign,
    DrawVbMultiDelta,
    DrawDescOrLayout,
    Count
};
void mdi_note_reject(MdiRej r);
void mdi_note_stop_op(uint16_t op);
void mdi_note_indirect_draw();
void mdi_maybe_log_frame(uint64_t fnow);
bool depth_batch_bda_layout_matches(const DepthBatchProgram& dbp, const NvnState& s);
bool depth_batch_on();
bool color_batch_on();
bool depth_batch_supported();
/// (RX_VK_PICK_OP_MEMO, live) One draw op's try_depth_batch and draw on this thread: the batch check's program pick is reused by
/// draw() when nothing it reads moved (vk_draw.cpp program_for_fast). Off: a test of the flag, nothing else
struct PickOpScope {
    PickOpScope();
    ~PickOpScope();
    PickOpScope(const PickOpScope&) = delete;
    PickOpScope& operator=(const PickOpScope&) = delete;
    bool on;
    uint64_t prev = 0;
};
bool depth_batch_eligible(NvnState& s, int prim, bool indirect, const Program** out_prog,
                          bool* out_needs_prepare, const Shader::Info** out_vs_info,
                          bool* out_color_mode = nullptr,
                          DepthBatchMode* out_mode = nullptr,
                          bool want_occ_mdi = false,
                          bool want_layered_shadow = false);
std::shared_ptr<DepthBatchProgram> depth_batch_prepare(const NvnState& s, const Program& p,
                                                       DepthBatchMode mode = DepthBatchMode::DepthOnly);
int depth_batch_vb_stream(const NvnState& s, const Program& p, const DepthBatchProgram* dbp,
                          uint32_t* out_used_streams_mask, uint32_t* out_stride);
uint32_t depth_batch_draw(VkCommandBuffer cmd, NvnState& s, const Program& p,
                          const DepthBatchProgram& dbp, const DepthBatchDrawItem* items, uint32_t count,
                          const DepthBatchMatTable* mat_table = nullptr,
                          const DepthBatchLayeredInfo* layered = nullptr,
                          uint32_t occ_batch_id = UINT32_MAX,
                          uint32_t occ_first_slot = 0,
                          uint32_t occ_slot_count = 0);
// W82-MDI-1: Per-object Occlusion-Counter MDI buffer & availability management
bool occ_mdi_ready();
uint32_t occ_mdi_alloc_slots(uint32_t count, uint32_t& out_batch_id);
bool occ_mdi_batch_available(uint32_t batch_id);
uint32_t occ_mdi_read_slot(uint32_t slot);
void occ_mdi_free_slots(uint32_t first_slot, uint32_t count, uint32_t batch_id);
void occ_mdi_invalidate_host();
void occ_mdi_shutdown();
struct TurfActorSnapshot {
    float position[3]{};
    bool valid = false;
    bool actor_turf = false;
};
/// indirect: the workgroup counts' GPU address (x, y, z unused)
void dispatch(VkCommandBuffer cmd, NvnState& s, uint32_t x, uint32_t y, uint32_t z, uint64_t indirect,
              const TurfActorSnapshot& turf_actor);
void c3_spec_shutdown();
void w83_hot_mod_ring_flush();
enum class W84ZpreCheck : uint8_t { Ok, Stop, ColdStop };
enum class W84ZpreRej : uint8_t { Open, Rt, K, State, Cold };
bool w84_zpre_entry_ok(const NvnState& s);
W84ZpreCheck w84_zpre_check_draw(const NvnState& sim, int prim, bool is_first,
                                 VkCompareOp& first_dop, uint32_t& want_mask);
void w84_zpre_open_pass(VkCommandBuffer cmd, const NvnState& s);
void w84_zpre_set_equal_end(const uint8_t* end_p);
bool w84_in_zpre_equal_phase(const uint8_t* p = nullptr);
/// (RX_VK_P2_ZPRE_TRIM / RX_VK_P2_CENSUS, vk_draw.cpp; p2_trim.h) an indexed draw at its op, before any batch: 0 as before, 1 left
/// out (a prepass draw the trim drops), 2 drawn alone (an EQUAL draw the trim converts in draw(), never batched)
int p2_zpre_op(NvnState& s, uint64_t ibuf, int count, int base_vertex, int base_instance, int instances, bool in_occ);
/// the same for a depth batch's candidate after its first, every check passed: 0 taken, 1 consumed and left out, 2 the batch
/// ends before it
int p2_zpre_batch_item(const Program* cp, const nvn_ds_st& ds, const nvn_p_set_rt& rt, const nvn_chmask_st& chmask,
                       const nvn_ms_st& ms, uint64_t ibuf, int count, int base_vertex, int base_instance, int instances,
                       bool in_occ);
/// a frame's end (each present, and each RX_VK_REPLAY_AB replay): the trim's keys learnt, the census line every 300
void p2_frame_end();
/// (RX_VK_P2_OCC_SKIP / RX_VK_P2_OCC_BOX, vk_replay.cpp) a frame ends: the runs' numbering starts again, a summary every 300
void p2_occ_frame_end();
/// (RX_VK_P2_OCC_PRE_MDI, vk_replay.cpp) depth_batch_draw refused a depth-writing occlusion batch (cut, or past 64 in a pass)
void p2_occ_pre_refused_draw();
bool w84_zpre_maybe_clear_at(const uint8_t* p);
void w84_invalidate_zpre_dyn_state();
void w84_zpre_note_pass(uint32_t draws);
void w84_zpre_note_cold_stop();
void w84_zpre_note_reject(W84ZpreRej why, uint32_t k_draws = 0);
PassLookahead w84_scan_pass_lookahead(const NvnState& s, const uint8_t* p, const uint8_t* end);
void draw_stats(int64_t* draws, int64_t* skipped, int64_t* dispatches, int64_t* pipelines);
int turf_stats(MkwVkTurfStats* out);
void draw_stats2(int64_t* passes, int64_t* mesh, double* pipeline_ms);
void draw_pipe_opt_stats(int64_t* g_opt0, int64_t* g_opt1, int64_t* c_opt0, int64_t* c_opt1);
void draw_stats3(int64_t* pending_skips, int64_t* waits, double* wait_ms);
double draw_translate_wait_ms();   // (RX_VK_HITCH_MS: the part of draw_stats3's wait_ms spent on translations, ms so far)
/// (claysong) pipelines linked from stage libraries in the draw, and the libraries asked of the driver for them: had, and cold;
/// of the cold, those a worker has built since, and the workers' time in them. False: no stage libraries (RX_VK_GPL)
bool draw_stats4(int64_t* links, double* linking_ms, int64_t* lib_hits, int64_t* lib_cold, int64_t* lib_built, double* lib_build_ms);
void draw_skip_report(double frames);   // (claysong) skips by the line that made them
void pipe_fast_close();   // (claysong, RX_VK_PIPE_FAST: summary/check counts at shutdown)
int64_t draw_desc_reused();
/// (Descriptor reuse) Of those, the reuses the global registrations' generation check would have rebuilt for
int64_t draw_slotgen_saves();
/// RX_VK_FLASH_RECORD=<key>,...: the last frames' draws of those programs, written to the log for frames around a flash
void draw_records_log(uint64_t frame_lo, uint64_t frame_hi);
void pass_traces_log(uint64_t frame_lo, uint64_t frame_hi);   // (RX_VK_PASS_TRACE=1)
/// (claysong) The latest Linux memory-pressure shortfall (bytes) and sample number from texture_frame() without holding pools_mu
uint64_t linux_pressure_shortfall(uint64_t* seq = nullptr);
/// Changes with every uniform update the stream makes (vk_replay.cpp): descriptors bound before may be stale
uint64_t ub_generation();
uint64_t ub_log_epoch();
uint32_t ub_log_size();
bool ub_log_disjoint(uint64_t epoch, uint32_t from_idx, uint64_t env_lo, uint64_t env_hi);
uint64_t draw_submit_generation();
/// A background thread (shader translation, pipeline builds) reads guest memory from the captures only, never the stream's
/// uniform updates: that list is the replay's, which grows and is pruned while such a thread runs
void ub_thread_off();
/// The pipeline cache to disk (force: whatever was built since the last save; else only after a few new ones)
void pipeline_cache_save(bool force);
/// (claysong) the serial builds' thread between two builds: a save put off for builds under way, run there (vk_jobs.cpp)
void pipeline_cache_between_builds();
/// (claysong) the Debug tab's Descriptor reuse and Sampler cache rows as the menu has them: they apply in play
void menu_debug_rows(int descriptor_reuse, int sampler_cache);
void pipeline_cache_save_play();   // what play made since the last save, into a play file now
// (the window closed: what play made since the last save, a few ms; the start's cache is not written there, as before)
void pipeline_cache_close();
void pipeline_cache_play();   // (the start-up done: what play makes goes into play files of its own)
/// (Android RX_VK_PCACHE_DROP_AFTER_LOAD) Saves and destroys pcache once initial area load reaches steady state.
void pipeline_cache_maybe_drop(int64_t presents);
/// (claysong) longshot_pipeline_states.bin's bytes now, no record half written (the menu's Save my pipeline list); *present: it is there
std::string state_list_snapshot(bool* present);

/// The stream's uniform updates (UPDATE_UB, vk_replay.cpp) that overlap [addr, addr + n) and may not be in guest
/// memory yet when the GPU reads it: a copy of the range with them applied, at the offset alloc(n, align) returns in
/// the recording's stream (mapped at base), or UINT64_MAX when none overlaps
uint64_t ub_overlay(uint64_t addr, uint64_t n, uint8_t* base, uint64_t (*alloc)(uint64_t n, uint64_t align), uint64_t align);
/// Guest memory as the stream's place sees it: as submitted, the stream's uniform updates before it over it
bool ub_read(uint64_t addr, void* dst, uint64_t n);

/// (claysong) vkCreate* that a driver's compiler can fault inside. A fault leaves that one out (result -77) instead of
/// ending the process. On Windows, Intel's compiler is entered by one thread (IntelDriverGate). The calls themselves
/// live in vk_draw.cpp's unnamed namespace; these are the ones the other files linking to.
VkResult extern_guarded_graphics(VkPipelineCache cache, const VkGraphicsPipelineCreateInfo* ci, VkPipeline* pl);
VkResult extern_guarded_compute(VkPipelineCache cache, const VkComputePipelineCreateInfo* ci, VkPipeline* pl);
VkResult extern_guarded_shader_module(const VkShaderModuleCreateInfo* ci, VkShaderModule* m);
/// (claysong, vk_texture.cpp) One of the renderer's own compute pipelines (the texture pipelines; vk_draw.cpp's upscale and mask
/// helpers): through the pipeline cache, and without the optimizer where the driver refuses it. The caller holds no
/// IntelDriverGate
VkResult texture_compute_pipeline(const VkComputePipelineCreateInfo& ci, VkPipeline& out);
/// (claysong) The programs the driver faulted on (driver_faults.h): asked before a program's modules are made, and noted
/// when making one faulted (vk_shader.cpp make_module)
bool driver_faulted_program(uint64_t key);
void driver_faulted_module(uint64_t key);

} // namespace mkwvk
