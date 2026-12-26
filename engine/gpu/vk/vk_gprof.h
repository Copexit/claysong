// GPU profile (diagnostics): RX_VK_PASS_TIMING=1 times the GPU's work with timestamps: every render
// pass, compute dispatch, barrier, texture/buffer copy, mirror sync, write-back and uniform write of the recordings' command buffers,
// and of their upload command buffers, each a pair of timestamps labelled by what it was. Every 600 presents it logs, per frame: the
// kinds of span with their totals, and the labels that took the most GPU time. The mesh fallback's work before each of its draws
// (vk_draw.cpp fallback_record: its fills, barriers and task and mesh dispatches) is a "fallback" span of its own, and the
// conversion of an indirect mesh draw's arguments (mesh_indirect_convert) a "meshconv" one: neither is in "dispatch" or "barrier".
// RX_VK_PASS_TIMING=2: also the runs of consecutive draws of one program inside the passes ("prog" lines: GPU ms by program key).
// A timestamp waits for the GPU to finish what came before it, so profiled spans add up to more than an unprofiled frame (the
// passes are ordered by full barriers anyway; the overlap that narrower barriers would allow is not measured here).
#pragma once

#include <cstdio>
#include <string>

#include "vk_internal.h"

namespace mkwvk {

bool gprof_on();
/// A recording begins in slot (its earlier work is done: its timings are collected first); the upload command buffer is the
/// recording's other one (submitted ahead of cmd, only when it has work)
void gprof_begin_recording(int slot, VkCommandBuffer cmd, VkCommandBuffer upload);
/// An async upload chunk flush switched slot's active upload command buffer to upload
void gprof_rebind_upload(int slot, VkCommandBuffer upload);
/// The recording is going to the GPU (upload_sent: with its upload command buffer)
void gprof_submitted(int slot, bool upload_sent);
/// A timed span begins in cmd (one at a time a command buffer: false when one is open already, or cmd is not a profiled one);
/// gprof_end closes it (its label: what it was; items: draws, copies...; bytes: copied)
bool gprof_begin(VkCommandBuffer cmd);
void gprof_end(VkCommandBuffer cmd, const std::string& label, int items = 1, uint64_t bytes = 0);
/// A draw of program key into the open pass (RX_VK_PASS_TIMING=2): the run of draws of one program is timed
void gprof_run(VkCommandBuffer cmd, uint64_t key);
/// The slot's work completed: its spans are added to the totals
void gprof_collect(int slot);
/// Every 120 presents (frames of them): every 600 until steady-state, then every 120
void gprof_report(int frames, int64_t total_presents = 0, double avg_draws = 0.0);

/// (RX_VK_DEBUG_LABELS=1, diag) VK_EXT_debug_utils labels in the command buffers, recorded in order through RX_VK_RECORDER: each
/// render pass ("pass WxH f<format> <n>c[+d]") with the runs of one program inside it ("prog <key>"), and each compute dispatch
/// ("dispatch prog <key>"). A driver's u_trace (Turnip: cmd_buffer_annotation) shows them as named GPU spans, with no timestamp
/// and no drain of RX_VK_PASS_TIMING=2. Off (the default): dlabel_on() is one load of a bool, and nothing is recorded
extern bool g_dlabel_on;
inline bool dlabel_on() { return g_dlabel_on; }
/// After the instance is made: on when the switch is set and the driver has vkCmdBeginDebugUtilsLabelEXT
void dlabel_init();
void dlabel_begin(VkCommandBuffer cmd, const char* text);
void dlabel_end(VkCommandBuffer cmd);
/// A render pass's label (after its begin) and its end (before its end): dlabel_run's label of the open run is closed first
void dlabel_pass_begin(VkCommandBuffer cmd, const char* text);
void dlabel_pass_end(VkCommandBuffer cmd);
/// A draw of program key in the open pass: a new "prog <key>" label when the program changed
void dlabel_run(VkCommandBuffer cmd, uint64_t key);
/// A compute dispatch's label to the end of the scope
struct DlabelDispatch {
    VkCommandBuffer cmd = VK_NULL_HANDLE;
    DlabelDispatch(VkCommandBuffer c, uint64_t key) {
        if (!dlabel_on()) return;
        char l[48];
        snprintf(l, sizeof l, "dispatch prog %016llx", (unsigned long long)key);
        dlabel_begin(c, l);
        cmd = c;
    }
    ~DlabelDispatch() {
        if (cmd) dlabel_end(cmd);
    }
    DlabelDispatch(const DlabelDispatch&) = delete;
    DlabelDispatch& operator=(const DlabelDispatch&) = delete;
};

/// A span of a scope: closed by the destructor with its label (items and bytes set while it is open)
struct GprofSpan {
    VkCommandBuffer cmd;
    const char* label;
    int items = 1;
    uint64_t bytes = 0;
    bool on = false;
    GprofSpan(VkCommandBuffer c, const char* l) : cmd(c), label(l) {
        if (gprof_on()) on = gprof_begin(c);
    }
    ~GprofSpan() {
        if (on) gprof_end(cmd, label, items, bytes);
    }
    GprofSpan(const GprofSpan&) = delete;
    GprofSpan& operator=(const GprofSpan&) = delete;
};

} // namespace mkwvk
