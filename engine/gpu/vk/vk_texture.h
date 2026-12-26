// Textures (vk_texture.cpp): one VkImage per texture storage, with every level and layer, the way the GPU sees the
// game's memory. Draws sample views of it, passes render into views of one level and layer, copies and clears
// address it by level and layer. Replaces the first version's image per level and layer (vk_image.cpp), which could
// not sample arrays, cube maps, 3D textures or mip chains.
//
// After totk-pc-recomp's runtime/vk_texture.c (MIT): images keyed by storage address plus descriptor, uploads on first
// use and again when the CPU wrote the storage (page write generations, vk_memory.cpp), no re-upload once the GPU
// wrote the image (it is the content then), every image in GENERAL layout. ASTC, which desktop NVIDIA GPUs do not
// sample, is decoded on the GPU from its block-linear storage by Eden's decoder (host_shaders/astc_decoder.comp,
// with the Switch 2 GOB swizzle); other formats are unswizzled on the CPU straight into the staging memory.
#pragma once

#include <memory>
#include <string>
#include <cstdint>
#include <unordered_map>
#include <vector>

#include "vk_internal.h"

namespace mkwvk {

struct PackImage;   // (claysong: a texture pack's image, vk_texture.cpp; texture_pack.h)

static constexpr uint8_t kMaxPromoFmts = 6;
struct FmtList {
    uint8_t n = 0;   // 0 = no explicit format list (unrestricted mutable or non-mutable)
    bool overflow = false;
    VkFormat fmts[kMaxPromoFmts]{};
    bool has(VkFormat f) const {
        for (uint8_t i = 0; i < n; i++)
            if (fmts[i] == f) return true;
        return false;
    }
    void add(VkFormat f) {
        if (f == VK_FORMAT_UNDEFINED || overflow || has(f)) return;
        if (n >= kMaxPromoFmts) {
            overflow = true;
            n = 0;
            return;
        }
        fmts[n++] = f;
    }
    void merge(const FmtList& o) {
        if (o.overflow) {
            overflow = true;
            n = 0;
            return;
        }
        for (uint8_t i = 0; i < o.n; i++) add(o.fmts[i]);
    }
};

struct Texture {
    VkImage image = VK_NULL_HANDLE;
    VmaAllocation allocation = nullptr;
    VkFormat format = VK_FORMAT_UNDEFINED;   // the image's own format (views may be others of its class)
    VkImageType type = VK_IMAGE_TYPE_2D;
    VkImageAspectFlags aspect = VK_IMAGE_ASPECT_COLOR_BIT;
    VkImageLayout layout = VK_IMAGE_LAYOUT_GENERAL;
    uint64_t layout_cmd_rec = 0;   // (recording id when r.cmd first transitioned layout; guards r.upload ordering)
    VkImageLayout layout_before_cmd = VK_IMAGE_LAYOUT_GENERAL;
    VkImageUsageFlags usage = 0;
    VkImageCreateFlags create_flags = 0;   // (claysong: as its image was made, for the compaction's copy of it)
    uint32_t width = 1, height = 1, depth = 1, levels = 1, layers = 1;   // the image's (after skip)
    uint32_t skip = 0;        // top levels of the texture left out (huge textures: RX_VK_TEX_MAX_DIM, _MAX_MB, RX_VK_PHONE_TEX_MIP_SKIP)
    uint8_t mip_skip = 0;     // (w109) top levels skipped by RX_VK_PHONE_TEX_MIP_SKIP (0 when inactive)
    uint8_t shadow_scale_shift = 0; // (w110) RX_VK_PHONE_SHADOW_SCALE shift (1 = halved depth-only shadow atlas)
    uint8_t p2_zdir = 0;   // (RX_VK_P2_EQ_LE: the compares its depth was written with, ORed: 1 LESS/LEQUAL, 2 GREATER/GEQUAL, 4 other)
    uint64_t w109_saved_bytes = 0; // (w109) estimated VRAM bytes saved by mip_skip on this texture
    // (a huge array kept whole as a sparse resident image instead: each layer gets device memory when it is first
    // written, so only what the game streams in costs VRAM. MKW's terrain arrays, 8192 x 8192 x 68 BC6H: 5.8 GB
    // each, written by the GPU's copies into level 0, which a texture with its top level left out lost)
    bool sparse = false;
    std::vector<std::vector<uint8_t>> tiles;    // (per layer and level: which of its sparse blocks have memory)
    std::vector<uint8_t> tail_bound;            // (per layer, or [0] with SINGLE_MIPTAIL: its mip tail has memory)
    std::vector<VkDeviceMemory> sparse_chunks;  // (the device memory blocks are taken from, 64 MB at a time)
    VkDeviceSize chunk_used = 0;
    struct SparseFree { VkDeviceMemory memory; VkDeviceSize offset, size; };
    std::vector<SparseFree> sparse_free;        // (taken for binds that failed: given out again before the chunks)
    VkSparseImageMemoryRequirements sparse_req{};
    uint32_t sparse_type = 0;
    VkDeviceSize sparse_align = 0;
    VkSampleCountFlagBits samples = VK_SAMPLE_COUNT_1_BIT;
    bool cube = false;        // CUBE_COMPATIBLE
    bool astc = false;        // ASTC blocks decoded into RGBA8 (block_w x block_h)
    bool bc = false;          // (and kept as BC3 or BC7: big ones, re-encoded on the GPU after decoding; vk_texture.cpp)
    bool bc_resized = false;  // (claysong-amd: its BC image is a resized copy, uneven block levels on AMD; vk_texture.cpp)
    int block_w = 1, block_h = 1, bpb = 0;   // the storage's blocks
    // the game's texture
    uint64_t gpu = 0, guest = 0, guest_size = 0;   // storage (GPU address, guest address, bytes)
    nvn_texdesc d{};
    nvn_texlayout L{};
    int nvn_format = 0;       // the format it was made for
    // contents
    bool uploaded = false;    // from guest memory, as of upload_gen
    uint64_t upload_gen = 0;
    uint64_t retry_frame = 0;   // (claysong) an image whose upload failed: tried again from this frame (vk_texture.cpp)
    uint64_t map_sig = 0;     // (a texture in a virtual pool: its pages' mapping when last uploaded)
    std::vector<uint64_t> page_map;   // (and each 64 KB page's guest address then: what a remap changed)
    struct Run { uint64_t off, guest, n; };   // (and its storage as runs of contiguous guest memory)
    std::vector<Run> runs;
    uint32_t runs_maps_gen = ~0u;             // (the GPU mappings' generation the runs were made at)
    bool gpu_written = false; // the GPU rendered, copied or stored into it: the image is the content
    bool only_cleared = false; // (claysong) all the GPU did was clear it: what the CPU writes after still counts (a font cache's glyphs)
    uint64_t gpu_gen = 0;     // (the memory generation when the GPU last wrote it: CPU writes after it are taken)
    bool released = false;    // its texture was finalized after the GPU wrote it: CPU writes count again
    uint64_t release_gen = 0;
    uint64_t gpu_draw_value = 0;   // (last recording that wrote the image, for byte-exact storage invalidation)
    uint64_t gpu_wrote_seen = 0;   // (the newest finished GPU write into its storage it was uploaded after)
    uint64_t last_written = 0;     // (the frame the GPU last wrote it: a render target, each frame it is used)
    uint64_t first_written = 0;    // (the frame its GPU contents began: written in that frame alone, a table the game baked)
    uint64_t written_back_for = 0; // (the last_written its texels went into guest memory for: drawn_writeback.h)
    bool writeback_noted = false;  // (in the list of textures waiting for that)
    bool retiring = false;         // (evicted, its write-back's copies on the GPU: evict_retire.h; still found and used as any)
    uint64_t written_back_hash = 0; // (its memory's hash after that write-back: still its own texels there, or the CPU's since)
    uint64_t verify_hash = 0;      // (RX_VK_VERIFY_DIM: its guest memory's hash when last uploaded)
    uint64_t blocks_hash = 0;      // (claysong) decoded ASTC: its blocks' hash at its last whole upload, 0 when unknown (astc_reuse.h)
    uint64_t w107_head_hash = 0;   // (w107) edge hash of first 4 KB for <=4 KB false-sharing re-upload skip
    uint64_t w107_tail_hash = 0;   // (w107) edge hash of last 4 KB for <=4 KB false-sharing re-upload skip
    bool w107_edge_hash_valid = false;
    bool freed_listed = false;     // (finalized by the game and listed by blocks_hash: its image may serve a new texture)
    bool arrival_hole = false;     // (RX_VK_ARRIVAL_HOLD: uploaded with level 0 all zero in guest memory and its smallest level
                                   // not: its big levels still to be streamed in. Set and cleared by upload, read by texture_touch)
    uint64_t first_drawn_frame = 0; // (RX_VK_ARRIVAL_HOLD=3: the present it was last counted as drawn for the first time since a load)
    bool reuse_retire = false;     // (its image served one: it goes at the next texture_frame unless used again first)
    PackImage* pack = nullptr;     // (claysong) a texture pack's image its sampled views use instead: texture_pack.h
    uint32_t checked_epoch = 0;
    uint64_t last_frame = 0;  // the present it was last used in (the cache's age)
    uint32_t bound_frames = 0; // (w85) distinct frames this texture was bound (for pan eviction hysteresis)
    uint8_t reupload_count = 0; // (w162) how many times this non-GPU-written texture was evicted and recreated
    std::atomic<uint8_t> sieve_visited{0}; // (claysong) SIEVE (NSDI 2024) revisited bit: atomic for parallel recording fast path
    uint64_t first_render_frame = 0;   // the present it was first rendered into in (0: never)
    uint64_t last_render_frame = 0;    // the most recent present it was rendered into in (0: never)
    bool replaces_every_frame_rt = false; // (PAN-W83-1) true only when overwriting/aliasing a prior RT rendered within 2 frames
    uint64_t last_value = 0;  // the timeline value of the last submission that used it
    uint64_t bytes = 0;       // device memory it holds (the texels', or a sparse image's chunks)
    uint64_t pad = 0;         // (what the allocator gave it beyond that: padding and alignment; counted in the budget with bytes)
    uint32_t id = 0;          // (its creation number: diagnostics tell images at one address apart)
    uint64_t first_seen = 0;  // (the present it was made at)
    uint64_t owned_frame = 0; // (the present its storage was last noted as render targets' (gpu_owned))
    uint32_t key_layout = 0, key_cls = 0;   // (the key's storage layout and format class)
    bool vw_listed = false;   // (in the list of GPU-written textures of virtual pools: texture_flush_to_guest)
    uint64_t pool_key = 0;    // (a render target's image: its create info's key in the pool it goes to when the texture does)
    std::unordered_map<uint64_t, VkImageView> views;
    uint64_t view_mru_key[2]{0, 0};
    VkImageView view_mru_val[2]{VK_NULL_HANDLE, VK_NULL_HANDLE};
    void clear_view_mru() { view_mru_val[0] = view_mru_val[1] = VK_NULL_HANDLE; }
    uint64_t view_failed_frame = 0;   // (transient allocation failure: retry uncached views next frame, keep cached ones usable)
    struct BlockAttachment {
        VkImage image;
        VmaAllocation allocation;
        VkFormat format;
        uint32_t level;
    };
    std::vector<BlockAttachment> block_attachments;
    bool ubwc_no_storage = false;
    FmtList fmt_list;
#ifdef __ANDROID__
    uint64_t last_depth_sample_gen = 0;
    uint64_t last_depth_sample_rec_id = 0;
    VkCommandBuffer last_depth_sample_cmd = VK_NULL_HANDLE;
    bool depth_ro_clean = false;
    uint64_t depth_ro_clean_rec_id = 0;
    VkCommandBuffer depth_ro_clean_cmd = VK_NULL_HANDLE;
#endif
    // Wave 79 (RX_VK_W79_EXACT_MEMO): per-slice monotonic content generations and memo stamps.
    // whole_gen is bumped on any whole-texture write/upload/recreate/unknown-subresource write.
    // slice_gen[layer] is bumped on single-slice writes to (level == 0 && layer < kMemoSlices).
    struct MemoStamp {
        uint64_t h0 = 0;
        uint64_t h1 = 0;
        uint64_t valid_slice_gen = 0;
        uint64_t valid_whole_gen = 0;
        uint32_t pass_draws = 0;
        uint32_t skip_until_frame = 0;
        uint8_t miss_streak = 0;
        bool valid = false;
    };
    static constexpr uint32_t kMemoSlices = 48;
    uint64_t whole_gen = 1;
    uint64_t mip_gen = 1;
    uint64_t slice_gen[kMemoSlices]{
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    };
    uint64_t slice_writes[kMemoSlices]{};
    MemoStamp slice_memo[kMemoSlices]{};
    uint64_t slice_mip_valid_gen[kMemoSlices]{};
    uint64_t slice_mip_valid_whole_gen[kMemoSlices]{};
    uint32_t slice_mip_valid_levels[kMemoSlices]{};
    MemoStamp whole_memo{};
};

/// Makes texels [x, x + w) x [y, y + h) of level `level`, layers [first, first + count), of a sparse texture resident
/// (device memory bound to the sparse blocks they fall in) before anything writes them; true when they are (always,
/// for a texture that is not sparse). Without a rectangle: all of those layers, every level.
bool texture_resident(Texture* tex, uint32_t level, uint32_t first, uint32_t count, uint32_t x, uint32_t y, uint32_t w,
                      uint32_t h);
bool texture_resident(Texture* tex, uint32_t first, uint32_t count);
void texture_resident_queue(Texture* tex, uint32_t level, uint32_t layer, uint32_t x, uint32_t y, uint32_t w, uint32_t h);
void texture_resident_flush(Texture* tex);
/// What the replay's recording is: the main command buffer, and the one uploads and new images' layout changes go to
/// (submitted right before it, so nothing has to end a render pass for them)
void texture_begin_recording(VkCommandBuffer upload_cmd, uint64_t value);
/// true when anything was recorded into the upload command buffer since texture_begin_recording
bool texture_uploads_recorded();
/// (claysong) Before an upload command buffer ends mid-recording (replay_flush_upload): the texel route's pending BC3 group is
/// recorded into it, so none is left for a command buffer that is no longer recording
void texture_upload_chunk_ending();
/// The recording's upload command buffer, to record into (its first use orders it after the work before)
VkCommandBuffer upload_command_buffer();
/// A copy of an RGBA8 region (decoded ASTC kept as RGBA8) into a texture kept as BC3: through the encoder
bool texture_copy_into_bc(VkCommandBuffer cmd, Texture* src, uint32_t src_level, uint32_t src_layer, int sx, int sy,
                          Texture* dst, uint32_t dst_level, uint32_t dst_layer, int dx, int dy, uint32_t w, uint32_t h,
                          uint32_t layers);
/// A texture already found used again (its age, and its contents from guest memory when written since: texture_get's
/// second half)
Texture* texture_touch(Texture* tex, bool for_sampling);
/// texture_touch without the lock where it has nothing more to do (its contents up to date for this submission):
/// false when the full texture_touch is needed
bool texture_touch_quick(Texture* tex, bool for_sampling);
/// Changes with every submission (a texture touched in it is not checked again in it)
uint32_t texture_epoch();
/// Changes whenever a texture is destroyed (pointers to textures kept elsewhere go stale)
uint64_t texture_destroy_generation();
/// (claysong) Changes whenever a texture pack's override comes or goes, or its image becomes ready: the views texture_view_of
/// resolved go stale (vk_texture.cpp; texture_pack.h)
uint64_t texture_pack_generation();
/// (RX_VK_EXACT_STALE) Whether what was resolved to the texture of creation number `id` at generation `since`
/// still stands at generation `now` (texture_destroy_generation()): no generation between the two is that texture's going
/// or one that makes every resolved view stale. False for id 0 (nothing was resolved) and past what the log holds.
bool texture_still_resolved(uint32_t id, uint64_t since, uint64_t now);
/// (claysong) Whether t, listed at gpu, is still that texture with that image: not destroyed since (t is only compared until
/// it is found, so a freed one is never read). Replay thread
bool texture_alive(uint64_t gpu, const Texture* t, VkImage image);
// (claysong, RX_VK_FRAME_TRACE: time no other column has; totals in ns, the trace takes their differences)
int64_t texture_readback_wait_ns();   // (a read-back's submit and wait for the GPU: the write-backs before an eviction)
void texture_step_times(int64_t out[8]);
void texture_pool_counts(int64_t out[9]);   // (TEST, local: vk_texture.cpp)
int64_t texture_frame_ns();           // (texture_frame as a whole: each present's eviction, compaction and sweeps)
/// The texture an NVN texture's storage is (made and uploaded at first use, uploaded again when the CPU wrote its
/// storage since). null for formats and targets that have no image (buffers, unknown formats).
struct OutputTrialBacking {
    struct Image {
        VkImage image{};
        VmaAllocation allocation{};
        VkImageCreateInfo shape{};
        VkImageView view{};
        uint64_t serial{};
        uint64_t gpu{};
    };
    Image images[3]{};
    OutputTrialBacking() = default;
    OutputTrialBacking(const OutputTrialBacking&) = delete;
    OutputTrialBacking& operator=(const OutputTrialBacking&) = delete;
    ~OutputTrialBacking();
    bool matches(uint64_t serial, VkImage image) const;
};
std::unique_ptr<OutputTrialBacking> output_probe_backing(const nvn_tex* targets, bool fail_second,
                                                        unsigned& made, uint64_t& bytes);
void take_output_trial_image(const nvn_tex* t, const VkImageCreateInfo& shape, VkImage& image, VmaAllocation& allocation);
Texture* texture_get(const nvn_tex* t, bool for_sampling);
/// (claysong, RX_VK_TEX_AHEAD: texture_ahead.h) Textures made and uploaded before their first draw, while the frames are
/// light. The host's announcements: a texture the game made, and one it released (any thread)
void texture_ahead_made(const nvn_tex* t);
void texture_ahead_gone(const nvn_tex* t);
/// Once a game frame, with the frame's draws: the next frame's allowance, and the list of textures drawn kept
void texture_ahead_frame(int64_t draws);
/// In a submission's recording (its uploads have their command buffer), before its commands: what the allowance lets through
void texture_ahead_run();
/// A view of it: the view's levels and layers (all when v is null), as view_type, in the view's format
/// (attachment: one level, one layer; storage: one level, every layer, in a storage-capable format)
enum class ViewUse { Sample, Attachment, Storage };
struct TextureAttachment {
    VkImageView view = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkImage blocks = VK_NULL_HANDLE;   // A separate attachment holding the encoded blocks of a 3D BC mip
};
TextureAttachment texture_attachment(Texture* tex, const nvn_tex* t, const nvn_view* v);
void copy_block_attachment(VkCommandBuffer cmd, const Texture& tex, VkImage blocks, uint32_t level, uint32_t slice,
                           bool to_attachment);
struct ImgSubres {
    uint16_t base_level = 0;
    uint16_t levels = 0xFFFF;
    uint16_t base_layer = 0;
    uint16_t layers = 0xFFFF;
};
ImgSubres texture_view_subresource(const Texture* tex, const nvn_view* v, VkImageViewType view_type, ViewUse use);
VkImageView texture_view(Texture* tex, const nvn_tex* t, const nvn_view* v, VkImageViewType view_type, ViewUse use,
                         VkFormat* format_out = nullptr, VkFormat force_format = VK_FORMAT_UNDEFINED);
/// (claysong) The format rules texture_get and texture_view follow (vk_texture.cpp), shared with the pipeline state list
VkFormat image_format_of(VkFormat vf, bool astc_decoded);
VkFormat view_format_of(VkFormat image, bool astc_decoded, bool bc, int view_nvn, ViewUse use, VkFormat force_format);
/// (claysong) A view's NVN format over a texture of NVN format tex_nvn: R11G11B10F over one of the game's R11G11B10F targets that
/// the host made RGBX16F (host/scene_format.h: the scene's light, when a mod's tone map asks for it) is the texture's own, the format it holds; any
/// other as it is
inline int scene_view_format(int tex_nvn, int view_nvn) {
    return view_nvn == NVN_FORMAT_R11G11B10F && tex_nvn == NVN_FORMAT_RGBX16F ? tex_nvn : view_nvn;
}
/// The format a draw renders in on this device, into a texture of NVN format tex_nvn through a view of NVN format view_nvn
VkFormat attachment_format(int tex_nvn, int view_nvn);
/// The view format an NVN texture and view sample / render in
int view_nvn_format(const nvn_tex* t, const nvn_view* v);
/// The level and layer a view starts at (the texture's levels)
unsigned view_level(const nvn_view* v);
/// The image level of a texture level (the levels a texture left out read as its first)
unsigned image_level(const Texture* tex, unsigned level);
unsigned view_layer(const nvn_view* v);
/// The GPU wrote it (in the submission being recorded)
void texture_written(Texture* tex, const char* why = "?");   // (why: who wrote it)
/// The GPU wrote a single subresource (level, layer) of it (bumps slice_gen for level==0 && layer<8, else whole_gen)
void texture_written_slice(Texture* tex, int level, int layer, const char* why = "?");
/// (RX_VK_REPLAY_AB's state restore, vk_texture.cpp) note the textures written while on; copy them into twins; copy the
/// twins back (each a GPU write, the count returned); free the twins once the GPU is idle
void texture_ab_track(bool on);
void texture_ab_snapshot(VkCommandBuffer cmd, uint64_t budget_mb, int* taken, double* mb, int* left_out);
int texture_ab_restore(VkCommandBuffer cmd);
void texture_ab_release();
/// Wave 79 (RX_VK_W79_EXACT_MEMO): monotonic content generations for exact pass/dispatch memoization
uint64_t texture_next_memo_gen();
void texture_bump_slice(Texture* tex, int level, int layer);
void texture_bump_whole(Texture* tex);
/// The GPU writes [gpu, gpu + size) in the submission being recorded (a storage buffer, a buffer copy): textures over
/// it are uploaded again from guest memory once that submission is done
void texture_gpu_wrote(uint64_t gpu, uint64_t size);
/// The program the replay draws or dispatches with next (RX_VK_WATCH_TEX / RX_VK_WATCH_DIM logs name it)
void texture_watch_prog(uint64_t prog);
/// A pass renders into it (first_render_frame)
void texture_rendered(Texture* tex);
/// The presents so far (the frame number textures are aged by)
uint64_t texture_frame_no();
/// A texel buffer view over guest memory (texture targets of NVN_TEXTURE_TARGET_BUFFER, and image buffers)
VkBufferView texel_buffer_view(const nvn_tex* t, const nvn_view* v, bool storage);
/// Release an imported buffer's views immediately before its completed destruction (memory.cpp).
void release_texel_buffer_views(VkBuffer buffer);
/// The texture whose image was rendered for the window (present): t's own, or one rendered at its storage
Texture* texture_for_present(const nvn_tex* t);
void texture_complete_writes(uint64_t completed);
/// Ages the cache by one present; images nothing used for a while go, after the work that last read them
void texture_frame(uint64_t completed_value);
/// (RX_VK_ARRIVAL_BURST, vk_draw.cpp end of frame) zone_load: the zone-change test W168 uses (a load's few-draw frames);
/// world: the frame drew the world (64+ draws). Lifts the upload budget from the load until the arrival window ends or no
/// texture is left for a later frame, and logs each arrival
void texture_arrival_frame(bool zone_load, bool world);
/// (RX_VK_ARRIVAL_HOLD, the presenting thread, do_present) this present shows black: after a zone load the new zone is not
/// ready yet (texture_arrival_frame decides it once a frame)
bool texture_arrival_holding();
bool zone_warm_busy();   // (vk_draw.cpp, RX_VK_ARRIVAL_WARM: the arrival's early warm is still linking)
/// (claysong, #1879: vk_replay.cpp submit_give_back, any thread) The driver refused a submit for want of memory: the next
/// texture_frame frees every idle staging arena and the reaper's whole queue
void texture_memory_refused();
/// (RX_VK_TEX_BTREE_GET_FAST=check) Logs the dual-shadow parity summary when the window closes.
void texture_btree_fast_close();
void texture_released(const nvn_tex* t);
/// (diagnostics: what guest memory holds of a texture's storage now, level by level, logged)
void texture_log_guest(const Texture* t);
/// (diagnostics, the replay's lock held) the textures the GPU wrote in [gpu, gpu + size), appended to out
void texture_describe_written(uint64_t gpu, uint64_t size, std::string& out);
/// (a host hook's fast check, any thread) whether a texture the GPU wrote may lie in virtual pages [gpu, gpu + size)
bool texture_gpu_written_in(uint64_t gpu, uint64_t size);
bool texture_gpu_written_ever(uint64_t gpu, uint64_t size);   // (claysong) its list ever, without a lock: invalidate_quick
/// Textures the GPU wrote in [gpu, gpu + size) read back and written into their memory, block linear, as the GPU
/// would have left them there: before those virtual pages are unmapped or remapped (the work recorded before is
/// submitted; the replay's lock held). How many were.
int texture_flush_to_guest(uint64_t gpu, uint64_t size);
size_t texture_count();
uint64_t texture_made();
/// (and by kind: 0 colour targets, 1 depth, 2 ASTC or BC, 3 other; with their bytes)
void texture_made_kinds(uint64_t n[4], uint64_t bytes[4]);
void texture_unswizzle_stats(int64_t* bytes, int64_t* ns);
uint64_t texture_bytes();
/// A full memory barrier (all commands, all accesses): what separates dependent work for now
/// (why: its label in RX_VK_PASS_TIMING's barrier lines)
void full_barrier(VkCommandBuffer cmd, const char* why = "barrier (other)");
inline bool is_depth_texture(const Texture* t) {
    return t && (t->aspect & (VK_IMAGE_ASPECT_DEPTH_BIT | VK_IMAGE_ASPECT_STENCIL_BIT)) != 0;
}
/// Transitions a depth/stencil texture to `target` layout on `cmd` if its current layout differs (no-op for colour
/// textures or when already in `target`). When `discard` is true, `oldLayout` is UNDEFINED (caller guarantees the whole
/// image is overwritten next).
void texture_transition_layout(VkCommandBuffer cmd, Texture* tex, VkImageLayout target, bool discard = false);
#ifdef __ANDROID__
void texture_note_depth_sampled(VkCommandBuffer cmd, Texture* tex);
bool pretrans_depth_ro_on();
void texture_pretransition_external_depth_ro(VkCommandBuffer cmd, const Texture* active_depth);
#endif
/// Full barriers recorded and left out (RX_VK_BARRIER_DEDUPE_OFF=1: none), since the start
void barrier_stats(int64_t* made, int64_t* left_out);
/// (claysong) Set around a draw's sampled-texture lookups (vk_draw.cpp): a new ASTC texture there may wait for a later frame
/// once this frame's uploads passed their budget (texture_touch). Never for compute: a dispatch may bake what it reads once
extern thread_local bool upload_defer_ok;
/// The barrier a draw pass starts with: vk_texture.cpp, the rule above its definition (full where anything but draw passes came
/// since the last full barrier on cmd; else every earlier write made visible to the pass's fragment-side stages)
void pass_start_barrier(VkCommandBuffer cmd);
#ifdef __ANDROID__
struct PassDirtyEntry {
    const Texture* tex = nullptr;
    uint16_t level = 0;
    uint16_t layer = 0;
    bool whole = true;
};
struct PassDirtyTexs {
    static constexpr int kMax = 32;
    PassDirtyEntry entries[kMax]{};
    int n = 0;
    bool overflow = false;
    bool dirty_storage = false;
    uint64_t clear_gen = 0;
};
void pass_dirty_reset();
void pass_dirty_add(const Texture* t, int level = -1, int layer = -1);
void pass_dirty_note_storage();
bool pass_dirty_overlaps(const Texture* t, int level = -1, int layer = -1);
bool pass_dirty_has_overflow_or_storage();
bool pass_dirty_overlaps_gpu_range(uint64_t lo, uint64_t hi);
bool pass_start_barrier_for(VkCommandBuffer cmd,
                            const Texture* const* write_cols, const uint32_t* write_col_levels,
                            const uint32_t* write_col_layers, int n_cols,
                            const Texture* write_depth, uint32_t write_depth_level, uint32_t write_depth_layer,
                            const Texture* const* sampled_cols, size_t n_sampled_cols,
                            const Texture* const* sampled_extra, size_t n_sampled_extra,
                            bool clear_only, bool allow_dirty_skip = true);
#endif
void note_narrow_barrier(VkCommandBuffer cmd, bool covered_other_work);
bool android_narrow_all();
/// Pass starts with the fragment-stage barrier, since the start
int64_t pass_barriers_relaxed();
void texture_stats(int64_t* uploads, int64_t* astc_gpu, int64_t* bytes_uploaded);
/// (claysong) whether texture_read_texels' walk of r at that row stride (0: the region's own) and its own image stride
/// stays within avail bytes of the data it is given (overflow-checked: the stride is the game's)
bool texels_fit(const nvn_tex* t, const NVNcopyRegion* r, uint64_t row, uint64_t avail);
/// ReadTexels / WriteTexels: the CPU's copy of a region of the texture in guest memory (vk_texture.cpp)
void texture_read_texels(const nvn_tex* t, unsigned level, unsigned layer0, const NVNcopyRegion* r, uint8_t* dst,
                         uint64_t row, uint64_t img, bool write);

/// (claysong) Called first on a thread that the replaying thread may have made: on Linux a new thread inherits its maker's
/// affinity, the replay's one core inside a ReplayPin (vk_replay.cpp), until it registers with host/posix/win32_posix.c,
/// which gives it the process's affinity, as Windows starts a new thread. Nothing on Windows (vk_texture.cpp)
void helper_thread_start();

} // namespace mkwvk
