/* Claysong FFmpeg-free video decoder stub for fast Android validation.
   Matches nn_video.c's exact state machine (INPUT_LIMIT backpressure, dec_flush
   clearing eos and setting stopped=1, dec_acquire returning a free slot or
   RESULT_NO_OUTPUT only when all slots are busy). */
#include "hos.h"
#include <windows.h>
#include <stdint.h>
#include <string.h>

#define RESULT_NO_OUTPUT  0x2a1ca
#define RESULT_INPUT_FULL 0x1c266f
#define PREF_MAGIC 0x46455250u
#define MAX_SLOTS 16
#define MAX_DECS 8
#define INPUT_LIMIT 16

typedef struct { uint32_t magic; uint16_t w, h; uint32_t format, tiling; } StubPref;

typedef struct {
    uint64_t guest_dec;
    int in_use;
    int w, h;
    uint8_t reg[MAX_SLOTS];
    uint8_t busy[MAX_SLOTS];
    uint8_t slot_last[MAX_SLOTS];
    int64_t slot_pts[MAX_SLOTS];
    int64_t last_pts;
    int eos;
    int stopped;
    int pending;
    int submits;
} StubDec;

static StubDec g_decs[MAX_DECS];

static StubDec *dec_find(uint64_t guest_dec, int create) {
    for (int i = 0; i < MAX_DECS; i++)
        if (g_decs[i].in_use && g_decs[i].guest_dec == guest_dec) return &g_decs[i];
    if (!create) return NULL;
    for (int i = 0; i < MAX_DECS; i++) {
        if (!g_decs[i].in_use) {
            memset(&g_decs[i], 0, sizeof g_decs[i]);
            g_decs[i].in_use = 1;
            g_decs[i].guest_dec = guest_dec;
            g_decs[i].w = 1280;
            g_decs[i].h = 720;
            return &g_decs[i];
        }
    }
    return &g_decs[0];
}

void hos_system_event_init(uint64_t key, int autoclear);
void hos_system_event_signal(uint64_t key);
void hos_system_event_clear(uint64_t key);
static uint64_t stub_ready_event(void) {
    static uint64_t ev = 0;
    if (!ev) {
        ev = hos_sys_alloc(0x40, 16);
        hos_system_event_init(ev, 0);
        hos_system_event_signal(ev);
    }
    return ev;
}

void hos_movie_stats(int64_t out[5]) { if (out) memset(out, 0, 5 * sizeof(int64_t)); }
void hos_movie_fallback(void) {}

#define SYNC_IDLE_TAG  0x5ec0000000000000ull
#define SYNC_IDLE_MASK 0x0000ffffffffffffull
static volatile int64_t g_submissions = 0;
static SRWLOCK g_waiter_lock = SRWLOCK_INIT;
static uint64_t g_waiters[32];
static int g_nwaiters = 0;

int hos_video_sync_reached(uint64_t handle) {
    if ((handle & ~SYNC_IDLE_MASK) != SYNC_IDLE_TAG) return 1;
    uint64_t cur = (uint64_t)__atomic_load_n(&g_submissions, __ATOMIC_ACQUIRE);
    return (handle & SYNC_IDLE_MASK) != (cur & SYNC_IDLE_MASK);
}
int hos_video_sync_defer(uint64_t event, uint64_t handle) {
    AcquireSRWLockExclusive(&g_waiter_lock);
    int deferred = !hos_video_sync_reached(handle);
    if (deferred) {
        int i = 0;
        while (i < g_nwaiters && g_waiters[i] != event) i++;
        if (i == g_nwaiters && g_nwaiters < 32) g_waiters[g_nwaiters++] = event;
        else if (i == g_nwaiters) deferred = 0;
    }
    ReleaseSRWLockExclusive(&g_waiter_lock);
    return deferred;
}
void hos_video_sync_cancel(uint64_t event) {
    AcquireSRWLockExclusive(&g_waiter_lock);
    for (int i = 0; i < g_nwaiters; i++)
        if (g_waiters[i] == event) { g_waiters[i] = g_waiters[--g_nwaiters]; break; }
    ReleaseSRWLockExclusive(&g_waiter_lock);
}
int hos_video_sync_waiting(uint64_t event) {
    AcquireSRWLockExclusive(&g_waiter_lock);
    int i = 0;
    while (i < g_nwaiters && g_waiters[i] != event) i++;
    int w = i < g_nwaiters;
    ReleaseSRWLockExclusive(&g_waiter_lock);
    return w;
}
static uint64_t stub_submitted(void) {
    uint64_t due[32];
    AcquireSRWLockExclusive(&g_waiter_lock);
    uint64_t id = (uint64_t)__atomic_add_fetch(&g_submissions, 1, __ATOMIC_ACQ_REL);
    int n = g_nwaiters;
    memcpy(due, g_waiters, (size_t)n * sizeof due[0]);
    g_nwaiters = 0;
    ReleaseSRWLockExclusive(&g_waiter_lock);
    for (int i = 0; i < n; i++) hos_system_event_signal(due[i]);
    return id;
}

HLE(_ZN2nn5codec5video10InitializeEv) { RET(0); }
HLE(_ZN2nn5codec5video8FinalizeEv) { RET(0); }

HLE(_ZN2nn5codec25MakeDecodeImagePreferenceEttNS0_24VideoDecoderOutputFormatENS0_15ImageTilingModeE) {
    const uint64_t out = c->x[8];
    StubPref p = {PREF_MAGIC, (uint16_t)ARG(0), (uint16_t)ARG(1), (uint32_t)ARG(2), (uint32_t)ARG(3)};
    if (out) memcpy(GP(out), &p, sizeof p);
    RET(out);
}

HLE(_ZN2nn5codec31CalculateDecoderImagePoolBufferEPmS1_RKNS0_27VideoDecoderImagePreferenceEj) {
    const StubPref *p = (const StubPref *)GP(ARG(2));
    const uint64_t one = (p && p->magic == PREF_MAGIC && p->w && p->h) ? (uint64_t)p->w * p->h * 4 : 0x400000;
    const uint32_t cnt = (uint32_t)ARG(3) ? (uint32_t)ARG(3) : 1;
    if (ARG(0)) G64(ARG(0)) = ((one * cnt) + 0xFFF) & ~0xFFFull;
    if (ARG(1)) G64(ARG(1)) = 0x1000;
    RET(0);
}

HLE(_ZN2nn5codec26InitializeDecoderImagePoolEPNS0_25VideoDecoderImagePoolTypeEPvmRKNS0_27VideoDecoderImagePreferenceEj) { RET(0); }
HLE(_ZN2nn5codec24FinalizeDecoderImagePoolEPNS0_25VideoDecoderImagePoolTypeE) { RET(0); }
HLE(_ZN2nn5codec26ReadDecoderOutputImageRgbaEPKNS0_25VideoDecoderImagePoolTypeEjttttPvmm) { RET(0); }
HLE(_ZN2nn5codec26ReadDecoderOutputImageNv12EPKNS0_25VideoDecoderImagePoolTypeEjttttPvmmS4_mm) { RET(0); }

static void stub_dec_init(Ctx *c, int w, int h) {
    StubDec *d = dec_find(ARG(0), 1);
    if (d) {
        if (w > 0) d->w = w;
        if (h > 0) d->h = h;
    }
    hos_log("vstub: init dec=%#llx %dx%d", (unsigned long long)ARG(0), w, h);
    RET(0);
}
static void stub_dec_finalize(Ctx *c) {
    StubDec *d = dec_find(ARG(0), 0);
    hos_log("vstub: finalize dec=%#llx", (unsigned long long)ARG(0));
    if (d) d->in_use = 0;
    RET(0);
}
static void stub_dec_register(Ctx *c) {
    StubDec *d = dec_find(ARG(0), 1);
    uint32_t slot = (uint32_t)ARG(1);
    if (d && slot < MAX_SLOTS) { d->reg[slot] = 1; d->busy[slot] = 0; d->slot_last[slot] = 0; }
    RET(0);
}
static void stub_dec_unregister(Ctx *c) {
    StubDec *d = dec_find(ARG(0), 0);
    uint32_t slot = (uint32_t)ARG(1);
    if (d && slot < MAX_SLOTS) { d->reg[slot] = 0; d->busy[slot] = 0; d->slot_last[slot] = 0; }
    RET(0);
}
static void stub_dec_submit(Ctx *c) {
    StubDec *d = dec_find(ARG(1), 1);
    int last = (int)(ARG(5) & 1);
    if (d && !last && d->pending >= INPUT_LIMIT) {
        hos_system_event_clear(stub_ready_event());
        RET(RESULT_INPUT_FULL);
        return;
    }
    uint64_t id = stub_submitted();
    if (d) {
        d->submits++;
        d->stopped = 0;
        if (ARG(3) > 0) {
            d->last_pts = (int64_t)ARG(4);
            d->pending++;
        }
        if (last) d->eos = 1;
        if (d->submits <= 3 || last)
            hos_log("vstub: submit #%d size=%llu pts=%lld last=%d", d->submits, (unsigned long long)ARG(3), (long long)ARG(4), last);
    }
    if (ARG(0)) G64(ARG(0)) = id;
    RET(0);
}
static void stub_dec_acquire(Ctx *c) {
    static int acq_n = 0;
    StubDec *d = dec_find(ARG(2), 1);
    const int away = hos_vcore_away();
    hos_sleep_ns((d && d->stopped) ? 1000000 : 16000000);
    if (away) hos_vcore_back();
    int slot = -1;
    int idle = 0;
    if (d) {
        for (int i = 0; i < MAX_SLOTS; i++) {
            if (d->reg[i] && !d->busy[i]) { slot = i; break; }
        }
        if (slot < 0) {
            RET(RESULT_NO_OUTPUT);
            return;
        }
        d->busy[slot] = 1;
        if (d->pending > 0) {
            d->pending--;
        } else if (!d->eos) {
            idle = 1;
        }
        if (d->pending < INPUT_LIMIT) hos_system_event_signal(stub_ready_event());
        d->slot_pts[slot] = d->last_pts;
        d->slot_last[slot] = (uint8_t)(d->eos && d->pending == 0 ? 1 : 0);
    } else {
        slot = 0;
    }
    acq_n++;
    if (acq_n <= 3 || (acq_n % 300) == 0)
        hos_log("vstub: acquire #%d slot=%d eos=%d stopped=%d pend=%d idle=%d", acq_n, slot, d ? d->eos : -1, d ? d->stopped : -1, d ? d->pending : -1, idle);
    if (ARG(0)) G32(ARG(0)) = (uint32_t)slot;
    if (ARG(1)) {
        if (idle) {
            uint64_t cur = (uint64_t)__atomic_load_n(&g_submissions, __ATOMIC_ACQUIRE);
            G64(ARG(1)) = SYNC_IDLE_TAG | (cur & SYNC_IDLE_MASK);
        } else {
            G64(ARG(1)) = 0;
        }
    }
    RET(0);
}
static void stub_dec_release(Ctx *c) {
    StubDec *d = dec_find(ARG(0), 0);
    uint32_t slot = (uint32_t)ARG(1);
    if (d && slot < MAX_SLOTS) d->busy[slot] = 0;
    RET(0);
}
static void stub_dec_props(Ctx *c) {
    StubDec *d = dec_find(ARG(6), 0);
    uint32_t i = (uint32_t)ARG(7);
    uint16_t w = d ? (uint16_t)d->w : 1280;
    uint16_t h = d ? (uint16_t)d->h : 720;
    if (ARG(0)) *(uint16_t *)GP(ARG(0)) = w;
    if (ARG(1)) *(uint16_t *)GP(ARG(1)) = h;
    if (ARG(2)) *(uint16_t *)GP(ARG(2)) = w;
    if (ARG(3)) *(uint16_t *)GP(ARG(3)) = h;
    if (ARG(4)) G64(ARG(4)) = (d && i < MAX_SLOTS) ? (uint64_t)d->slot_pts[i] : 0;
    if (ARG(5)) *(uint8_t *)GP(ARG(5)) = (d && i < MAX_SLOTS) ? d->slot_last[i] : 0;
    RET(0);
}
static void stub_dec_flush(Ctx *c) {
    StubDec *d = dec_find(ARG(0), 0);
    hos_log("vstub: stop/flush dec=%#llx submits=%d", (unsigned long long)ARG(0), d ? d->submits : -1);
    if (d) {
        memset(d->busy, 0, sizeof d->busy);
        memset(d->slot_last, 0, sizeof d->slot_last);
        d->eos = 0;
        d->pending = 0;
        d->stopped = 1;
        hos_system_event_signal(stub_ready_event());
    }
    RET(0);
}

#define STUB_DEC(P) \
HLE(_ZN2nn5codec36Initialize##P##DecoderByTransferMemoryEPNS0_14##P##DecoderTypeEPvmmttjNS0_23VideoDecoderInputFormatENS0_24VideoDecoderOutputFormatENS0_22VideoDecoderOutputModeE) { stub_dec_init(c, (int)(uint16_t)ARG(4), (int)(uint16_t)ARG(5)); } \
HLE(_ZN2nn5codec34Initialize##P##DecoderByRemoteMemoryEPNS0_14##P##DecoderTypeEmttjNS0_23VideoDecoderInputFormatENS0_24VideoDecoderOutputFormatENS0_22VideoDecoderOutputModeE) { stub_dec_init(c, (int)(uint16_t)ARG(2), (int)(uint16_t)ARG(3)); } \
HLE(_ZN2nn5codec18Finalize##P##DecoderEPNS0_14##P##DecoderTypeE) { stub_dec_finalize(c); } \
HLE(_ZN2nn5codec24Register##P##DecoderBufferEPNS0_14##P##DecoderTypeEjPNS0_25VideoDecoderImagePoolTypeEj) { stub_dec_register(c); } \
HLE(_ZN2nn5codec15Start##P##DecoderEPNS0_14##P##DecoderTypeE) { RET(0); } \
HLE(_ZN2nn5codec14Stop##P##DecoderEPNS0_14##P##DecoderTypeE) { stub_dec_flush(c); } \
HLE(_ZN2nn5codec15Flush##P##DecoderEPNS0_14##P##DecoderTypeE) { stub_dec_flush(c); } \
HLE(_ZN2nn5codec33Get##P##DecoderSubmissionReadyEventEPNS0_14##P##DecoderTypeE) { RET(stub_ready_event()); } \
HLE(_ZN2nn5codec27Submit##P##DecoderInputBufferEPmPNS0_14##P##DecoderTypeEPKvmNS_8TimeSpanEb) { stub_dec_submit(c); } \
HLE(_ZN2nn5codec29Acquire##P##DecoderOutputBufferEPjPNS_2gs16NativeSyncHandleEPNS0_14##P##DecoderTypeE) { stub_dec_acquire(c); } \
HLE(_ZN2nn5codec29Release##P##DecoderOutputBufferEPNS0_14##P##DecoderTypeEjNS_2gs16NativeSyncHandleE) { stub_dec_release(c); } \
HLE(_ZN2nn5codec35Get##P##DecoderOutputBufferPropertiesEPtS1_S1_S1_PNS_8TimeSpanEPbPNS0_14##P##DecoderTypeEj) { stub_dec_props(c); }

STUB_DEC(Vp9)
STUB_DEC(Av1)
STUB_DEC(Vp8)

HLE(_ZN2nn5codec26UnregisterVp9DecoderBufferEPNS0_14Vp9DecoderTypeEj) { stub_dec_unregister(c); }
HLE(_ZN2nn5codec26UnregisterVp8DecoderBufferEPNS0_14Vp8DecoderTypeEj) { stub_dec_unregister(c); }
HLE(_ZN2nn5codec36SubmitEncryptedVp9DecoderInputBufferEPmPNS0_14Vp9DecoderTypeEPKNS0_18EncryptionPropertyEPKvmNS_8TimeSpanEb) {
    if (ARG(0)) G64(ARG(0)) = 1;
    RET(0);
}
