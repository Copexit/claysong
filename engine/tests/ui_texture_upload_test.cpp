#include <vulkan/vulkan.h>
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <string>
#include <vector>

// (the painter's texture uploader, gpu/vk/vk_paint.cpp upload, pixels and reap, cut out by tests/test_ui_texture_upload.py,
// over a model of the Vulkan calls and memory it makes)
static void require(bool ok, const char* why) {
    if (!ok) { std::fprintf(stderr, "FAIL: %s\n", why); std::exit(1); }
}
using VmaAllocation = void*;
using Col = uint32_t;
enum class Format { kAlpha8, kRgba8 };
struct { VkDevice device{}; bool hdr=false; bool offscreen=false; } dev;
// (with no window, what the overlays let go waits for the timeline too: vk_replay.cpp's two, as a test sets them)
uint64_t retirement=0, timeline_done=0;
uint64_t vk_retirement_value() { return retirement; }
uint64_t vk_timeline_completed() { return timeline_done; }
Col hdr10_of(Col c, float) { std::abort(); return c; }
bool srgb_target=false, coherent=false;
int64_t presents=0;
/* RING */
/* TEXTURE */
/* STATE */
struct Buffer { std::vector<uint8_t> cpu, visible; bool coherent; };
struct Image { unsigned w,h,bpp; std::vector<uint8_t> bytes; VmaAllocation allocation; };
struct Copy { VkBuffer buffer; VkImage image; std::vector<VkBufferImageCopy> regions; };
std::map<VkBuffer, Buffer> buffers;
std::map<VkImage, Image> images;
std::map<VkImageView, VkImage> views;
std::map<VkDescriptorSet, VkImageView> sets;
std::vector<Copy> pending;
uintptr_t serial=10;
unsigned flushes=0, barriers=0;
uint64_t flushed_bytes=0;
std::string fault;
template<class T> T handle() { return reinterpret_cast<T>(++serial); }
bool create_buffer(uint64_t size, VkBufferUsageFlags usage, bool host_visible, VkBuffer& buffer, VmaAllocation& allocation, void** mapped) {
    require(size && usage==VK_BUFFER_USAGE_TRANSFER_SRC_BIT && host_visible,"mapped transfer staging request");
    if(fault=="buffer") return false;
    buffer=handle<VkBuffer>(); auto& b=buffers[buffer]; b.cpu.assign((size_t)size,0x99); b.visible.assign((size_t)size,0xcc); b.coherent=coherent;
    allocation=&b; *mapped=b.cpu.data(); return true;
}
void flush_mapped(VmaAllocation allocation,uint64_t size) {
    auto found=std::find_if(buffers.begin(),buffers.end(),[&](auto& item){return &item.second==allocation;});
    require(found!=buffers.end(),"flush must name the staging allocation");
    auto& b=found->second; require(size && size<=b.cpu.size(),"flush range must be within the staging allocation");
    std::copy_n(b.cpu.begin(),(size_t)size,b.visible.begin()); flushes++; flushed_bytes=size;
}
bool create_image(const VkImageCreateInfo& ci,VkImage& image,VmaAllocation& allocation) {
    if(fault=="image") return false;
    const unsigned bpp=ci.format==VK_FORMAT_R8_UNORM?1:4;
    image=handle<VkImage>(); allocation=reinterpret_cast<void*>(++serial);
    images[image]={ci.extent.width,ci.extent.height,bpp,std::vector<uint8_t>((size_t)ci.extent.width*ci.extent.height*bpp,0x77),allocation};
    return true;
}
VKAPI_ATTR VkResult VKAPI_CALL vkCreateImageView(VkDevice,const VkImageViewCreateInfo* ci,const VkAllocationCallbacks*,VkImageView* view) {
    if(fault=="view") return VK_ERROR_OUT_OF_DEVICE_MEMORY;
    require(images.count(ci->image),"view must refer to a live image");
    if(images.at(ci->image).bpp==1) require(ci->components.a==VK_COMPONENT_SWIZZLE_R && ci->components.r==VK_COMPONENT_SWIZZLE_ONE,"coverage seen as white, its alpha the R channel");
    *view=handle<VkImageView>(); views[*view]=ci->image; return VK_SUCCESS;
}
VKAPI_ATTR VkResult VKAPI_CALL vkAllocateDescriptorSets(VkDevice,const VkDescriptorSetAllocateInfo* ai,VkDescriptorSet* out) {
    require(ai->descriptorSetCount==1,"one set a texture");
    if(fault=="descriptor") return VK_ERROR_OUT_OF_POOL_MEMORY;
    *out=handle<VkDescriptorSet>(); sets[*out]=VK_NULL_HANDLE; return VK_SUCCESS;
}
VKAPI_ATTR void VKAPI_CALL vkUpdateDescriptorSets(VkDevice,uint32_t n,const VkWriteDescriptorSet* w,uint32_t,const VkCopyDescriptorSet*) {
    require(n==1 && sets.count(w->dstSet) && views.count(w->pImageInfo->imageView) &&
            w->pImageInfo->imageLayout==VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,"descriptor names the texture's view");
    sets[w->dstSet]=w->pImageInfo->imageView;
}
VKAPI_ATTR VkResult VKAPI_CALL vkFreeDescriptorSets(VkDevice,VkDescriptorPool,uint32_t n,const VkDescriptorSet* s) {
    for(uint32_t i=0;i<n;i++) require(sets.erase(s[i])==1,"set lifetime");
    return VK_SUCCESS;
}
VKAPI_ATTR void VKAPI_CALL vkDestroyImageView(VkDevice,VkImageView view,const VkAllocationCallbacks*) {
    for(auto& s:sets) require(s.second!=view,"set must be freed before its view");
    require(views.erase(view)==1,"view lifetime");
}
void destroy_image(VkImage image,VmaAllocation allocation) {
    require(images.count(image) && images.at(image).allocation==allocation,"image allocation ownership");
    for(auto& v:views) require(v.second!=image,"view must be destroyed before image");
    images.erase(image);
}
void destroy_buffer(VkBuffer buffer,VmaAllocation allocation) {
    require(buffers.count(buffer) && &buffers.at(buffer)==allocation,"staging allocation ownership"); buffers.erase(buffer);
}
void layout(VkCommandBuffer,VkImage image,VkImageLayout,VkImageLayout,VkPipelineStageFlags2,VkAccessFlags2,VkPipelineStageFlags2,VkAccessFlags2) {
    require(images.count(image),"barrier image must be live"); barriers++;
}
VKAPI_ATTR void VKAPI_CALL vkCmdCopyBufferToImage(VkCommandBuffer,VkBuffer buffer,VkImage image,VkImageLayout layout,uint32_t count,const VkBufferImageCopy* copies) {
    require(buffers.count(buffer) && images.count(image) && count && layout==VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,"valid copy resources");
    pending.push_back({buffer,image,std::vector<VkBufferImageCopy>(copies,copies+count)});
}
void submit() {
    // GPU execution happens after recording returns, not at vkCmdCopyBufferToImage.
    // A flush after recording but before submission is also valid Vulkan usage.
    for(auto& c:pending) {
        require(buffers.count(c.buffer) && images.count(c.image),"submitted resources must remain live");
        auto& b=buffers.at(c.buffer); auto& im=images.at(c.image); auto& bytes=b.coherent?b.cpu:b.visible;
        for(auto& r:c.regions) {
            require(r.bufferOffset%4==0 && r.imageOffset.x>=0 && r.imageOffset.y>=0,"copy offset/alignment");
            require(r.imageOffset.x+r.imageExtent.width<=im.w && r.imageOffset.y+r.imageExtent.height<=im.h,"copy rectangle bounds");
            for(unsigned y=0;y<r.imageExtent.height;y++) {
                const size_t src=(size_t)r.bufferOffset+(size_t)y*r.imageExtent.width*im.bpp;
                const size_t dst=((size_t)(r.imageOffset.y+y)*im.w+r.imageOffset.x)*im.bpp;
                require(src+r.imageExtent.width*im.bpp<=bytes.size(),"staging copy bounds");
                std::copy_n(bytes.begin()+src,r.imageExtent.width*im.bpp,im.bytes.begin()+dst);
            }
        }
    }
    pending.clear();
}
static void logf(const char*, ...) {}   // (give_set's line, once: no log here)
/* UPLOADER */
static std::vector<uint8_t> pattern(unsigned w,unsigned h,bool alpha,unsigned seed) {
    std::vector<uint8_t> px((size_t)w*h*(alpha?1:4));
    for(unsigned y=0;y<h;y++) for(unsigned x=0;x<w;x++) {
        const size_t i=(size_t)y*w+x;
        if(alpha) { px[i]=uint8_t(x*23+y*31+seed*53); continue; }
        px[i*4]=uint8_t(x*17+y*3+seed*13); px[i*4+1]=uint8_t(x*5+y*19+seed*29);
        px[i*4+2]=uint8_t(x*11+y*7+seed*41); px[i*4+3]=uint8_t(x*23+y*31+seed*53);
    }
    return px;
}
static void init_pixels(Texture& tex,bool alpha,bool kept,unsigned seed) {
    tex.w=8; tex.h=6; tex.format=alpha?Format::kAlpha8:Format::kRgba8; tex.kept=kept; tex.pixels=pattern(8,6,alpha,seed);
}
/// tex as up on the GPU already, its image holding pattern seed 1
static void install_existing(Texture& tex,bool alpha) {
    tex.image=handle<VkImage>(); tex.alloc=reinterpret_cast<void*>(++serial); tex.view=handle<VkImageView>(); tex.set=handle<VkDescriptorSet>();
    images[tex.image]={8,6,alpha?1u:4u,pattern(8,6,alpha,1),tex.alloc}; views[tex.view]=tex.image; sets[tex.set]=tex.view; tex.up=true;
}
/// tex given back as user_texture_release gives it (vk_paint.cpp): its image, view and set to the dead list
static void release(Texture& tex) {
    Dead d{presents}; d.image=tex.image, d.alloc=tex.alloc, d.view=tex.view, d.set=tex.set; dead.push_back(d);
    tex.image=VK_NULL_HANDLE; tex.view=VK_NULL_HANDLE; tex.set=VK_NULL_HANDLE;
}
// In a window the overlays are recorded into each present's copy (vk_replay.cpp present_image), and the CPU knows a copy is
// done on the GPU only from present_image's wait for its frame slot: at present M, the copy of present M - S, S the ring's
// slots (present_slots_for: 3, and while frame generation's sets are on the game's timeline a slot per frame of two sets, up
// to kPresentSlotsMax). Presented ahead, a set's copies go to the GPU together, behind the game's next frame, so the GPU may
// be that far behind. What the copy of present used_at used (gone(): let go) must live through every ring's presents in
// flight, and still be let go after them
template<class Gone> static void ring_retire(int64_t used_at, Gone gone, const char* what) {
    int most=0, most_fg=0; bool most_two=false;
    for(int fg=0; fg<=8; fg++) for(bool two:{false,true}) {
        const int s=present_slots_for(fg,two);
        if(s>most) most=s, most_fg=fg, most_two=two;
    }
    for(int64_t m=used_at+1; m<=used_at+2*kPresentSlotsMax+2; m++) {
        presents=m; reap(false);
        if(gone() && m-used_at<most) {
            std::fprintf(stderr,"FAIL: %s, let go %lld presents after the copy that used it, while present_image keeps %d copies "
                         "in flight (frame generation %dx%s, present_slots_for): the GPU could still read it\n",what,
                         (long long)(m-used_at),most,most_fg,most_two?", two sets on the game's timeline":"");
            std::exit(1);
        }
    }
    require(gone(),"what the overlays let go is let go once the presents in flight are done");
}
static void finish(Texture& tex) {
    release(tex); reap(true);
    require(buffers.empty() && images.empty() && views.empty() && sets.empty() && dead.empty(),"retirement must release all resources");
}
int main(int argc,char**argv) {
    require(argc==3,"fixture arguments"); std::string mode=argv[1]; coherent=std::string(argv[2])=="coherent";
    if(mode=="headless") dev.offscreen=true, retirement=7;   // (no window: RX_VK_SHOT_MENU's overlays, recorded on the timeline)
    const bool alpha=mode.rfind("alpha",0)==0;
    const bool dirty=mode.find("dirty")!=std::string::npos;
    Texture tex; init_pixels(tex,alpha,dirty,2);
    if(mode=="idle") {   // (up, nothing changed: no upload)
        install_existing(tex,alpha); require(upload({},tex) && buffers.empty() && pending.empty() && !flushes,"an unchanged texture has no upload");
        finish(tex); return 0;
    }
    if(mode=="destroy") { install_existing(tex,alpha); finish(tex); require(!flushes && pending.empty(),"destroy has no staging upload"); return 0; }
    if(mode=="ring-destroy") {   // (a texture given back: last sampled by the copy of present 5)
        install_existing(tex,alpha); presents=5; release(tex);
        ring_retire(5,[]{ return images.empty() && views.empty() && sets.empty(); },"a texture given back");
        require(buffers.empty() && dead.empty(),"ring-destroy: all released");
        return 0;
    }
    auto expected=pattern(8,6,alpha,2);
    if(dirty) {   // (a kept texture, up, two rects of it changed: those alone uploaded)
        install_existing(tex,alpha); expected=pattern(8,6,alpha,1);
        const std::vector<Texture::Rect> rects{{0,1,2,2},{5,4,3,2}};
        tex.updates=rects;
        const unsigned bpp=alpha?1:4;
        for(auto& r:rects) for(int y=r.y;y<r.y+r.h;y++) for(int x=r.x;x<r.x+r.w;x++)
            for(unsigned ch=0;ch<bpp;ch++) expected[((size_t)y*8+x)*bpp+ch]=tex.pixels[((size_t)y*8+x)*bpp+ch];
    }
    if(mode=="failure-descriptor") {   // (no set to be had, the pool spent: the image is uploaded, its draws wait for one)
        fault="descriptor"; srgb_target=alpha;
        require(upload({},tex),"a texture with no descriptor set is still uploaded");
        require(tex.up && tex.image && tex.view && !tex.set && pending.size()==1,"no set: uploaded, only its draws wait");
        fault.clear();
        require(upload({},tex) && tex.set && pending.size()==1,"its set made at the next upload, nothing copied again");
        VkImage image=pending[0].image; submit();
        require(images.at(image).bytes==expected,"GPU must see the texture's bytes");
        finish(tex); std::puts("PASS: production UI texture upload visibility and failure/retirement controls");
        return 0;
    }
    if(mode.rfind("failure-",0)==0) {
        fault=mode.substr(8);
        require(!upload({},tex),"a failed create says so");
        require(!tex.up && !tex.image && !tex.view && !tex.set && !tex.pixels.empty(),"failed create must remain retryable");
        require(buffers.empty() && images.empty() && views.empty() && sets.empty() && dead.empty() && pending.empty() && !flushes,
                "failed create must not flush or record");
        fault.clear();
    }
    srgb_target=alpha;
    require(upload({},tex),"upload");
    require(tex.up && tex.set && pending.size()==1 && barriers==2,"successful upload publication/recording");
    require(dirty ? tex.updates.empty() && !tex.pixels.empty() : tex.pixels.empty(),"a kept texture keeps its pixels, another lets them go");
    require(flushes<=1,"one staging range is sufficient");
    auto& staged=buffers.at(pending[0].buffer); if(flushes) require(flushed_bytes<=staged.cpu.size() && flushed_bytes>0,"flush must cover the packed staging range");
    VkImage image=pending[0].image; submit();
    require(images.at(image).bytes==expected,"GPU must see expected RGBA/alpha bytes and preserve untouched pixels");
    if(dev.offscreen) {
        presents=kFramesLater; timeline_done=6;   // (the presents counted too, and the timeline)
        reap(false); require(!buffers.empty(),"headless: staging must live until the timeline is past its last use");
        timeline_done=7; reap(false); require(buffers.empty(),"headless: staging retires once the timeline is past it");
    } else {
        ring_retire(0,[]{ return buffers.empty(); },"an upload's staging buffer");
    }
    finish(tex); std::puts("PASS: production UI texture upload visibility and failure/retirement controls");
}
