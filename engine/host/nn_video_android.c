/* Claysong Android NDK hardware video decoder (AMediaCodec) for nn::codec (AV1 / VP9 / VP8).
   Targets Android API 30+ (NDK 28, <media/NdkMediaCodec.h>, <media/NdkMediaFormat.h>, -lmediandk).
   Matches nn_video.c's exact HLE ABI, image pool NV12 video-black init (Y=0x10, UV=0x80),
   ReadDecoderOutputImageNv12/Rgba + HOS_WRITTEN dirty-page marking, INPUT_LIMIT backpressure,
   sync-handle idle tagging, movie clock pacing, and EOS/flush/stop/finalize semantics. */
#include "hos.h"
#include <limits.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#if defined(__aarch64__)
#include <arm_neon.h>
#endif
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#ifndef CLAYSONG_ENV_H
#include "../gpu/vk/compat/claysong_env.h"
#endif
#include "background_pause.h"
#include <media/NdkMediaCodec.h>
#include <media/NdkMediaError.h>
#include <media/NdkMediaFormat.h>

static int64_t movie_now(void) { return hos_now_ns() - hos_background_held_ns(); }

#define RESULT_NO_OUTPUT  0x2a1ca
#define RESULT_INPUT_FULL 0x1c266f
#define POOL_MAGIC        0x4c4f4f50u /* 'POOL' */
#define DEC_MAGIC         0x43454456u /* 'VDEC' */
#define PREF_MAGIC        0x46455250u /* 'PREF' */
#define MAX_SLOTS         16
#define MAX_QUEUE         8
#define INPUT_LIMIT       16

/* Android MediaCodecInfo.CodecCapabilities color format constants */
#define CODEC_COLOR_YUV420_PLANAR                    19
#define CODEC_COLOR_YUV420_PACKED_PLANAR             20
#define CODEC_COLOR_YUV420_SEMIPLANAR                21
#define CODEC_COLOR_YUV420_PACKED_SEMIPLANAR         39
#define CODEC_COLOR_YUV420_FLEXIBLE                  0x7F420888
#define CODEC_COLOR_QCOM_YUV420_SEMIPLANAR           0x7FA30C00
#define CODEC_COLOR_QCOM_YUV420_PACKED_SEMIPLANAR32M 0x7FA30C04

static int video_log(void) {
    static int on = -1;
    if (on < 0) on = env_on("HOS_VIDEO_LOG");
    return on;
}

void hos_system_event_init(uint64_t key, int autoclear);
void hos_system_event_signal(uint64_t key);
void hos_system_event_clear(uint64_t key);

typedef struct {
    int w, h, format, count;
    uint8_t *rgba, *nv12;
    uint64_t mem, mem_size;
    int rgba_stale;
    int read_by_api;
} Pool;

typedef struct {
    uint32_t magic;
    uint16_t w, h;
    uint32_t format, tiling;
} Pref;

typedef struct {
    uint8_t *nv12;
    int w, h;
    int64_t pts; /* nanoseconds (nn::TimeSpan) */
    int last;
} Picture;

typedef struct Pending {
    uint8_t *data; /* NULL when eos == 1 */
    size_t size;
    int64_t pts;   /* nanoseconds */
    int eos;
    struct Pending *next;
} Pending;

typedef struct Overflow {
    Picture picture;
    struct Overflow *next;
} Overflow;

static int64_t movie_totals[5];

typedef struct {
    AMediaCodec *codec;
    const char *mime;
    const char *what;
    int init_w, init_h;

    /* Current MediaCodec output format parameters (updated on OUTPUT_FORMAT_CHANGED) */
    int fmt_w, fmt_h;
    int fmt_stride, fmt_slice_h;
    int fmt_crop_l, fmt_crop_t, fmt_crop_w, fmt_crop_h;
    int fmt_color;
    int fmt_logged;

    /* Codec pipeline state (owned by worker when running, or under lock when worker stopped) */
    int in_flight;
    int codec_eos_sent;
    int codec_eos_received;

    /* Stats & pacing */
    int64_t decode_ns, decode_worst_ns, decoded, skipped, held;
    int shown_slot;
    int64_t first_pts, end_pts;
    int64_t submits, acquires, refused;
    int clock_set;
    int64_t clock_ns, clock_pts, last_pts;
    int64_t log_submits;
    int64_t out_ns, gap_worst_ns;
    int64_t gaps[2][4];

    /* Registered image pools */
    uint64_t slots[MAX_SLOTS];
    int busy[MAX_SLOTS];
    int64_t slot_pts[MAX_SLOTS];
    int slot_last[MAX_SLOTS];

    /* Decoded picture ring queue + overflow */
    Picture queue[MAX_QUEUE];
    Picture last_picture;
    int qhead, qn;
    Overflow *overflow_head, *overflow_tail;
    int noverflow;

    /* Pending input packet FIFO */
    Pending *phead, *ptail;
    int npending;

    int eos;
    int stopped;
    uint64_t ready;
    int ready_clear;

    SRWLOCK lock;
    HANDLE worker;
    int worker_on, worker_quit, worker_busy, worker_stopping;
} Dec;

/* ---- host object table (guest address -> host Pool* or Dec*) ---- */
typedef struct { uint64_t obj; uint32_t magic; void *p; } HostObj;
static HostObj *host_objs;
static size_t nhost_objs, cap_host_objs;
static SRWLOCK host_objs_lock = SRWLOCK_INIT;

static void *host_of(uint64_t obj, uint32_t magic) {
    void *p = NULL;
    if (!obj) return NULL;
    AcquireSRWLockShared(&host_objs_lock);
    for (size_t i = 0; i < nhost_objs; i++)
        if (host_objs[i].obj == obj && host_objs[i].magic == magic) p = host_objs[i].p;
    ReleaseSRWLockShared(&host_objs_lock);
    return p;
}

static void set_host(uint64_t obj, uint32_t magic, void *p) {
    if (!obj) return;
    AcquireSRWLockExclusive(&host_objs_lock);
    size_t i = 0;
    while (i < nhost_objs && host_objs[i].obj != obj) i++;
    if (!p) {
        if (i < nhost_objs) host_objs[i] = host_objs[--nhost_objs];
    } else {
        if (i == nhost_objs) {
            if (nhost_objs == cap_host_objs) {
                cap_host_objs = cap_host_objs ? cap_host_objs * 2 : 16;
                host_objs = (HostObj *)hos_xrealloc(host_objs, cap_host_objs * sizeof *host_objs, "video: decoder table");
            }
            nhost_objs++;
        }
        host_objs[i] = (HostObj){obj, magic, p};
    }
    ReleaseSRWLockExclusive(&host_objs_lock);
}

/* ---- service ---- */
HLE(_ZN2nn5codec5video10InitializeEv) {
    static int logged;
    if (!logged++) hos_log("video: nn::codec::video on Android AMediaCodec");
    RET(0);
}
HLE(_ZN2nn5codec5video8FinalizeEv) { RET(0); }

/* ---- image pools ---- */
HLE(_ZN2nn5codec25MakeDecodeImagePreferenceEttNS0_24VideoDecoderOutputFormatENS0_15ImageTilingModeE) {
    const uint64_t out = c->x[8];
    Pref p = {PREF_MAGIC, (uint16_t)ARG(0), (uint16_t)ARG(1), (uint32_t)ARG(2), (uint32_t)ARG(3)};
    if (out) memcpy(GP(out), &p, sizeof p);
    RET(out);
}

HLE(_ZN2nn5codec31CalculateDecoderImagePoolBufferEPmS1_RKNS0_27VideoDecoderImagePreferenceEj) {
    const Pref *p = (const Pref *)GP(ARG(2));
    const uint64_t one = (p && p->magic == PREF_MAGIC && p->w && p->h) ? (uint64_t)p->w * p->h * 4 : 0x400000;
    const uint32_t cnt = (uint32_t)ARG(3) ? (uint32_t)ARG(3) : 1;
    if (ARG(0)) G64(ARG(0)) = ((one * cnt) + 0xFFF) & ~0xFFFull;
    if (ARG(1)) G64(ARG(1)) = 0x1000;
    RET(0);
}

HLE(_ZN2nn5codec26InitializeDecoderImagePoolEPNS0_25VideoDecoderImagePoolTypeEPvmRKNS0_27VideoDecoderImagePreferenceEj) {
    const Pref *p = (const Pref *)GP(ARG(3));
    Pool *o = (Pool *)hos_xcalloc(1, sizeof *o, "video: image pool");
    o->w = (p && p->magic == PREF_MAGIC && p->w) ? p->w : 1280;
    o->h = (p && p->magic == PREF_MAGIC && p->h) ? p->h : 720;
    o->format = (p && p->magic == PREF_MAGIC) ? (int)p->format : 2;
    o->count = (int)ARG(4) > 0 ? (int)ARG(4) : 1;
    o->rgba = NULL; /* lazy-allocated only if ReadDecoderOutputImageRgba is called (saves ~133 MB) */
    o->nv12 = (uint8_t *)calloc((size_t)o->count, (size_t)o->w * o->h * 3 / 2);
    /* Initialize NV12 to video black (Y=0x10, UV=0x80) so
       pre-first-frame or fallback reads never produce bright green (Y=0, UV=0). */
    if (o->nv12) {
        for (int i = 0; i < o->count; i++) {
            uint8_t *img = o->nv12 + (size_t)i * o->w * o->h * 3 / 2;
            memset(img, 0x10, (size_t)o->w * o->h);
            memset(img + (size_t)o->w * o->h, 0x80, (size_t)o->w * o->h / 2);
        }
    }
    o->rgba_stale = 1;
    o->mem = ARG(1);
    o->mem_size = ARG(2);
    if (video_log()) {
        hos_log("video: image pool %#llx: %dx%d format %d, %d images, memory %#llx+%#llx",
                (unsigned long long)ARG(0), o->w, o->h, o->format, o->count,
                (unsigned long long)o->mem, (unsigned long long)o->mem_size);
    }
    set_host(ARG(0), POOL_MAGIC, o);
    RET(0);
}

HLE(_ZN2nn5codec24FinalizeDecoderImagePoolEPNS0_25VideoDecoderImagePoolTypeE) {
    Pool *o = (Pool *)host_of(ARG(0), POOL_MAGIC);
    if (o) {
        free(o->rgba);
        free(o->nv12);
        free(o);
    }
    set_host(ARG(0), POOL_MAGIC, NULL);
    RET(0);
}

static inline uint8_t clamp_u8(int v) {
    return (uint8_t)(v < 0 ? 0 : (v > 255 ? 255 : v));
}

/* Lazy NV12 -> RGBA conversion (BT.709 limited-range integer approximation) */
static SRWLOCK pool_rgba_lock = SRWLOCK_INIT;
static void pool_rgba(Pool *o) {
    AcquireSRWLockExclusive(&pool_rgba_lock);
    if (!o->rgba && o->nv12) {
        o->rgba = (uint8_t *)calloc((size_t)o->count, (size_t)o->w * o->h * 4);
        o->rgba_stale = 1;
    }
    if (o->rgba_stale && o->rgba && o->nv12) {
        const int w = o->w, h = o->h;
        const uint8_t *y_plane = o->nv12;
        const uint8_t *uv_plane = o->nv12 + (size_t)w * h;
        for (int y = 0; y < h; y++) {
            const uint8_t *yr = y_plane + (size_t)y * w;
            const uint8_t *uvr = uv_plane + (size_t)(y >> 1) * w;
            uint8_t *dst = o->rgba + (size_t)y * w * 4;
            for (int x = 0; x < w; x++) {
                const int Y = (int)yr[x] - 16;
                const int U = (int)uvr[(x & ~1)] - 128;
                const int V = (int)uvr[(x & ~1) + 1] - 128;
                const int c = 298 * Y;
                dst[4 * x + 0] = clamp_u8((c + 459 * V + 128) >> 8);
                dst[4 * x + 1] = clamp_u8((c - 55 * U - 136 * V + 128) >> 8);
                dst[4 * x + 2] = clamp_u8((c + 541 * U + 128) >> 8);
                dst[4 * x + 3] = 0xff;
            }
        }
        o->rgba_stale = 0;
    }
    ReleaseSRWLockExclusive(&pool_rgba_lock);
}

HLE(_ZN2nn5codec26ReadDecoderOutputImageRgbaEPKNS0_25VideoDecoderImagePoolTypeEjttttPvmm) {
    Pool *o = (Pool *)host_of(ARG(0), POOL_MAGIC);
    const uint32_t i = (uint32_t)ARG(1);
    const uint32_t x = (uint16_t)ARG(2), y = (uint16_t)ARG(3), w = (uint16_t)ARG(4), h = (uint16_t)ARG(5);
    const uint64_t dst = ARG(6), stride = ARG(7) ? ARG(7) : (uint64_t)w * 4;
    if (!o || i >= (uint32_t)o->count || !dst || x >= (uint32_t)o->w) { RET(0); return; }
    o->read_by_api = 1;
    if (!o->rgba || (i == 0 && o->rgba_stale)) pool_rgba(o);
    if (!o->rgba) { RET(0); return; }
    const uint8_t *src = o->rgba + (size_t)i * o->w * o->h * 4;
    const uint32_t cw = x + w <= (uint32_t)o->w ? w : (uint32_t)o->w - x;
    for (uint32_t r = 0; r < h && y + r < (uint32_t)o->h; r++) {
        void *row = hos_guest_range(dst + r * stride, (size_t)cw * 4);
        if (row) memcpy(row, src + ((size_t)(y + r) * o->w + x) * 4, (size_t)cw * 4);
    }
    HOS_WRITTEN(GP(dst), (size_t)(h ? h - 1 : 0) * stride + (size_t)cw * 4);
    RET(0);
}

/* ReadDecoderOutputImageNv12(pool, u32 index, u16 x, u16 y, u16 w, u16 h, void* y_dst, size_t y_stride,
   [stack:] size_t y_size, void* uv_dst, size_t uv_stride, size_t uv_size) */
HLE(_ZN2nn5codec26ReadDecoderOutputImageNv12EPKNS0_25VideoDecoderImagePoolTypeEjttttPvmmS4_mm) {
    Pool *o = (Pool *)host_of(ARG(0), POOL_MAGIC);
    const uint32_t i = (uint32_t)ARG(1);
    const uint32_t x = (uint16_t)ARG(2), y = (uint16_t)ARG(3), w = (uint16_t)ARG(4), h = (uint16_t)ARG(5);
    const uint64_t ydst = ARG(6), ystride = ARG(7) ? ARG(7) : w;
    const uint64_t uvdst = G64(c->x[31] + 8);
    const uint64_t uvstride = G64(c->x[31] + 16) ? G64(c->x[31] + 16) : w;
    if (!o || !o->nv12 || i >= (uint32_t)o->count || x >= (uint32_t)o->w) { RET(0); return; }
    o->read_by_api = 1;
    const uint8_t *yp = o->nv12 + (size_t)i * o->w * o->h * 3 / 2;
    const uint8_t *uvp = yp + (size_t)o->w * o->h;
    const uint32_t cw = x + w <= (uint32_t)o->w ? w : (uint32_t)o->w - x;
    for (uint32_t r = 0; ydst && r < h && y + r < (uint32_t)o->h; r++) {
        void *row = hos_guest_range(ydst + r * ystride, cw);
        if (row) memcpy(row, yp + (size_t)(y + r) * o->w + x, cw);
    }
    for (uint32_t r = 0; uvdst && r < h / 2 && y / 2 + r < (uint32_t)o->h / 2; r++) {
        void *row = hos_guest_range(uvdst + r * uvstride, cw);
        if (row) memcpy(row, uvp + (size_t)(y / 2 + r) * o->w + (x & ~1u), cw);
    }
    if (ydst) HOS_WRITTEN(GP(ydst), (size_t)(h ? h - 1 : 0) * ystride + cw);
    if (uvdst) HOS_WRITTEN(GP(uvdst), (size_t)(h / 2 ? h / 2 - 1 : 0) * uvstride + cw);
    RET(0);
}

/* ---- AMediaCodec helpers ---- */
static void codec_update_format(Dec *d, AMediaFormat *fmt) {
    if (!fmt) return;
    int32_t w = 0, h = 0, stride = 0, slice_h = 0, color = 0;
    if (AMediaFormat_getInt32(fmt, AMEDIAFORMAT_KEY_WIDTH, &w) && w > 0) d->fmt_w = w;
    if (AMediaFormat_getInt32(fmt, AMEDIAFORMAT_KEY_HEIGHT, &h) && h > 0) d->fmt_h = h;
    if (AMediaFormat_getInt32(fmt, AMEDIAFORMAT_KEY_STRIDE, &stride) && stride >= d->fmt_w)
        d->fmt_stride = stride;
    else
        d->fmt_stride = d->fmt_w;
    if (AMediaFormat_getInt32(fmt, AMEDIAFORMAT_KEY_SLICE_HEIGHT, &slice_h) && slice_h >= d->fmt_h)
        d->fmt_slice_h = slice_h;
    else
        d->fmt_slice_h = d->fmt_h;
    if (AMediaFormat_getInt32(fmt, AMEDIAFORMAT_KEY_COLOR_FORMAT, &color))
        d->fmt_color = color;

    int32_t cl = 0, ct = 0, cr = -1, cb = -1;
    bool has_crop = AMediaFormat_getRect(fmt, "crop", &cl, &ct, &cr, &cb);
    if (!has_crop) {
        bool ok_l = AMediaFormat_getInt32(fmt, "crop-left", &cl);
        bool ok_t = AMediaFormat_getInt32(fmt, "crop-top", &ct);
        bool ok_r = AMediaFormat_getInt32(fmt, "crop-right", &cr);
        bool ok_b = AMediaFormat_getInt32(fmt, "crop-bottom", &cb);
        has_crop = (ok_l && ok_t && ok_r && ok_b);
    }
    if (has_crop && cl >= 0 && ct >= 0 && cr >= cl && cb >= ct &&
        cr < d->fmt_stride && cb < d->fmt_slice_h) {
        d->fmt_crop_l = cl;
        d->fmt_crop_t = ct;
        d->fmt_crop_w = cr - cl + 1;
        d->fmt_crop_h = cb - ct + 1;
    } else {
        d->fmt_crop_l = 0;
        d->fmt_crop_t = 0;
        d->fmt_crop_w = d->fmt_w;
        d->fmt_crop_h = d->fmt_h;
    }

    if (!d->fmt_logged || video_log()) {
        d->fmt_logged = 1;
        hos_log("video: %s output format: %dx%d crop=(%d,%d %dx%d) stride=%d slice_h=%d color=0x%x (%d)",
                d->what, d->fmt_w, d->fmt_h, d->fmt_crop_l, d->fmt_crop_t,
                d->fmt_crop_w, d->fmt_crop_h, d->fmt_stride, d->fmt_slice_h,
                d->fmt_color, d->fmt_color);
    }
}

static AMediaCodec *codec_open(Dec *d) {
    AMediaCodec *codec = AMediaCodec_createDecoderByType(d->mime);
    if (!codec) {
        hos_log("video: AMediaCodec_createDecoderByType(%s) failed", d->mime);
        return NULL;
    }

    const int w = d->init_w > 0 ? d->init_w : 1920;
    const int h = d->init_h > 0 ? d->init_h : 1080;
    const int color_tries[3] = {
        CODEC_COLOR_YUV420_SEMIPLANAR,
        CODEC_COLOR_YUV420_FLEXIBLE,
        0 /* let decoder choose default */
    };

    media_status_t st = AMEDIA_ERROR_UNKNOWN;
    for (int t = 0; t < 3; t++) {
        AMediaFormat *fmt = AMediaFormat_new();
        if (!fmt) break;
        AMediaFormat_setString(fmt, AMEDIAFORMAT_KEY_MIME, d->mime);
        AMediaFormat_setInt32(fmt, AMEDIAFORMAT_KEY_WIDTH, w);
        AMediaFormat_setInt32(fmt, AMEDIAFORMAT_KEY_HEIGHT, h);
        if (color_tries[t] != 0)
            AMediaFormat_setInt32(fmt, AMEDIAFORMAT_KEY_COLOR_FORMAT, color_tries[t]);
        st = AMediaCodec_configure(codec, fmt, NULL, NULL, 0);
        AMediaFormat_delete(fmt);
        if (st == AMEDIA_OK) break;
    }
    if (st != AMEDIA_OK) {
        hos_log("video: AMediaCodec_configure(%s %dx%d) failed (%d)", d->mime, w, h, (int)st);
        AMediaCodec_delete(codec);
        return NULL;
    }

    st = AMediaCodec_start(codec);
    if (st != AMEDIA_OK) {
        hos_log("video: AMediaCodec_start(%s) failed (%d)", d->mime, (int)st);
        AMediaCodec_delete(codec);
        return NULL;
    }

    d->fmt_w = w;
    d->fmt_h = h;
    d->fmt_stride = w;
    d->fmt_slice_h = h;
    d->fmt_crop_l = 0;
    d->fmt_crop_t = 0;
    d->fmt_crop_w = w;
    d->fmt_crop_h = h;
    d->fmt_color = CODEC_COLOR_YUV420_SEMIPLANAR;
    d->fmt_logged = 0;

    AMediaFormat *out_fmt = AMediaCodec_getOutputFormat(codec);
    if (out_fmt) {
        codec_update_format(d, out_fmt);
        AMediaFormat_delete(out_fmt);
    }
    return codec;
}

static void codec_close(Dec *d) {
    if (!d || !d->codec) return;
    AMediaCodec_stop(d->codec);
    AMediaCodec_delete(d->codec);
    d->codec = NULL;
    d->in_flight = 0;
    d->codec_eos_sent = 0;
    d->codec_eos_received = 0;
}

/* ---- input limit & queues ---- */
static int input_limit(void) {
    static int n = -1;
    if (n < 0) {
        const char *e = getenv("HOS_VIDEO_INPUT_LIMIT");
        n = (e && *e) ? atoi(e) : INPUT_LIMIT;
        if (n < 0) n = 0;
    }
    return n;
}

static int input_full(int pending, int queued, int limit) {
    return limit > 0 && pending + queued >= limit;
}

static void input_room(Dec *d) {
    if (!d->ready) return;
    const int full = input_full(d->npending + d->in_flight + d->noverflow, d->qn, input_limit());
    if (full && !d->ready_clear) {
        d->ready_clear = 1;
        hos_system_event_clear(d->ready);
    } else if (!full && d->ready_clear) {
        d->ready_clear = 0;
        hos_system_event_signal(d->ready);
    }
}

static void picture_free(Picture *p) {
    free(p->nv12);
    memset(p, 0, sizeof *p);
}

static void overflow_clear(Dec *d) {
    while (d->overflow_head) {
        Overflow *n = d->overflow_head;
        d->overflow_head = n->next;
        picture_free(&n->picture);
        free(n);
    }
    d->overflow_tail = NULL;
    d->noverflow = 0;
}

static void overflow_fill(Dec *d) {
    while (d->overflow_head && d->qn < MAX_QUEUE) {
        Overflow *n = d->overflow_head;
        d->overflow_head = n->next;
        if (!d->overflow_head) d->overflow_tail = NULL;
        d->queue[(d->qhead + d->qn++) % MAX_QUEUE] = n->picture;
        d->noverflow--;
        free(n);
    }
}

static void pending_free(Dec *d) {
    while (d->phead) {
        Pending *n = d->phead;
        d->phead = n->next;
        free(n->data);
        free(n);
    }
    d->ptail = NULL;
    d->npending = 0;
}

static void pending_push(Dec *d, uint8_t *data, size_t size, int64_t pts, int eos) {
    Pending *n = (Pending *)calloc(1, sizeof *n);
    if (!n) { free(data); return; }
    n->data = data;
    n->size = size;
    n->pts = pts;
    n->eos = eos;
    d->npending++;
    if (d->ptail) d->ptail->next = n;
    else d->phead = n;
    d->ptail = n;
}

/* ---- extract MediaCodec YUV420 output buffer into tightly packed NV12 Picture ---- */
static void extract_and_queue_frame(Dec *d, const uint8_t *src, size_t avail, int64_t pts_ns) {
    const int cw = d->fmt_crop_w > 0 ? d->fmt_crop_w : d->fmt_w;
    const int ch = d->fmt_crop_h > 0 ? d->fmt_crop_h : d->fmt_h;
    const int cl = d->fmt_crop_l;
    const int ct = d->fmt_crop_t;
    const int stride = d->fmt_stride >= d->fmt_w ? d->fmt_stride : d->fmt_w;
    int slice_h = d->fmt_slice_h >= d->fmt_h ? d->fmt_slice_h : d->fmt_h;
    if (cw <= 0 || ch <= 0 || stride <= 0 || slice_h <= 0) return;

    /* Guard against codecs whose reported slice_height exceeds actual output buffer size */
    if ((size_t)stride * (size_t)slice_h * 3 / 2 > avail &&
        d->fmt_h > 0 && (size_t)stride * (size_t)d->fmt_h * 3 / 2 <= avail) {
        slice_h = d->fmt_h;
    }

    const size_t nv12_size = (size_t)cw * (size_t)ch * 3 / 2;
    Picture p = {0};
    p.w = cw;
    p.h = ch;
    p.pts = pts_ns;
    p.nv12 = (uint8_t *)malloc(nv12_size);
    if (!p.nv12) {
        __atomic_add_fetch(&movie_totals[1], 1, __ATOMIC_RELAXED);
        return;
    }
    /* Pre-fill video black so any out-of-bounds edge stays black instead of green */
    memset(p.nv12, 0x10, (size_t)cw * (size_t)ch);
    memset(p.nv12 + (size_t)cw * (size_t)ch, 0x80, (size_t)cw * (size_t)ch / 2);

    /* Copy luma plane */
    for (int y = 0; y < ch; y++) {
        const size_t src_off = (size_t)(ct + y) * (size_t)stride + (size_t)cl;
        if (src_off + (size_t)cw <= avail) {
            memcpy(p.nv12 + (size_t)y * (size_t)cw, src + src_off, (size_t)cw);
        }
    }

    const int is_planar = (d->fmt_color == CODEC_COLOR_YUV420_PLANAR ||
                           d->fmt_color == CODEC_COLOR_YUV420_PACKED_PLANAR);
    uint8_t *dst_uv = p.nv12 + (size_t)cw * (size_t)ch;
    const int uv_h = ch / 2;

    if (is_planar) {
        /* Planar I420 (Y, U, V) -> semi-planar NV12 (interleaved UV) */
        const size_t u_off = (size_t)stride * (size_t)slice_h;
        const int uv_stride = stride / 2;
        const size_t v_off = u_off + (size_t)uv_stride * (size_t)(slice_h / 2);
        const int uv_w = cw / 2;
        for (int y = 0; y < uv_h; y++) {
            const size_t ur_off = u_off + (size_t)(ct / 2 + y) * (size_t)uv_stride + (size_t)(cl / 2);
            const size_t vr_off = v_off + (size_t)(ct / 2 + y) * (size_t)uv_stride + (size_t)(cl / 2);
            if (ur_off + (size_t)uv_w > avail || vr_off + (size_t)uv_w > avail) break;
            const uint8_t *u_row = src + ur_off;
            const uint8_t *v_row = src + vr_off;
            uint8_t *uv_row = dst_uv + (size_t)y * (size_t)cw;
            int x = 0;
#if defined(__aarch64__)
            for (; x + 16 <= uv_w; x += 16) {
                uint8x16x2_t uv;
                uv.val[0] = vld1q_u8(u_row + x);
                uv.val[1] = vld1q_u8(v_row + x);
                vst2q_u8(uv_row + 2 * x, uv);
            }
#endif
            for (; x < uv_w; x++) {
                uv_row[2 * x] = u_row[x];
                uv_row[2 * x + 1] = v_row[x];
            }
        }
    } else {
        /* Semi-planar NV12 (COLOR_FormatYUV420SemiPlanar [21], QCOM NV12, etc.) */
        const size_t uv_off = (size_t)stride * (size_t)slice_h;
        const size_t copy_w = (size_t)(cw & ~1);
        for (int y = 0; y < uv_h; y++) {
            const size_t sr_off = uv_off + (size_t)(ct / 2 + y) * (size_t)stride + (size_t)(cl & ~1);
            if (sr_off + copy_w <= avail) {
                memcpy(dst_uv + (size_t)y * (size_t)cw, src + sr_off, copy_w);
            }
        }
    }

    AcquireSRWLockExclusive(&d->lock);
    while (d->qn == MAX_QUEUE && !d->worker_quit) {
        ReleaseSRWLockExclusive(&d->lock);
        hos_sleep_ns(1000000);
        AcquireSRWLockExclusive(&d->lock);
    }
    if (d->worker_quit) {
        ReleaseSRWLockExclusive(&d->lock);
        picture_free(&p);
        return;
    }
    d->queue[(d->qhead + d->qn) % MAX_QUEUE] = p;
    d->qn++;
    if (!d->decoded++) d->first_pts = pts_ns;
    d->end_pts = pts_ns;
    input_room(d);
    ReleaseSRWLockExclusive(&d->lock);
}

/* ---- decode worker thread ---- */
static void mark_eos_locked(Dec *d) {
    d->eos = 1;
    d->log_submits = 8;
    if (d->overflow_tail) {
        d->overflow_tail->picture.last = 1;
    } else if (d->qn) {
        d->queue[(d->qhead + d->qn - 1) % MAX_QUEUE].last = 1;
    } else if (d->last_picture.nv12) {
        d->last_picture.last = 1;
        d->queue[d->qhead] = d->last_picture;
        memset(&d->last_picture, 0, sizeof d->last_picture);
        d->qn = 1;
    }
}

static DWORD WINAPI dec_worker_main(LPVOID arg) {
    Dec *d = (Dec *)arg;
    for (;;) {
        AcquireSRWLockExclusive(&d->lock);
        if (d->worker_quit) {
            ReleaseSRWLockExclusive(&d->lock);
            break;
        }
        /* Fallback mode if AMediaCodec failed to open: drain pending & honor EOS cleanly */
        if (!d->codec) {
            if (d->phead) {
                Pending *n = d->phead;
                d->phead = n->next;
                if (!d->phead) d->ptail = NULL;
                if (d->npending > 0) d->npending--;
                if (n->eos) mark_eos_locked(d);
                else { d->last_pts = n->pts; d->eos = 0; }
                input_room(d);
                ReleaseSRWLockExclusive(&d->lock);
                free(n->data);
                free(n);
                continue;
            }
            ReleaseSRWLockExclusive(&d->lock);
            hos_sleep_ns(2000000);
            continue;
        }

        const int can_out = (d->qn < MAX_QUEUE && !d->overflow_head);
        const int has_in = (d->phead != NULL && !d->codec_eos_sent);
        const int want_drain = (d->in_flight > 0 || d->codec_eos_sent) && !d->codec_eos_received && can_out;
        if (!has_in && !want_drain) {
            ReleaseSRWLockExclusive(&d->lock);
            hos_sleep_ns(1000000);
            continue;
        }
        d->worker_busy = 1;
        ReleaseSRWLockExclusive(&d->lock);

        int did_work = 0;

        /* 1. Feed one pending input packet into AMediaCodec */
        if (has_in && can_out) {
            const ssize_t in_idx = AMediaCodec_dequeueInputBuffer(d->codec, want_drain ? 0 : 2000);
            if (in_idx >= 0) {
                Pending *n = NULL;
                AcquireSRWLockExclusive(&d->lock);
                if (!d->worker_quit && d->phead && !d->codec_eos_sent) {
                    n = d->phead;
                    d->phead = n->next;
                    if (!d->phead) d->ptail = NULL;
                    if (d->npending > 0) d->npending--;
                    if (!n->eos) d->eos = 0;
                }
                ReleaseSRWLockExclusive(&d->lock);

                if (n) {
                    did_work = 1;
                    if (n->eos) {
                        AMediaCodec_queueInputBuffer(d->codec, (size_t)in_idx, 0, 0, 0,
                                                     AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM);
                        AcquireSRWLockExclusive(&d->lock);
                        d->codec_eos_sent = 1;
                        ReleaseSRWLockExclusive(&d->lock);
                    } else {
                        size_t in_cap = 0;
                        uint8_t *in_buf = AMediaCodec_getInputBuffer(d->codec, (size_t)in_idx, &in_cap);
                        size_t copy_sz = n->size;
                        if (in_buf && in_cap > 0) {
                            if (copy_sz > in_cap) copy_sz = in_cap;
                            memcpy(in_buf, n->data, copy_sz);
                        } else {
                            copy_sz = 0;
                        }
                        const uint64_t pts_us = n->pts > 0 ? (uint64_t)(n->pts / 1000) : 0;
                        const media_status_t st = AMediaCodec_queueInputBuffer(
                            d->codec, (size_t)in_idx, 0, copy_sz, pts_us, 0);
                        if (st == AMEDIA_OK) {
                            AcquireSRWLockExclusive(&d->lock);
                            d->in_flight++;
                            ReleaseSRWLockExclusive(&d->lock);
                        }
                    }
                    free(n->data);
                    free(n);
                } else {
                    /* Worker quitting or flushed between dequeue and pop: return empty buffer */
                    AMediaCodec_queueInputBuffer(d->codec, (size_t)in_idx, 0, 0, 0, 0);
                }
            }
        }

        /* 2. Drain available output frames from AMediaCodec */
        for (int burst = 0; burst < 4; burst++) {
            AcquireSRWLockExclusive(&d->lock);
            const int stop_drain = d->worker_quit || d->qn >= MAX_QUEUE || d->overflow_head || d->codec_eos_received;
            ReleaseSRWLockExclusive(&d->lock);
            if (stop_drain) break;

            const int64_t t0 = hos_now_ns();
            AMediaCodecBufferInfo info;
            memset(&info, 0, sizeof info);
            const ssize_t out_idx = AMediaCodec_dequeueOutputBuffer(d->codec, &info, (has_in || burst > 0) ? 0 : 2000);
            if (out_idx == AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED) {
                AMediaFormat *fmt = AMediaCodec_getOutputFormat(d->codec);
                if (fmt) {
                    codec_update_format(d, fmt);
                    AMediaFormat_delete(fmt);
                }
                did_work = 1;
                continue;
            }
            if (out_idx == AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED) {
                did_work = 1;
                continue;
            }
            if (out_idx < 0) break; /* TRY_AGAIN_LATER or transient error */

            did_work = 1;
            size_t out_cap = 0;
            uint8_t *out_buf = AMediaCodec_getOutputBuffer(d->codec, (size_t)out_idx, &out_cap);
            const int got_frame = (out_buf != NULL && info.size > 0 && (size_t)info.offset < out_cap);
            if (got_frame) {
                const int64_t pts_ns = info.presentationTimeUs * 1000ll;
                extract_and_queue_frame(d, out_buf + info.offset, out_cap - (size_t)info.offset, pts_ns);
            }
            AMediaCodec_releaseOutputBuffer(d->codec, (size_t)out_idx, false);

            const int64_t ns = hos_now_ns() - t0;
            AcquireSRWLockExclusive(&d->lock);
            if (got_frame && d->in_flight > 0) d->in_flight--;
            d->decode_ns += ns;
            __atomic_add_fetch(&movie_totals[3], ns, __ATOMIC_RELAXED);
            if (ns > d->decode_worst_ns) d->decode_worst_ns = ns;
            if (info.flags & AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM) {
                d->codec_eos_received = 1;
                d->in_flight = 0;
                if (!d->worker_quit) mark_eos_locked(d);
            }
            input_room(d);
            ReleaseSRWLockExclusive(&d->lock);

            if (info.flags & AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM) break;
        }

        AcquireSRWLockExclusive(&d->lock);
        d->worker_busy = 0;
        input_room(d);
        ReleaseSRWLockExclusive(&d->lock);

        if (!did_work) hos_sleep_ns(1000000);
    }
    hos_sleep_thread_cleanup();
    return 0;
}

static void worker_start(Dec *d) {
    if (!d || d->worker_on || d->worker_stopping) return;
    d->worker_quit = 0;
    d->worker = CreateThread(NULL, 0, dec_worker_main, d, 0, NULL);
    d->worker_on = d->worker != NULL;
}

static void worker_stop(Dec *d) {
    if (!d) return;
    AcquireSRWLockExclusive(&d->lock);
    d->worker_stopping = 1;
    if (!d->worker_on) {
        ReleaseSRWLockExclusive(&d->lock);
        return;
    }
    d->worker_quit = 1;
    HANDLE worker = d->worker;
    ReleaseSRWLockExclusive(&d->lock);
    WaitForSingleObject(worker, INFINITE);
    CloseHandle(worker);
    AcquireSRWLockExclusive(&d->lock);
    d->worker = NULL;
    d->worker_on = 0;
    d->worker_quit = 0;
    ReleaseSRWLockExclusive(&d->lock);
}

/* ---- stats & sync handle defer ---- */
void hos_movie_stats(int64_t out[5]) {
    if (!out) return;
    for (int i = 0; i < 5; i++) out[i] = __atomic_load_n(&movie_totals[i], __ATOMIC_RELAXED);
}
void hos_movie_fallback(void) { __atomic_add_fetch(&movie_totals[4], 1, __ATOMIC_RELAXED); }

static void movie_report(Dec *d) {
    if (d->decoded > 1) {
        const double each = (double)d->decode_ns / d->decoded / 1e6;
        const double every = (double)(d->end_pts - d->first_pts) / (d->decoded - 1) / 1e6;
        hos_log("video: %s movie of %lld pictures on AMediaCodec: %.1f ms/frame (worst %.1f), pace %.1f ms; "
                "%lld skipped, %lld refused, %lld held, worst gap %.0f ms",
                d->what, (long long)d->decoded, each, (double)d->decode_worst_ns / 1e6, every,
                (long long)d->skipped, (long long)d->refused, (long long)d->held,
                (double)d->gap_worst_ns / 1e6);
    }
    d->out_ns = d->gap_worst_ns = 0;
    memset(d->gaps, 0, sizeof d->gaps);
    d->decode_ns = d->decode_worst_ns = d->decoded = d->skipped = d->refused = d->held = 0;
    d->shown_slot = 0;
}

#define SYNC_IDLE_TAG  0x5ec0000000000000ull
#define SYNC_IDLE_MASK 0x0000ffffffffffffull
static volatile int64_t g_submissions = 0;
static SRWLOCK waiter_lock = SRWLOCK_INIT;
static uint64_t waiters[32];
static int nwaiters = 0;

int hos_video_sync_reached(uint64_t handle) {
    if ((handle & ~SYNC_IDLE_MASK) != SYNC_IDLE_TAG) return 1;
    const uint64_t cur = (uint64_t)__atomic_load_n(&g_submissions, __ATOMIC_ACQUIRE);
    return (handle & SYNC_IDLE_MASK) != (cur & SYNC_IDLE_MASK);
}

int hos_video_sync_defer(uint64_t event, uint64_t handle) {
    AcquireSRWLockExclusive(&waiter_lock);
    int deferred = !hos_video_sync_reached(handle);
    if (deferred) {
        int i = 0;
        while (i < nwaiters && waiters[i] != event) i++;
        if (i == nwaiters && nwaiters < 32) waiters[nwaiters++] = event;
        else if (i == nwaiters) deferred = 0;
    }
    ReleaseSRWLockExclusive(&waiter_lock);
    return deferred;
}

void hos_video_sync_cancel(uint64_t event) {
    AcquireSRWLockExclusive(&waiter_lock);
    for (int i = 0; i < nwaiters; i++) {
        if (waiters[i] == event) { waiters[i] = waiters[--nwaiters]; break; }
    }
    ReleaseSRWLockExclusive(&waiter_lock);
}

int hos_video_sync_waiting(uint64_t event) {
    AcquireSRWLockExclusive(&waiter_lock);
    int i = 0;
    while (i < nwaiters && waiters[i] != event) i++;
    const int waiting = i < nwaiters;
    ReleaseSRWLockExclusive(&waiter_lock);
    return waiting;
}

static uint64_t submitted(void) {
    uint64_t due[32];
    AcquireSRWLockExclusive(&waiter_lock);
    const uint64_t id = (uint64_t)__atomic_add_fetch(&g_submissions, 1, __ATOMIC_ACQ_REL);
    const int n = nwaiters;
    memcpy(due, waiters, (size_t)n * sizeof due[0]);
    nwaiters = 0;
    ReleaseSRWLockExclusive(&waiter_lock);
    for (int i = 0; i < n; i++) hos_system_event_signal(due[i]);
    return id;
}

/* ---- per-decoder submission-ready events ---- */
static SRWLOCK ready_lock = SRWLOCK_INIT;
static uint64_t ready_spare[8];
static int nready_spare = 0;

static void ready_event_give_back(uint64_t event) {
    if (!event) return;
    hos_system_event_signal(event);
    AcquireSRWLockExclusive(&ready_lock);
    if (nready_spare < 8) ready_spare[nready_spare++] = event;
    ReleaseSRWLockExclusive(&ready_lock);
}

static uint64_t ready_event_new(void) {
    AcquireSRWLockExclusive(&ready_lock);
    uint64_t event = nready_spare ? ready_spare[--nready_spare] : 0;
    ReleaseSRWLockExclusive(&ready_lock);
    if (!event) {
        event = hos_sys_alloc(0x40, 16);
        hos_system_event_init(event, 0);
    }
    hos_system_event_signal(event);
    return event;
}

static uint64_t ready_event(Ctx *c) {
    Dec *d = (Dec *)host_of(ARG(0), DEC_MAGIC);
    if (!d) {
        static uint64_t ev = 0;
        if (!ev) ev = ready_event_new();
        return ev;
    }
    AcquireSRWLockExclusive(&d->lock);
    if (!d->ready) {
        d->ready = ready_event_new();
        d->ready_clear = 0;
        input_room(d);
    }
    const uint64_t ev = d->ready;
    ReleaseSRWLockExclusive(&d->lock);
    return ev;
}

/* ---- decoder HLE core ---- */
static void dec_init_sized(Ctx *c, const char *mime, const char *what, int w, int h) {
    Dec *d = (Dec *)hos_xcalloc(1, sizeof *d, "video: decoder");
    InitializeSRWLock(&d->lock);
    d->mime = mime;
    d->what = what;
    d->init_w = w > 0 ? w : 1920;
    d->init_h = h > 0 ? h : 1080;
    d->codec = codec_open(d);
    if (!d->codec) hos_movie_fallback();
    set_host(ARG(0), DEC_MAGIC, d);
    hos_log("video: %s decoder (%s) %s (%dx%d)", what, mime,
            d->codec ? "ready on AMediaCodec" : "unavailable (black NV12 fallback)", d->init_w, d->init_h);
    RET(0);
}

static void dec_finalize(Ctx *c) {
    Dec *d = (Dec *)host_of(ARG(0), DEC_MAGIC);
    if (!d) { RET(0); return; }
    worker_stop(d);
    movie_report(d);
    codec_close(d);
    pending_free(d);
    overflow_clear(d);
    ready_event_give_back(d->ready);
    for (int i = 0; i < d->qn; i++) picture_free(&d->queue[(d->qhead + i) % MAX_QUEUE]);
    picture_free(&d->last_picture);
    free(d);
    set_host(ARG(0), DEC_MAGIC, NULL);
    RET(0);
}

static int submit_refused(Dec *d, int last) {
    AcquireSRWLockExclusive(&d->lock);
    const int full = !last && input_full(d->npending + d->in_flight + d->noverflow, d->qn, input_limit());
    if (full) {
        d->refused++;
        input_room(d);
    }
    ReleaseSRWLockExclusive(&d->lock);
    return full;
}

static void dec_submit(Ctx *c) {
    Dec *d = (Dec *)host_of(ARG(1), DEC_MAGIC);
    const int last = (int)(ARG(5) & 1);
    if (d && submit_refused(d, last)) { RET(RESULT_INPUT_FULL); return; }
    const uint64_t id = submitted();
    if (ARG(0)) G64(ARG(0)) = id;
    if (!d) { RET(0); return; }

    AcquireSRWLockExclusive(&d->lock);
    const void *data = (ARG(2) && ARG(3) && ARG(3) <= (uint64_t)INT_MAX) ? hos_guest_range(ARG(2), ARG(3)) : NULL;
    if (data) {
        uint8_t *copy = (uint8_t *)malloc((size_t)ARG(3));
        if (copy) {
            memcpy(copy, data, (size_t)ARG(3));
            pending_push(d, copy, (size_t)ARG(3), (int64_t)ARG(4), 0);
        }
    }
    d->submits++;
    d->stopped = 0;
    if (last) pending_push(d, NULL, 0, (int64_t)ARG(4), 1);

    const int logged_one = d->log_submits > 0;
    if (logged_one) d->log_submits--;
    if (video_log() && (d->submits <= 8 || last || logged_one)) {
        hos_log("video: %s submit %lld (%llu bytes, pts %lld%s)", d->what, (long long)d->submits,
                (unsigned long long)ARG(3), (long long)ARG(4), last ? ", last" : "");
    }
    worker_start(d);
    input_room(d);
    ReleaseSRWLockExclusive(&d->lock);
    RET(0);
}

static void dec_flush(Ctx *c, const char *what) {
    Dec *d = (Dec *)host_of(ARG(0), DEC_MAGIC);
    if (d) {
        worker_stop(d);
        AcquireSRWLockExclusive(&d->lock);
        if (video_log()) {
            hos_log("video: %s %s after %lld submits / %lld acquires (%d queued)",
                    d->what, what, (long long)d->submits, (long long)d->acquires, d->qn);
        }
        d->log_submits = 8;
        movie_report(d);
        if (d->codec) {
            if (AMediaCodec_flush(d->codec) != AMEDIA_OK) {
                hos_log("video: AMediaCodec_flush failed on %s; recreating codec", d->what);
                codec_close(d);
                d->codec = codec_open(d);
            }
            d->in_flight = 0;
            d->codec_eos_sent = 0;
            d->codec_eos_received = 0;
        }
        pending_free(d);
        overflow_clear(d);
        for (int i = 0; i < d->qn; i++) picture_free(&d->queue[(d->qhead + i) % MAX_QUEUE]);
        picture_free(&d->last_picture);
        d->qhead = d->qn = 0;
        d->eos = 0;
        d->clock_set = 0;
        d->stopped = 1;
        d->worker_stopping = 0;
        for (int i = 0; i < MAX_SLOTS; i++) d->slot_last[i] = 0;
        input_room(d);
        ReleaseSRWLockExclusive(&d->lock);
    }
    RET(0);
}

static void dec_register(Ctx *c) {
    Dec *d = (Dec *)host_of(ARG(0), DEC_MAGIC);
    if (d && (uint32_t)ARG(1) < MAX_SLOTS) {
        d->slots[(uint32_t)ARG(1)] = ARG(2);
        d->busy[(uint32_t)ARG(1)] = 0;
    }
    RET(0);
}

static void dec_unregister(Ctx *c) {
    Dec *d = (Dec *)host_of(ARG(0), DEC_MAGIC);
    if (d && (uint32_t)ARG(1) < MAX_SLOTS) d->slots[(uint32_t)ARG(1)] = 0;
    RET(0);
}

static void dec_acquire(Ctx *c) {
    Dec *d = (Dec *)host_of(ARG(2), DEC_MAGIC);
    if (ARG(1)) G64(ARG(1)) = 0;
    if (!d) { RET(RESULT_NO_OUTPUT); return; }

    const int away = hos_vcore_away();
    AcquireSRWLockExclusive(&d->lock);
    const int64_t wait_until = hos_now_ns() + 100000000ll; /* up to 100 ms */
    while (!d->qn && !d->eos && !d->stopped && d->codec && hos_now_ns() < wait_until) {
        ReleaseSRWLockExclusive(&d->lock);
        hos_sleep_ns(2000000);
        AcquireSRWLockExclusive(&d->lock);
    }

    int slot = -1;
    for (int i = 0; i < MAX_SLOTS && slot < 0; i++) {
        if (d->slots[i] && !d->busy[i] && host_of(d->slots[i], POOL_MAGIC)) slot = i;
    }
    if (slot < 0) {
        ReleaseSRWLockExclusive(&d->lock);
        if (away) hos_vcore_back();
        RET(RESULT_NO_OUTPUT);
        return;
    }

    d->acquires++;
    if (!d->qn) {
        d->busy[slot] = 1;
        if (d->eos) {
            d->slot_last[slot] = 1;
            d->slot_pts[slot] = d->last_pts;
        }
        const int idle = !d->eos && !d->phead && d->in_flight == 0 && !d->worker_busy;
        if (idle && ARG(1)) {
            const uint64_t cur = (uint64_t)__atomic_load_n(&g_submissions, __ATOMIC_ACQUIRE);
            G64(ARG(1)) = SYNC_IDLE_TAG | (cur & SYNC_IDLE_MASK);
        }
        if (d->acquires == 1 && !d->eos)
            hos_log("video: first buffer handed out before first decoded frame (video black)");
        input_room(d);
        ReleaseSRWLockExclusive(&d->lock);
        if (away) hos_vcore_back();
        if (ARG(0)) G32(ARG(0)) = (uint32_t)slot;
        RET(0);
        return;
    }

    /* Catch-up skip if behind movie clock */
    {
        static int no_catchup = -1;
        if (no_catchup < 0) no_catchup = env_on("HOS_VIDEO_NO_CATCHUP");
        const int64_t now = movie_now(), late = 25000000ll;
        Picture *h = &d->queue[d->qhead];
        if (!d->clock_set || h->pts < d->clock_pts) {
            d->clock_set = 1;
            d->clock_ns = now;
            d->clock_pts = h->pts;
        }
        int skipped = 0;
        for (int guard = 0; !no_catchup && guard < 600 && !d->queue[d->qhead].last; guard++) {
            const int64_t due = d->clock_pts + (now - d->clock_ns);
            if (d->queue[d->qhead].pts + late >= due) break;
            if (d->qn < 2) break;
            picture_free(&d->queue[d->qhead]);
            d->qhead = (d->qhead + 1) % MAX_QUEUE;
            d->qn--;
            overflow_fill(d);
            skipped++;
        }
        d->skipped += skipped;
        __atomic_add_fetch(&movie_totals[1], skipped, __ATOMIC_RELAXED);
    }

    /* Hold previous frame if next frame is >25 ms ahead of movie clock */
    int held = 0;
    {
        static int no_hold = -1;
        if (no_hold < 0) no_hold = env_on("HOS_VIDEO_NO_HOLD");
        const int64_t early = 25000000ll;
        const Picture *h = &d->queue[d->qhead];
        Pool *to = (Pool *)host_of(d->slots[slot], POOL_MAGIC);
        const int from_slot = d->shown_slot - 1;
        const Pool *from = (from_slot >= 0 && from_slot < MAX_SLOTS && d->slot_pts[from_slot] == d->last_pts)
                               ? (const Pool *)host_of(d->slots[from_slot], POOL_MAGIC) : NULL;
        if (!no_hold && d->clock_set && d->out_ns && !h->last &&
            h->pts - d->clock_pts > movie_now() - d->clock_ns + early &&
            to && from && to->read_by_api && from->read_by_api &&
            to->w == from->w && to->h == from->h && to->nv12 && from->nv12) {
            if (to != from) {
                memcpy(to->nv12, from->nv12, (size_t)to->w * to->h * 3 / 2);
                const int rgba = from->rgba && to->rgba && !from->rgba_stale;
                if (rgba) memcpy(to->rgba, from->rgba, (size_t)to->w * to->h * 4);
                to->rgba_stale = !rgba;
            }
            d->slot_pts[slot] = d->last_pts;
            d->slot_last[slot] = 0;
            d->busy[slot] = 1;
            d->shown_slot = slot + 1;
            d->held++;
            held = 1;
        }
    }

    if (!held) {
        Picture *p = &d->queue[d->qhead];
        Pool *o = (Pool *)host_of(d->slots[slot], POOL_MAGIC);
        const int ok = (o && o->nv12 != NULL && p->nv12 != NULL);
        const int w = !ok ? 0 : (p->w < o->w ? p->w : o->w);
        const int h = !ok ? 0 : (p->h < o->h ? p->h : o->h);
        for (int y = 0; y < h; y++)
            memcpy(o->nv12 + (size_t)y * o->w, p->nv12 + (size_t)y * p->w, (size_t)w);
        for (int y = 0; y < h / 2; y++)
            memcpy(o->nv12 + (size_t)o->w * o->h + (size_t)y * o->w,
                   p->nv12 + (size_t)p->w * p->h + (size_t)y * p->w, (size_t)w);
        if (o) o->rgba_stale = 1;

        if (o && o->mem && o->mem_size && !o->read_by_api && ok) {
            const size_t nv12_size = (size_t)o->w * o->h * 3 / 2;
            const size_t rgba_size = (size_t)o->w * o->h * 4;
            const int rgba = (o->format != 0 && o->mem_size >= rgba_size);
            const size_t need = rgba ? rgba_size : nv12_size;
            void *to = hos_guest_range(o->mem, need);
            if (o->mem_size >= need && to && (!rgba || o->rgba != NULL)) {
                if (rgba && o->rgba_stale) pool_rgba(o);
                memcpy(to, rgba ? o->rgba : o->nv12, need);
                HOS_WRITTEN(to, need);
            }
        }

        d->slot_pts[slot] = d->last_pts = p->pts;
        d->slot_last[slot] = p->last;
        d->shown_slot = slot + 1;
        d->busy[slot] = 1;

        if (video_log() && (d->acquires <= 8 || p->last || d->acquires % 300 == 0)) {
            uint64_t sum = 0, n = 0;
            for (int y = 0; y < p->h; y += 37)
                for (int x = 0; x < p->w; x += 41, n++)
                    sum += p->nv12[(size_t)y * p->w + x];
            hos_log("video: acquire %lld: %dx%d pts %lld%s into slot %d (mean Y %llu)",
                    (long long)d->acquires, p->w, p->h, (long long)p->pts,
                    p->last ? " (last)" : "", slot, (unsigned long long)(n ? sum / n : 0));
        }

        picture_free(&d->last_picture);
        if (!p->last) d->last_picture = *p;
        else picture_free(p);
        memset(p, 0, sizeof *p);
        d->qhead = (d->qhead + 1) % MAX_QUEUE;
        d->qn--;
        overflow_fill(d);
    }

    {
        const int64_t now = movie_now(), gap = d->out_ns ? now - d->out_ns : 0;
        if (gap > d->gap_worst_ns) d->gap_worst_ns = gap;
        if (d->out_ns) {
            d->gaps[now - d->clock_ns >= 5000000000ll][gap < 20000000 ? 0 : gap < 50000000 ? 1 : gap < 90000000 ? 2 : 3]++;
        }
        d->out_ns = now;
        __atomic_add_fetch(&movie_totals[0], 1, __ATOMIC_RELAXED);
        if (gap >= 50000000) __atomic_add_fetch(&movie_totals[2], 1, __ATOMIC_RELAXED);
    }

    input_room(d);
    ReleaseSRWLockExclusive(&d->lock);
    if (away) hos_vcore_back();
    if (ARG(0)) G32(ARG(0)) = (uint32_t)slot;
    RET(0);
}

static void dec_release(Ctx *c) {
    Dec *d = (Dec *)host_of(ARG(0), DEC_MAGIC);
    if (d && (uint32_t)ARG(1) < MAX_SLOTS) d->busy[(uint32_t)ARG(1)] = 0;
    RET(0);
}

static void dec_properties(Ctx *c) {
    Dec *d = (Dec *)host_of(ARG(6), DEC_MAGIC);
    const uint32_t i = (uint32_t)ARG(7);
    const Pool *o = (d && i < MAX_SLOTS) ? (const Pool *)host_of(d->slots[i], POOL_MAGIC) : NULL;
    const uint16_t w = o ? (uint16_t)o->w : 0;
    const uint16_t h = o ? (uint16_t)o->h : 0;
    if (ARG(0)) *(uint16_t *)GP(ARG(0)) = w;
    if (ARG(1)) *(uint16_t *)GP(ARG(1)) = h;
    if (ARG(2)) *(uint16_t *)GP(ARG(2)) = w;
    if (ARG(3)) *(uint16_t *)GP(ARG(3)) = h;
    if (ARG(4)) G64(ARG(4)) = (d && i < MAX_SLOTS) ? (uint64_t)d->slot_pts[i] : 0;
    if (ARG(5)) *(uint8_t *)GP(ARG(5)) = (d && i < MAX_SLOTS) ? (uint8_t)d->slot_last[i] : 0;
    RET(0);
}

/* ---- codec HLE exports (VP9, AV1, VP8) ---- */
#define ANDROID_DEC(P, MIME, WHAT) \
HLE(_ZN2nn5codec36Initialize##P##DecoderByTransferMemoryEPNS0_14##P##DecoderTypeEPvmmttjNS0_23VideoDecoderInputFormatENS0_24VideoDecoderOutputFormatENS0_22VideoDecoderOutputModeE) { \
    dec_init_sized(c, MIME, WHAT, (int)(uint16_t)ARG(4), (int)(uint16_t)ARG(5)); \
} \
HLE(_ZN2nn5codec34Initialize##P##DecoderByRemoteMemoryEPNS0_14##P##DecoderTypeEmttjNS0_23VideoDecoderInputFormatENS0_24VideoDecoderOutputFormatENS0_22VideoDecoderOutputModeE) { \
    dec_init_sized(c, MIME, WHAT, (int)(uint16_t)ARG(2), (int)(uint16_t)ARG(3)); \
} \
HLE(_ZN2nn5codec18Finalize##P##DecoderEPNS0_14##P##DecoderTypeE) { dec_finalize(c); } \
HLE(_ZN2nn5codec24Register##P##DecoderBufferEPNS0_14##P##DecoderTypeEjPNS0_25VideoDecoderImagePoolTypeEj) { dec_register(c); } \
HLE(_ZN2nn5codec15Start##P##DecoderEPNS0_14##P##DecoderTypeE) { RET(0); } \
HLE(_ZN2nn5codec14Stop##P##DecoderEPNS0_14##P##DecoderTypeE) { dec_flush(c, "Stop"); } \
HLE(_ZN2nn5codec15Flush##P##DecoderEPNS0_14##P##DecoderTypeE) { dec_flush(c, "Flush"); } \
HLE(_ZN2nn5codec33Get##P##DecoderSubmissionReadyEventEPNS0_14##P##DecoderTypeE) { RET(ready_event(c)); } \
HLE(_ZN2nn5codec27Submit##P##DecoderInputBufferEPmPNS0_14##P##DecoderTypeEPKvmNS_8TimeSpanEb) { dec_submit(c); } \
HLE(_ZN2nn5codec29Acquire##P##DecoderOutputBufferEPjPNS_2gs16NativeSyncHandleEPNS0_14##P##DecoderTypeE) { dec_acquire(c); } \
HLE(_ZN2nn5codec29Release##P##DecoderOutputBufferEPNS0_14##P##DecoderTypeEjNS_2gs16NativeSyncHandleE) { dec_release(c); } \
HLE(_ZN2nn5codec35Get##P##DecoderOutputBufferPropertiesEPtS1_S1_S1_PNS_8TimeSpanEPbPNS0_14##P##DecoderTypeEj) { dec_properties(c); }

ANDROID_DEC(Vp9, "video/x-vnd.on2.vp9", "VP9")
ANDROID_DEC(Av1, "video/av01",          "AV1")
ANDROID_DEC(Vp8, "video/x-vnd.on2.vp8", "VP8")

HLE(_ZN2nn5codec26UnregisterVp9DecoderBufferEPNS0_14Vp9DecoderTypeEj) { dec_unregister(c); }
HLE(_ZN2nn5codec26UnregisterVp8DecoderBufferEPNS0_14Vp8DecoderTypeEj) { dec_unregister(c); }
HLE(_ZN2nn5codec36SubmitEncryptedVp9DecoderInputBufferEPmPNS0_14Vp9DecoderTypeEPKNS0_18EncryptionPropertyEPKvmNS_8TimeSpanEb) {
    const uint64_t id = submitted();
    if (ARG(0)) G64(ARG(0)) = id;
    RET(0);
}
