#define _CRT_SECURE_NO_WARNINGS
#include <vulkan/vulkan.h>
#include "part_adaptive_fast.h"
#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <exception>
#include <map>
#include <condition_variable>
#include <mutex>
#include <set>
#include <string>
#include <thread>
#include <unordered_map>
#include <utility>
#include <vector>
namespace part_adaptive_fast = mkwvk::part_adaptive_fast;
static void require(bool ok,const char* why) { if(!ok) { std::fprintf(stderr,"FAIL: %s\n",why); std::exit(1); } }
struct Allocation { std::vector<uint8_t> cpu,visible; };
using VmaAllocation=Allocation*;
struct { VkDevice device{}; VkQueue queue{}; VkPhysicalDeviceProperties props{}; std::mutex present_mu; } dev;
std::map<VkBuffer,Allocation> buffers;
uintptr_t serial=100;
template<class T> T handle() { return reinterpret_cast<T>(++serial); }
bool coherent=false,fail_buffer=false;
unsigned flushed=0,queued=0;
namespace rec {   // (vk_recorder.h's RX_VK_RECORDER_OWN marks, as they are with the recorder off)
inline void slot_begin(uint64_t) {}
inline void slot_done() {}
inline uint64_t produced() { return 0; }
struct OwnSlot { OwnSlot() {} ~OwnSlot() {} };   // (a scope, as the real one)
inline bool parts_wanted() { return false; }   // (RX_VK_RECORDER_PARTS: no recorder thread here, its parts made as before)
}   // namespace rec
uint64_t rec_end_pos[64];   // (vk_replay.cpp: each slot's end in the recorder's ring)
void logf(const char*,...) {}
// (vk_draw.cpp, adaptive simulated turf: a recording's demand samples read back at the slot's next begin; none taken here)
void invalidate_mapped(VmaAllocation,uint64_t) {}
struct RecordingRes;
void sim_turf_begin_recording(RecordingRes&) {}
bool create_buffer(uint64_t size,VkBufferUsageFlags,bool,VkBuffer& buffer,VmaAllocation& allocation,void** mapped,bool=false) {
    if(fail_buffer) return false;
    buffer=handle<VkBuffer>(); auto& a=buffers[buffer]; a.cpu.assign((size_t)size,0x9a); a.visible.assign((size_t)size,0xc3);
    allocation=&a; *mapped=a.cpu.data(); return true;
}
void destroy_buffer(VkBuffer buffer,VmaAllocation allocation) { require(&buffers.at(buffer)==allocation,"allocation owner"); buffers.erase(buffer); }
void flush_mapped(VmaAllocation allocation,uint64_t size) {
    if(!size)return;
    require(allocation && size<=allocation->cpu.size(),"valid stream flush range");
    std::copy_n(allocation->cpu.begin(),(size_t)size,allocation->visible.begin()); flushed++;
}
/* RES */
std::deque<RecordingRes> res;
thread_local RecordingRes* cur=nullptr;
const uint64_t kStream=1024;
constexpr VkBufferUsageFlags kStreamUse=VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT|VK_BUFFER_USAGE_STORAGE_BUFFER_BIT|VK_BUFFER_USAGE_TRANSFER_SRC_BIT|VK_BUFFER_USAGE_TRANSFER_DST_BIT|VK_BUFFER_USAGE_INDEX_BUFFER_BIT|VK_BUFFER_USAGE_VERTEX_BUFFER_BIT;
std::atomic<uint64_t> stream_extra{0},stream_grown{0},stream_peak{0},pools_extra{0};
struct BufferRef { VkBuffer buffer{}; uint64_t offset=0,size=0,address=0; };
void draw_flush_recording(int slot);
/* STREAM */
VkCommandBuffer rec_cmd{};
uint64_t rec_value=0,targets_serial=0;
VkBuffer zero_buffer{}; VmaAllocation zero_alloc{};
VkDescriptorPool make_pool(uint32_t = 0) { return handle<VkDescriptorPool>(); }
uint32_t pool_shift_first() { return 1; }   // (vk_draw.cpp: a slot's pool starts at half the size)
std::atomic<uint64_t> pools_grown{0};
VKAPI_ATTR VkResult VKAPI_CALL vkResetDescriptorPool(VkDevice,VkDescriptorPool,VkDescriptorPoolResetFlags) { return VK_SUCCESS; }
VKAPI_ATTR void VKAPI_CALL vkDestroyDescriptorPool(VkDevice,VkDescriptorPool,const VkAllocationCallbacks*) {}
struct Pass {}; Pass& pass() { static Pass p;return p; }
bool work_since_barrier=false;
struct CmdBound { void reset() {} };   // (vk_draw.cpp's: what the command buffer has bound, forgotten by a new recording)
CmdBound& bound() { static CmdBound b; return b; }
void descriptors_disturbed() {}
std::unordered_map<int,int>& handle_hits() { static std::unordered_map<int,int> h;return h; }
struct BankCache { uint64_t at=0; };
std::array<std::array<BankCache,2>,2>& bank_cache() { static std::array<std::array<BankCache,2>,2> b;return b; }
void make_dummies() {}
void make_depth_dummies() {}
void tex_desc_memo_begin_recording() {}   // (vk_draw.cpp: the memos a recording begins afresh, none kept here)
void pipe_fast_begin_recording() {}
void cmd_fast_begin_recording() {}
void desc_span_fast_begin_recording() {}
void ubo_ssbo_fast_begin_recording() {}
void mesh_conv_begin_recording() {}   // (vk_draw.cpp: no indirect mesh draws converted here)
/* FLUSH */
/* BEGIN */
struct Recording { int slot;VkCommandBuffer cmd,upload,init; VkFence fence;uint64_t value=1,batch=0,part=0;bool submitted=false; size_t upload_idx=0; part_adaptive_fast::UploadSlotState upload_state{true, true}; int adaptive_mode = 2; bool upload_eager = false; };
thread_local Recording* up_rec=nullptr;
struct {
    std::atomic<uint64_t> parts{0}, lazy_skips{0}, mismatches{0};
    std::atomic<bool> active{false};
} part_adaptive_check;   // (vk_replay.cpp: RX_VK_PART_ADAPTIVE=check)
struct Expected { BufferRef ref;std::vector<uint8_t> bytes; };
std::map<VkCommandBuffer,std::vector<Expected>> expected;
std::vector<int> submitted_slots;
std::map<VkCommandBuffer,int> slots;
bool texture_uploads_recorded() { return true; }
void gprof_submitted(int,bool) {}
void gpu_time_end(Recording&) {}
std::map<VkCommandBuffer,int> ended;
VKAPI_ATTR VkResult VKAPI_CALL vkEndCommandBuffer(VkCommandBuffer c) { ended[c]++; return VK_SUCCESS; }
VkSemaphore timeline{},rec_timeline{};
uint64_t rec_seq=0;
std::mutex rec_map_mu;
// (the readback's part bookkeeping and the held-submit flag: gpu/vk/vk_replay.cpp)
uint64_t rec_part_next = 0;
std::map<uint64_t,uint64_t> part_rec;
std::condition_variable rec_map_cv;
std::atomic<bool> pend_held{false};
std::multimap<uint64_t,uint64_t> value_rec;
std::set<uint64_t> rec_open_values;
struct { std::vector<VkCommandBufferSubmitInfo> cbs;uint64_t signal=0,rec=0;bool any_signal=false;uint64_t reflex=0; } pend;
uint64_t reflex_frame() { return 0; }   // (vk_reflex.cpp: no Reflex here)
const void* reflex_submit_id(const void* next, uint64_t = ~0ull) { return next; }   // (vk_reflex.cpp: no tag without Reflex)
uint64_t batch_next=0;std::chrono::steady_clock::time_point pend_since;
bool batch=false;bool batch_on() { return batch; }
int flush_reason=0;constexpr int FR_CAP=1,FR_OTHER=0;bool batch_gpu_idle() { return false; }
void device_lost() { require(false,"unexpected device loss"); }
void note_timeline_sent(uint64_t) {}
bool memory_sparse_wait(VkSemaphoreSubmitInfo*) { return false; }   // (vk_memory.cpp: no sparse mirror binds here)
void host_read_barrier(VkCommandBuffer) {}   // (vk_replay.cpp: the GPU's writes made visible to the host's reads, not the stream's)
VkResult submit_or_retry(const VkSubmitInfo2& si, VkFence fence) { return vkQueueSubmit2(dev.queue, 1, &si, fence); }   // (vk_replay.cpp: no refusal here)
#define PROF(x) ((void)0)
VKAPI_ATTR VkResult VKAPI_CALL vkQueueWaitIdle(VkQueue) { return VK_SUCCESS; }
VKAPI_ATTR VkResult VKAPI_CALL vkQueueSubmit2(VkQueue,uint32_t count,const VkSubmitInfo2* submits,VkFence) {
    for(unsigned i=0;i<count;i++) for(unsigned j=0;j<submits[i].commandBufferInfoCount;j++) {
        auto cmd=submits[i].pCommandBufferInfos[j].commandBuffer;
        if(slots.count(cmd))submitted_slots.push_back(slots.at(cmd));
        for(auto& e:expected[cmd]) {
            auto& a=buffers.at(e.ref.buffer);auto& seen=coherent?a.cpu:a.visible;
            require(e.ref.offset+e.bytes.size()<=seen.size(),"consumer bounds");
            require(std::equal(e.bytes.begin(),e.bytes.end(),seen.begin()+e.ref.offset),"GPU draw input must see the CPU-authored bytes");
        }
    }
    queued++;return VK_SUCCESS;
}
void queue_flush_locked() {
    if(pend.cbs.empty())return;
    VkSubmitInfo2 si{VK_STRUCTURE_TYPE_SUBMIT_INFO_2};si.commandBufferInfoCount=(uint32_t)pend.cbs.size();si.pCommandBufferInfos=pend.cbs.data();
    vkQueueSubmit2(dev.queue,1,&si,VK_NULL_HANDLE);pend.cbs.clear();
}
uint64_t occ_part_lo = UINT64_MAX, occ_part_hi = 0;   // (vk_replay.cpp, RX_VK_OCC_COPY: the recording's queries, forgotten at its submit)
// (vk_replay.cpp, RX_VK_RECORDER_PARTS: a part's end and submit for the recorder thread, never asked for here: rec::parts_wanted)
struct PartSubmit { Recording* r; uint64_t value, seq, reflex; bool uploads, signal_value, upload_begun; };
void post_part_submit(const PartSubmit&) { require(false, "a part handed to a recorder thread"); }
/* SUBMIT */
static Recording recording(int slot) {
    Recording r{slot,handle<VkCommandBuffer>(),handle<VkCommandBuffer>(),handle<VkCommandBuffer>(),handle<VkFence>()};
    slots[r.cmd]=slot; return r;
}
static void write(Recording& r,size_t bytes,unsigned seed) {
    std::vector<uint8_t> data(bytes);for(size_t i=0;i<bytes;i++)data[i]=uint8_t(i*37+seed*61);
    BufferRef ref=stream_copy(data.data(),data.size());require(ref.buffer!=VK_NULL_HANDLE && ref.size==bytes,"stream copy accepted");
    expected[r.cmd].push_back({ref,std::move(data)});
}
int main(int argc,char**argv) {
    require(argc==3,"fixture arguments");std::string mode=argv[1];coherent=std::string(argv[2])=="coherent";
    dev.props.limits.minUniformBufferOffsetAlignment=256;dev.props.limits.minStorageBufferOffsetAlignment=64;
    // (first-stream-failure: the slot's first stream cannot be made, as when host-visible memory runs out at a recording's start)
    fail_buffer=mode=="first-stream-failure";
    Recording a=recording(0);draw_begin_recording(0,a.cmd,1);
    fail_buffer=false;
    if(mode=="first-stream-failure") {
        require(res[0].streams.empty() && !res[0].stream && res[0].si==0,"the slot has no stream");
        submit_recording(a);require(!flushed && a.submitted,"a recording without a stream submits with nothing to flush");
        std::puts("PASS: a recording whose first stream could not be made");return 0;
    }
    if(mode=="empty") { submit_recording(a);require(!flushed,"empty recording must not flush old bytes");return 0; }
    write(a,701,1);
    if(mode=="grow" || mode=="reuse") {
        write(a,3107,2);write(a,1100011,3);require(res[0].si==2,"exercise multiple grown streams");
    }
    if(mode=="allocation-failure") {
        fail_buffer=true;std::vector<uint8_t> large(3000,9);auto missing=stream_copy(large.data(),large.size());fail_buffer=false;
        require(!missing.buffer && res[0].si==0,"failed growth must leave the current stream usable");
    }
    batch=mode=="batch";submit_recording(a);
    if(batch) {require(queued==0,"batch retained before queue use");queue_flush_locked();}
    if(mode=="reuse") {
        expected[a.cmd].clear();draw_begin_recording(0,a.cmd,2);require(res[0].si==0 && res[0].used==0 && res[0].streams.size()==3,"real begin resets used range and retains grown streams");
        write(a,69,7);part_adaptive_fast::mark_upload_begun(a.upload_state);submit_recording(a);
    }
    require(a.submitted,"healthy recording submitted");
    require(ended[a.upload] && ended[a.upload]==ended[a.cmd] && !part_adaptive_check.mismatches,"uploads begun are ended with their recording");
    std::puts("PASS: production draw stream input visibility and submission paths");
}
