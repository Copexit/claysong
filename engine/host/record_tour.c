/* Automated on-device 21-zone pipeline-state recording tour (Section 11 / Decision 7.1).
   Drives the running engine through 21 representative zones using only zone IDs/names and
   controller input (no game-derived binary data shipped), recording HKSTATE2 pipeline states
   (claysong_pipeline_states.bin) and translated programs (programs-<key>.bin) from the
   player's own game dump.

   Features:
   - Resumable per-zone checkpointing via atomic tour_progress.json (tmp + fsync + rename)
   - Live <=5s progress via atomic prepare_status.json (every 500ms) + @@STEP / @@PROGRESS
   - Memory-guard auto-recycle: MemAvailable < 1100 MB (checked pre-zone and every 2s) or
     preventive N=7 zone boundary -> flush caches + save progress + _exit(3)
   - Pause/resume (pause_flag_path) and resumable cancel (cancel_flag_path -> _exit(2))
   - Zero A-button presses once in live play (prevents NPC dialogue traps) */
#include "cs_sym.h"
#include "record_tour.h"
#include "hos.h"
#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#ifndef _WIN32
#include <dlfcn.h>
#include <pthread.h>
#endif

#ifdef __ANDROID__
#include <android/log.h>
#define TLOG(...) __android_log_print(ANDROID_LOG_INFO, "ClaysongTour", __VA_ARGS__)
#define TERR(...) __android_log_print(ANDROID_LOG_ERROR, "ClaysongTour", __VA_ARGS__)
#else
#define TLOG(...) do { fprintf(stderr, "[record_tour] "); fprintf(stderr, __VA_ARGS__); fprintf(stderr, "\n"); } while (0)
#define TERR(...) do { fprintf(stderr, "[record_tour] ERROR: "); fprintf(stderr, __VA_ARGS__); fprintf(stderr, "\n"); } while (0)
#endif

/* Engine / host hooks */
extern volatile int64_t hos_present_count;
int game_current_map(char *out, size_t cap);
int game_state(int *event, int *loading, int *child);
int game_teleport_ask(int index);
int game_teleport_result(int ticket, char *why, size_t why_cap, char *map, size_t map_cap, int *accepted);
void game_live_cheat(int action);
int game_setting_get(const char *key);
void game_setting_set(const char *key, int value);
int rx_control_frame_info(int64_t *presents, int64_t *draws, int *width, int *height);
int rx_query_cache_key_info(char key_out[17], char *driver_out, size_t driver_cap,
                            char *engine_out, size_t engine_cap);
void hos_android_submit_virtual_pad(uint64_t sw_buttons, int32_t lx, int32_t ly, int32_t rx, int32_t ry) __attribute__((weak));
void hos_android_set_ctl_rstick(int32_t rx, int32_t ry) __attribute__((weak));
int hos_android_is_precompile_paused(void) __attribute__((weak));

#define TOUR_SW_BIT_A    (1ULL << 0)
#define TOUR_SW_BIT_B    (1ULL << 1)
#define TOUR_SW_BIT_PLUS (1ULL << 10)

typedef struct TourZone {
    int index;
    const char *slug;
    const char *name;
    int tp_idx;
} TourZone;

static const TourZone kTourZones[21] = {
    {  0, "hillvillage",        "Hill Village",       2 },
    {  1, "forestfolk_forest",   "Forest Village",          0 },
    {  2, "lake_hylia",      "GreatLake",             7 },
    {  3, "greattree_tree",       "Inside the Great Tree",  19 },
    {  4, "stoneclan_city",      "StoneClan City",            11 },
    {  5, "desertclan_valley",   "DesertClan Valley",         15 },
    {  6, "ice_cavern",      "Ice Cavern",            28 },
    {  7, "zoras_domain",    "RiverClan's Domain",         13 },
    {  8, "zoras_fountain",  "RiverClan's Fountain",       14 },
    {  9, "overworld_field",    "Overworld Field",           1 },
    { 10, "lost_woods",      "DeepWoods",             5 },
    { 11, "dm_trail",        "VolcanoPeak Trail",   9 },
    { 12, "dm_crater",       "VolcanoPeak Crater", 10 },
    { 13, "market",          "Market",                 3 },
    { 14, "overworld_castle",   "Overworld Castle",          4 },
    { 15, "dodongos_cavern", "Cave Lizard's Cavern",      20 },
    { 16, "fire_temple",     "Fire Temple",           23 },
    { 17, "water_temple",    "Water Temple",          24 },
    { 18, "shadow_temple",   "Shadow Temple",         25 },
    { 19, "spirit_temple",   "Spirit Temple",         26 },
    { 20, "desert_colossus", "Desert Colossus",       18 },
};

#define TOUR_TOTAL_ZONES 21

typedef struct TourState {
    char cache_key[17];
    char driver_id[256];
    char status_path[512];
    char progress_path[512];
    char pause_path[512];
    char cancel_path[512];
    uint32_t completed_mask;
    int current_zone;
    int passes_completed;
    int pan_secs;
    int mem_guard_mb;
    int recycle_zones;
    size_t states_recorded;
    uint64_t last_status_ms;
} TourState;

static uint64_t tour_mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000L);
}

static uint64_t tour_wall_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000L);
}

static void tour_sleep_ms(int ms) {
    if (ms <= 0) return;
    usleep((useconds_t)ms * 1000u);
}

static void tour_json_escape(const char *src, char *dst, size_t cap) {
    if (!dst || cap == 0) return;
    size_t j = 0;
    if (src) {
        for (const unsigned char *p = (const unsigned char *)src; *p && j + 2 < cap; ++p) {
            if (*p == '"' || *p == '\\') {
                if (j + 2 >= cap) break;
                dst[j++] = '\\';
                dst[j++] = (char)*p;
            } else if (*p >= 0x20) {
                dst[j++] = (char)*p;
            }
        }
    }
    dst[j] = '\0';
}

static int tour_completed_count(uint32_t mask) {
    int n = 0;
    for (int i = 0; i < TOUR_TOTAL_ZONES; ++i) {
        if (mask & (1u << i)) n++;
    }
    return n;
}

static int tour_read_mem_available_mb(void) {
    FILE *f = fopen("/proc/meminfo", "r");
    if (!f) return -1;
    char line[256];
    int avail_mb = -1;
    while (fgets(line, sizeof line, f)) {
        if (strncmp(line, "MemAvailable:", 13) == 0) {
            unsigned long kb = 0;
            if (sscanf(line + 13, "%lu", &kb) == 1) {
                avail_mb = (int)(kb / 1024UL);
            }
            break;
        }
    }
    fclose(f);
    return avail_mb;
}

static size_t tour_vk_flush_caches(void) {
#ifndef _WIN32
    typedef size_t (*flush_fn)(void);
    static flush_fn fn = NULL;
    if (!fn) {
        fn = (flush_fn)cs_sym("rx_vk_flush_recording_caches");
        if (!fn) {
            void *h = dlopen("libclaysong_vk.so", RTLD_NOLOAD | RTLD_NOW);
            if (h) {
                fn = (flush_fn)dlsym(h, "rx_vk_flush_recording_caches");
                dlclose(h);
            }
        }
    }
    if (fn) return fn();
#endif
    return 0;
}

static size_t tour_vk_states_count(void) {
#ifndef _WIN32
    typedef size_t (*count_fn)(void);
    static count_fn fn = NULL;
    if (!fn) {
        fn = (count_fn)cs_sym("rx_vk_recorded_states_count");
        if (!fn) {
            void *h = dlopen("libclaysong_vk.so", RTLD_NOLOAD | RTLD_NOW);
            if (h) {
                fn = (count_fn)dlsym(h, "rx_vk_recorded_states_count");
                dlclose(h);
            }
        }
    }
    if (fn) return fn();
#endif
    return 0;
}

static void tour_release_inputs(void) {
    if (hos_android_submit_virtual_pad) {
        hos_android_submit_virtual_pad(0, 0, 0, 0, 0);
    }
    if (hos_android_set_ctl_rstick) {
        hos_android_set_ctl_rstick(0, 0);
    }
}

static void tour_write_progress_atomic(const TourState *st) {
    if (!st->progress_path[0]) return;
    char tmp_path[600];
    snprintf(tmp_path, sizeof tmp_path, "%s.tmp", st->progress_path);
    FILE *f = fopen(tmp_path, "wb");
    if (!f) {
        TERR("cannot open %s for write: %s", tmp_path, strerror(errno));
        return;
    }
    const int cz = (st->current_zone >= 0 && st->current_zone < TOUR_TOTAL_ZONES) ? st->current_zone : 0;
    char esc_name[128];
    tour_json_escape(kTourZones[cz].name, esc_name, sizeof esc_name);

    fprintf(f,
            "{\n"
            "  \"schema\": 1,\n"
            "  \"cache_key\": \"%s\",\n"
            "  \"total_zones\": %d,\n"
            "  \"completed_zones\": [",
            st->cache_key, TOUR_TOTAL_ZONES);
    int first = 1;
    for (int i = 0; i < TOUR_TOTAL_ZONES; ++i) {
        if (st->completed_mask & (1u << i)) {
            fprintf(f, "%s%d", first ? "" : ",", i);
            first = 0;
        }
    }
    fprintf(f,
            "],\n"
            "  \"current_zone\": %d,\n"
            "  \"current_zone_name\": \"%s\",\n"
            "  \"states_recorded\": %zu,\n"
            "  \"passes_completed\": %d,\n"
            "  \"updated_ms\": %llu\n"
            "}\n",
            cz, esc_name, st->states_recorded, st->passes_completed,
            (unsigned long long)tour_wall_ms());
    fflush(f);
    fsync(fileno(f));
    fclose(f);
    rename(tmp_path, st->progress_path);
}

static void tour_load_progress(TourState *st) {
    if (!st->progress_path[0]) return;
    FILE *f = fopen(st->progress_path, "rb");
    if (!f) return;
    char buf[8192];
    size_t n = fread(buf, 1, sizeof(buf) - 1, f);
    fclose(f);
    buf[n] = '\0';

    /* Verify schema == 1 */
    const char *sp = strstr(buf, "\"schema\"");
    if (!sp) return;
    const char *sc = strchr(sp, ':');
    if (!sc || atoi(sc + 1) != 1) return;

    /* Verify cache_key matches current build/settings key */
    const char *kp = strstr(buf, "\"cache_key\"");
    if (kp) {
        const char *q1 = strchr(kp + 11, '"');
        if (q1) {
            const char *q2 = strchr(q1 + 1, '"');
            if (q2 && (size_t)(q2 - q1 - 1) == 16) {
                char file_key[17];
                memcpy(file_key, q1 + 1, 16);
                file_key[16] = '\0';
                if (st->cache_key[0] && strcmp(file_key, st->cache_key) != 0) {
                    TLOG("tour_progress cache_key changed (%s -> %s); starting fresh tour",
                         file_key, st->cache_key);
                    return;
                }
            }
        }
    }

    /* Parse completed_zones array */
    const char *cp = strstr(buf, "\"completed_zones\"");
    if (cp) {
        const char *lb = strchr(cp, '[');
        const char *rb = lb ? strchr(lb, ']') : NULL;
        if (lb && rb) {
            const char *p = lb + 1;
            while (p < rb) {
                while (p < rb && !isdigit((unsigned char)*p)) p++;
                if (p >= rb) break;
                char *end = NULL;
                long v = strtol(p, &end, 10);
                if (end == p) break;
                if (v >= 0 && v < TOUR_TOTAL_ZONES) {
                    st->completed_mask |= (1u << (unsigned)v);
                }
                p = end;
            }
        }
    }

    const char *pp = strstr(buf, "\"passes_completed\"");
    if (pp) {
        const char *pc = strchr(pp, ':');
        if (pc) st->passes_completed = atoi(pc + 1);
    }

    const char *srp = strstr(buf, "\"states_recorded\"");
    if (srp) {
        const char *src = strchr(srp, ':');
        if (src) st->states_recorded = (size_t)strtoull(src + 1, NULL, 10);
    }

    TLOG("resumed tour_progress.json: completed=%d/%d passes=%d states=%zu",
         tour_completed_count(st->completed_mask), TOUR_TOTAL_ZONES,
         st->passes_completed, st->states_recorded);
}

static void tour_write_status_atomic(TourState *st, const char *phase, int rc,
                                     const char *detail, const char *err_msg, int force) {
    if (!st->status_path[0]) return;
    const uint64_t now = tour_mono_ms();
    if (!force && (now - st->last_status_ms) < 500ULL) return;
    st->last_status_ms = now;

    size_t live_states = tour_vk_states_count();
    if (live_states > st->states_recorded) st->states_recorded = live_states;

    const int done = tour_completed_count(st->completed_mask);
    char esc_drv[512];
    char esc_detail[256];
    char esc_err[256];
    tour_json_escape(st->driver_id, esc_drv, sizeof esc_drv);
    tour_json_escape(detail ? detail : "", esc_detail, sizeof esc_detail);
    tour_json_escape(err_msg ? err_msg : "", esc_err, sizeof esc_err);

    char tmp_path[600];
    snprintf(tmp_path, sizeof tmp_path, "%s.tmp", st->status_path);
    FILE *f = fopen(tmp_path, "wb");
    if (!f) return;
    fprintf(f,
            "{\n"
            "  \"schema\": 1,\n"
            "  \"phase\": \"%s\",\n"
            "  \"step_idx\": 1,\n"
            "  \"step_total\": 5,\n"
            "  \"done\": %d,\n"
            "  \"total\": %d,\n"
            "  \"unit\": \"zones\",\n"
            "  \"detail\": \"%s\",\n"
            "  \"cache_key\": \"%s\",\n"
            "  \"driver_build_id\": \"%s\",\n"
            "  \"programs_count\": 0,\n"
            "  \"pipeline_states_count\": %zu,\n"
            "  \"gfx_built\": 0,\n"
            "  \"cs_built\": 0,\n"
            "  \"failed_count\": 0,\n"
            "  \"rc\": %d,\n"
            "  \"error\": \"%s\",\n"
            "  \"updated_ms\": %llu\n"
            "}\n",
            phase, done, TOUR_TOTAL_ZONES, esc_detail,
            st->cache_key, esc_drv, st->states_recorded,
            rc, esc_err, (unsigned long long)tour_wall_ms());
    fflush(f);
    fsync(fileno(f));
    fclose(f);
    rename(tmp_path, st->status_path);

    if (strcmp(phase, "recording") == 0) {
        printf("@@PROGRESS recording %d/%d zones\n", done, TOUR_TOTAL_ZONES);
        fflush(stdout);
    }
}

static int tour_is_cancelled(const TourState *st) {
    return st->cancel_path[0] && access(st->cancel_path, F_OK) == 0;
}

static int tour_is_paused(const TourState *st) {
    if (st->pause_path[0] && access(st->pause_path, F_OK) == 0) return 1;
    if (hos_android_is_precompile_paused && hos_android_is_precompile_paused()) return 1;
    return 0;
}

static void tour_exit_clean(TourState *st, const char *phase, int rc,
                            const char *detail, const char *err_msg) {
    tour_release_inputs();
    size_t flushed = tour_vk_flush_caches();
    if (flushed > st->states_recorded) st->states_recorded = flushed;
    tour_write_progress_atomic(st);
    tour_write_status_atomic(st, phase, rc, detail, err_msg, 1);
    const int done = tour_completed_count(st->completed_mask);
    if (rc == 0) {
        printf("@@DONE rc=0 cache_key=%s zones=%d states=%zu\n",
               st->cache_key, done, st->states_recorded);
    } else if (rc == 3) {
        printf("@@RECYCLE rc=3 mem_mb=%d completed=%d/%d states=%zu\n",
               tour_read_mem_available_mb(), done, TOUR_TOTAL_ZONES, st->states_recorded);
    } else if (rc == 2) {
        printf("@@DONE rc=2 cache_key=%s zones=%d states=%zu\n",
               st->cache_key, done, st->states_recorded);
    } else {
        printf("@@ERROR rc=%d %s\n", rc, err_msg ? err_msg : "recording tour failed");
    }
    fflush(stdout);
    fflush(stderr);
    _exit(rc);
}

static void tour_poll_controls(TourState *st, const char *active_detail) {
    if (tour_is_cancelled(st)) {
        TLOG("cancel flag detected; flushing and exiting rc=2");
        tour_exit_clean(st, "cancelled", 2, "Recording paused/cancelled", "");
    }
    if (tour_is_paused(st)) {
        tour_release_inputs();
        printf("@@PAUSED\n");
        fflush(stdout);
        TLOG("pause flag detected; holding phase=paused");
        while (tour_is_paused(st)) {
            if (tour_is_cancelled(st)) {
                TLOG("cancel flag detected while paused; exiting rc=2");
                tour_exit_clean(st, "cancelled", 2, "Recording cancelled", "");
            }
            tour_write_status_atomic(st, "paused", 0, "Paused (thermal/user)", "", 0);
            tour_sleep_ms(250);
        }
        printf("@@RESUMED\n");
        fflush(stdout);
        TLOG("resumed from pause");
        tour_write_status_atomic(st, "recording", 0, active_detail, "", 1);
    }
}

static int tour_in_live_play(char *map_out, size_t map_cap, int64_t *draws_out) {
    char map[128] = {0};
    int ev = 1, loading = 1, child = 1;
    int64_t presents = 0, draws = 0;
    int w = 0, h = 0;
    int has_map = game_current_map(map, sizeof map);
    int has_st = game_state(&ev, &loading, &child);
    rx_control_frame_info(&presents, &draws, &w, &h);
    if (map_out && map_cap > 0) snprintf(map_out, map_cap, "%s", has_map ? map : "");
    if (draws_out) *draws_out = draws;
    return (has_map && map[0] && has_st && !ev && !loading && draws >= 32);
}

static void tour_set_noon_lighting(void) {
    if (game_setting_get("debug_tools")) {
        game_live_cheat(112); /* 100 + 12 = noon */
    } else {
        game_setting_set("debug_tools", 1);
        game_setting_set("clock_hour", 12);
        game_setting_set("set_time", 1);
    }
}

static void *record_tour_thread(void *arg) {
    (void)arg;
    TourState st;
    memset(&st, 0, sizeof st);
    st.pan_secs = 12;
    st.mem_guard_mb = 1100;
    st.recycle_zones = 7;

    const char *env_pan = getenv("CLAYSONG_TOUR_PAN_SECS");
    if (env_pan && env_pan[0]) {
        int v = atoi(env_pan);
        if (v >= 4 && v <= 60) st.pan_secs = v;
    }
    const char *env_mem = getenv("CLAYSONG_TOUR_MEM_GUARD_MB");
    if (env_mem && env_mem[0]) {
        int v = atoi(env_mem);
        if (v >= 400 && v <= 4096) st.mem_guard_mb = v;
    }
    const char *env_rec = getenv("CLAYSONG_TOUR_RECYCLE_ZONES");
    if (env_rec && env_rec[0]) {
        int v = atoi(env_rec);
        if (v >= 1 && v <= 21) st.recycle_zones = v;
    }

    rx_query_cache_key_info(st.cache_key, st.driver_id, sizeof st.driver_id, NULL, 0);

    const char *cache_dir = getenv("CLAYSONG_SHADER_CACHE");
    if (!cache_dir || !cache_dir[0]) cache_dir = getenv("XDG_CACHE_HOME");
    if (!cache_dir || !cache_dir[0]) cache_dir = "./cache";

    const char *sp = getenv("CLAYSONG_PRECOMPILE_STATUS_PATH");
    if (sp && sp[0]) snprintf(st.status_path, sizeof st.status_path, "%s", sp);
    else snprintf(st.status_path, sizeof st.status_path, "%s/prepare_status.json", cache_dir);

    const char *tp = getenv("CLAYSONG_TOUR_PROGRESS_PATH");
    if (tp && tp[0]) snprintf(st.progress_path, sizeof st.progress_path, "%s", tp);
    else snprintf(st.progress_path, sizeof st.progress_path, "%s/tour_progress.json", cache_dir);

    const char *pf = getenv("CLAYSONG_PRECOMPILE_PAUSE_FILE");
    if (pf && pf[0]) snprintf(st.pause_path, sizeof st.pause_path, "%s", pf);

    const char *cf = getenv("CLAYSONG_PRECOMPILE_CANCEL_FILE");
    if (cf && cf[0]) snprintf(st.cancel_path, sizeof st.cancel_path, "%s", cf);

    tour_load_progress(&st);

    TLOG("started: key=%s completed=%d/%d pan=%ds mem_guard=%dMB recycle_zones=%d",
         st.cache_key, tour_completed_count(st.completed_mask), TOUR_TOTAL_ZONES,
         st.pan_secs, st.mem_guard_mb, st.recycle_zones);

    if (tour_completed_count(st.completed_mask) >= TOUR_TOTAL_ZONES) {
        TLOG("all %d zones already completed in tour_progress.json; exiting rc=0", TOUR_TOTAL_ZONES);
        tour_exit_clean(&st, "recording", 0, "Recording tour complete (21/21)", "");
    }

    char detail[160];
    snprintf(detail, sizeof detail, "Starting engine (%d/%d)",
             tour_completed_count(st.completed_mask), TOUR_TOTAL_ZONES);
    printf("@@STEP recording %d/%d\n", tour_completed_count(st.completed_mask), TOUR_TOTAL_ZONES);
    fflush(stdout);
    tour_write_status_atomic(&st, "recording", 0, detail, "", 1);

    /* 1. Wait for first presented frame (timeout 180s) */
    const uint64_t boot_deadline = tour_mono_ms() + 180000ULL;
    while (__atomic_load_n(&hos_present_count, __ATOMIC_RELAXED) < 1) {
        tour_poll_controls(&st, detail);
        tour_write_status_atomic(&st, "recording", 0, detail, "", 0);
        if (tour_mono_ms() >= boot_deadline) {
            tour_exit_clean(&st, "error", 1, detail, "timed out waiting for first rendered frame");
        }
        tour_sleep_ms(200);
    }
    TLOG("first frame presented (present_count=%lld)", (long long)__atomic_load_n(&hos_present_count, __ATOMIC_RELAXED));

    /* 2. Boot past title/save menu into live play (A pulses ONLY here, never once in play) */
    snprintf(detail, sizeof detail, "Loading world (%d/%d)",
             tour_completed_count(st.completed_mask), TOUR_TOTAL_ZONES);
    const uint64_t load_deadline = tour_mono_ms() + 180000ULL;
    uint64_t last_press_ms = 0;
    char cur_map[128] = {0};
    int64_t draws = 0;
    while (!tour_in_live_play(cur_map, sizeof cur_map, &draws)) {
        tour_poll_controls(&st, detail);
        tour_write_status_atomic(&st, "recording", 0, detail, "", 0);
        if (tour_mono_ms() >= load_deadline) {
            tour_exit_clean(&st, "error", 1, detail, "timed out waiting to enter live play");
        }
        int ev = 0, loading = 0, child = 0;
        int has_st = game_state(&ev, &loading, &child);
        uint64_t now = tour_mono_ms();
        if ((!has_st || (!loading && (!cur_map[0] || ev))) && (now - last_press_ms) >= 900ULL) {
            last_press_ms = now;
            if (hos_android_submit_virtual_pad) {
                /* Pulse A in menus/title only; if an intro cutscene is active on a map, pulse PLUS */
                uint64_t btn = (cur_map[0] && ev) ? TOUR_SW_BIT_PLUS : TOUR_SW_BIT_A;
                hos_android_submit_virtual_pad(btn, 0, 0, 0, 0);
                tour_sleep_ms(120);
                hos_android_submit_virtual_pad(0, 0, 0, 0, 0);
            }
        }
        tour_sleep_ms(200);
    }
    tour_release_inputs();
    TLOG("entered live play: map=%s draws=%lld", cur_map, (long long)draws);

    /* Brief settle after initial spawn so event manager accepts teleports */
    for (int i = 0; i < 6; ++i) {
        tour_poll_controls(&st, detail);
        tour_write_status_atomic(&st, "recording", 0, detail, "", 0);
        tour_sleep_ms(250);
    }

    /* 3. Per-zone automated recording loop */
    int zones_this_run = 0;
    for (int z = 0; z < TOUR_TOTAL_ZONES; ++z) {
        if (st.completed_mask & (1u << z)) continue;

        const TourZone *zone = &kTourZones[z];
        st.current_zone = z;
        const int done_before = tour_completed_count(st.completed_mask);
        snprintf(detail, sizeof detail, "%s (%d/%d)", zone->name, done_before + 1, TOUR_TOTAL_ZONES);

        tour_poll_controls(&st, detail);

        /* Pre-zone memory-guard & preventive N-zone recycle check */
        int avail_mb = tour_read_mem_available_mb();
        if ((avail_mb > 0 && avail_mb < st.mem_guard_mb) ||
            (zones_this_run > 0 && zones_this_run >= st.recycle_zones)) {
            char rec_detail[160];
            snprintf(rec_detail, sizeof rec_detail, "Recycling memory (%d/%d)", done_before, TOUR_TOTAL_ZONES);
            TLOG("pre-zone recycle trigger: avail=%dMB (guard=%dMB) zones_this_run=%d/%d",
                 avail_mb, st.mem_guard_mb, zones_this_run, st.recycle_zones);
            tour_exit_clean(&st, "recording", 3, rec_detail, "");
        }

        printf("@@STEP recording %d/%d\n", done_before + 1, TOUR_TOTAL_ZONES);
        fflush(stdout);
        tour_write_progress_atomic(&st);
        tour_write_status_atomic(&st, "recording", 0, detail, "", 1);
        TLOG("[%02d/21 %s] starting (tp_idx=%d avail=%dMB)", z + 1, zone->name, zone->tp_idx, avail_mb);

        /* Teleport unless we are on zone 0 and already in HillVillageVillage */
        char before_map[128] = {0};
        game_current_map(before_map, sizeof before_map);
        int need_tp = 1;
        if (z == 0 && strstr(before_map, "HillVillageVillage") != NULL) {
            need_tp = 0;
        }
        if (need_tp) {
            int tp_ok = 0;
            for (int attempt = 1; attempt <= 5 && !tp_ok; ++attempt) {
                tour_poll_controls(&st, detail);
                int ticket = game_teleport_ask(zone->tp_idx);
                if (ticket <= 0) {
                    TERR("[%02d %s] game_teleport_ask(%d) failed", z + 1, zone->slug, zone->tp_idx);
                    tour_sleep_ms(1000);
                    continue;
                }
                uint64_t wait_tp = tour_mono_ms() + 15000ULL;
                while (tour_mono_ms() < wait_tp) {
                    tour_poll_controls(&st, detail);
                    tour_write_status_atomic(&st, "recording", 0, detail, "", 0);
                    char why[128] = {0}, dst_map[128] = {0};
                    int accepted = 0;
                    int r = game_teleport_result(ticket, why, sizeof why, dst_map, sizeof dst_map, &accepted);
                    if (r == 1 && accepted) {
                        tp_ok = 1;
                        TLOG("[%02d %s] teleport accepted -> %s", z + 1, zone->slug, dst_map);
                        break;
                    }
                    if (r == -1 || r == -2 || (r == 1 && !accepted)) {
                        TLOG("[%02d %s] teleport attempt %d not accepted (r=%d acc=%d why=%s)",
                             z + 1, zone->slug, attempt, r, accepted, why);
                        break;
                    }
                    tour_sleep_ms(150);
                }
                if (!tp_ok) tour_sleep_ms(1500);
            }

            /* Wait for arrival + settle (timeout 60s) */
            const uint64_t arrive_deadline = tour_mono_ms() + 60000ULL;
            int saw_change = 0;
            int ready_streak = 0;
            while (tour_mono_ms() < arrive_deadline) {
                tour_poll_controls(&st, detail);
                tour_write_status_atomic(&st, "recording", 0, detail, "", 0);
                char cmap[128] = {0};
                int64_t cdraws = 0;
                int live = tour_in_live_play(cmap, sizeof cmap, &cdraws);
                if (cmap[0] && strcmp(cmap, before_map) != 0) saw_change = 1;
                if (live && cdraws >= 64 && (saw_change || !before_map[0] || !tp_ok)) {
                    ready_streak++;
                    if (ready_streak >= 2) break;
                } else {
                    ready_streak = 0;
                }
                tour_sleep_ms(250);
            }
        }

        /* 3-second quiet settle after arrival */
        for (int s = 0; s < 12; ++s) {
            tour_poll_controls(&st, detail);
            tour_write_status_atomic(&st, "recording", 0, detail, "", 0);
            tour_sleep_ms(250);
        }

        /* Set noon lighting */
        tour_set_noon_lighting();

        /* Smooth 360-deg camera pan + gentle walk/pitch sweep (NO A button!) */
        const uint64_t pan_start = tour_mono_ms();
        const uint64_t pan_end = pan_start + (uint64_t)st.pan_secs * 1000ULL;
        uint64_t last_mem_ms = pan_start;
        while (tour_mono_ms() < pan_end) {
            tour_poll_controls(&st, detail);
            tour_write_status_atomic(&st, "recording", 0, detail, "", 0);

            const uint64_t now = tour_mono_ms();
            const uint64_t elapsed_ms = now - pan_start;

            /* Every 2s during zone, check MemAvailable memory guard */
            if ((now - last_mem_ms) >= 2000ULL) {
                last_mem_ms = now;
                int cur_avail = tour_read_mem_available_mb();
                if (cur_avail > 0 && cur_avail < st.mem_guard_mb) {
                    char rec_detail[160];
                    snprintf(rec_detail, sizeof rec_detail, "Recycling memory (%d/%d)", done_before, TOUR_TOTAL_ZONES);
                    TLOG("[%02d %s] mid-zone memory guard triggered: avail=%dMB < %dMB",
                         z + 1, zone->slug, cur_avail, st.mem_guard_mb);
                    tour_exit_clean(&st, "recording", 3, rec_detail, "");
                }
            }

            /* Pan right-stick 360 deg + subtle pitch & walk without pressing A/B/menus */
            int32_t lx = 0, ly = 0;
            int32_t rx = 32767, ry = 0;
            if (elapsed_ms >= 4000ULL && elapsed_ms < 8000ULL) {
                lx = 0;
                ly = 14000;
                ry = 5000;
            } else if (elapsed_ms >= 8000ULL) {
                double ang = (double)(elapsed_ms - 8000ULL) * 0.002;
                lx = (int32_t)(sin(ang) * 14000.0);
                ly = (int32_t)(cos(ang) * 14000.0);
                ry = -5000;
            }
            if (hos_android_submit_virtual_pad) {
                hos_android_submit_virtual_pad(0, lx, ly, rx, ry);
            } else if (hos_android_set_ctl_rstick) {
                hos_android_set_ctl_rstick(rx, ry);
            }
            tour_sleep_ms(100);
        }
        tour_release_inputs();

        /* Flush caches + checkpoint completed zone atomically */
        size_t states_now = tour_vk_flush_caches();
        if (states_now > st.states_recorded) st.states_recorded = states_now;
        st.completed_mask |= (1u << z);
        zones_this_run++;
        const int done_after = tour_completed_count(st.completed_mask);
        snprintf(detail, sizeof detail, "%s (%d/%d)", zone->name, done_after, TOUR_TOTAL_ZONES);
        tour_write_progress_atomic(&st);
        tour_write_status_atomic(&st, "recording", 0, detail, "", 1);
        TLOG("[%02d/21 %s] DONE: completed=%d/%d states=%zu avail=%dMB",
             z + 1, zone->name, done_after, TOUR_TOTAL_ZONES,
             st.states_recorded, tour_read_mem_available_mb());
    }

    /* All 21 zones completed! */
    st.passes_completed++;
    TLOG("21/21 zones complete (passes=%d states=%zu); flushing and exiting rc=0",
         st.passes_completed, st.states_recorded);
    tour_exit_clean(&st, "recording", 0, "Recording tour complete (21/21)", "");
    return NULL;
}

void hos_record_tour_start(void) {
    const char *en = getenv("CLAYSONG_RECORD_TOUR");
    if (!en || en[0] != '1') return;
#ifndef _WIN32
    static int started = 0;
    if (__atomic_exchange_n(&started, 1, __ATOMIC_ACQ_REL)) return;
    pthread_t th;
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, 2 * 1024 * 1024);
    if (pthread_create(&th, &attr, record_tour_thread, NULL) == 0) {
        pthread_detach(th);
        TLOG("hos_record_tour_start: launched background tour thread");
    } else {
        TERR("hos_record_tour_start: pthread_create failed: %s", strerror(errno));
    }
    pthread_attr_destroy(&attr);
#endif
}
