/* The control bridge (host/control.c, built with HOS_CONTROL_NO_GAME) against a fake game, over the real transport: a
   Unix socket on Linux, a named pipe instance on Windows, each client handed to the bridge as the builder hands them
   (hos_control_adopt). A thread stands in for the builder (it listens and hands each client over: build_core::control,
   whose own tests hold the socket's and the pipe's security), one for the game (a controller read, then a present,
   every 2 ms; draws a frame as a case sets them), and the test is the client. tests/test_control.py builds and runs it.

   control_test <folder> [quit | relaunch | level | mem | handed]: the cases, quit (a child serving while the parent
   asks it to quit), relaunch (the same, asked to start again), the HOS_CONTROL_MEM levels, the memory cases at the
   level in the environment, or clients handed before the bridge starts (Linux). (Windows: quitserve <pipe> and
   relaunchserve <pipe> are the children those start.) */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "control.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <errno.h>
#include <poll.h>
#include <pthread.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#endif

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); exit(1); } } while (0)

/* ---- the platform: sleep, threads, a lock ---- */
#ifdef _WIN32
static void sleep_ms(int ms) { Sleep((DWORD)ms); }
typedef struct { void *(*fn)(void *); void *arg; } Start;
static DWORD WINAPI start_tramp(void *p) {
    Start s = *(Start *)p;
    free(p);
    s.fn(s.arg);
    return 0;
}
static void start_thread(void *(*fn)(void *), void *arg) {
    Start *s = (Start *)malloc(sizeof *s);
    s->fn = fn, s->arg = arg;
    HANDLE t = CreateThread(NULL, 0, start_tramp, s, 0, NULL);
    CHECK(t);
    CloseHandle(t);
}
static SRWLOCK log_mu = SRWLOCK_INIT;
static void log_lock(void) { AcquireSRWLockExclusive(&log_mu); }
static void log_unlock(void) { ReleaseSRWLockExclusive(&log_mu); }
#else
static void sleep_ms(int ms) {
    struct timespec t = {ms / 1000, (long)(ms % 1000) * 1000000L};
    while (nanosleep(&t, &t) && errno == EINTR) {}
}
static void start_thread(void *(*fn)(void *), void *arg) {
    pthread_t t;
    CHECK(pthread_create(&t, NULL, fn, arg) == 0);
    pthread_detach(t);
}
static pthread_mutex_t log_mu = PTHREAD_MUTEX_INITIALIZER;
static void log_lock(void) { pthread_mutex_lock(&log_mu); }
static void log_unlock(void) { pthread_mutex_unlock(&log_mu); }
#endif

/* ---- the fake game ---- */
static volatile int64_t frame;
static volatile double draws_per_frame = 2;
static volatile int64_t draws_total;
static volatile int paused;
#define FRAMES 200000
static uint64_t seen_buttons[FRAMES];
static int32_t seen_stick[FRAMES][4];
static int seen_exclusive[FRAMES];
static char logged[64][300];
static int nlogged;

static int64_t fake_frame(void) { return __atomic_load_n(&frame, __ATOMIC_ACQUIRE); }
static int fake_frame_info(int64_t *replayed, int64_t *draws, int *w, int *h) {
    *replayed = fake_frame(), *draws = draws_total, *w = 1280, *h = 720;
    return 1;
}
static int picture_ready;
static int fake_picture(HosControlPicture *out) {
    if (!__atomic_load_n(&picture_ready, __ATOMIC_RELAXED)) return 0;
    *out = (HosControlPicture){2560, 1440, 1920, 1080};
    return 1;
}
typedef struct { char path[1100]; void (*done)(void *, int64_t, int); void *ctx; int64_t after; } Shot;
static void *shot_thread(void *p) {
    Shot *s = (Shot *)p;
    while (fake_frame() <= s->after) sleep_ms(1);
    const int64_t at = fake_frame();
    FILE *f = fopen(s->path, "wb");
    static const unsigned char head[24] = {0x89, 'P', 'N', 'G', '\r', '\n', 0x1a, '\n', 0, 0, 0, 13, 'I', 'H', 'D', 'R',
                                           0, 0, 2, 0x80, 0, 0, 1, 0x68};   /* (a PNG's header: 640x360) */
    if (f) fwrite(head, 1, sizeof head, f), fclose(f);
    s->done(s->ctx, at, f != NULL);
    free(s);
    return NULL;
}
static int fake_shot(const char *path, int64_t after, void (*done)(void *, int64_t, int), void *ctx) {
    Shot *s = (Shot *)calloc(1, sizeof *s);
    snprintf(s->path, sizeof s->path, "%s", path);
    s->done = done, s->ctx = ctx, s->after = after;
    start_thread(shot_thread, s);
    return 1;
}
/* the game's settings (every mod's, its settings service's, #2434 f): the only list the bridge reads and sets */
static HosControlSetting game_settings[4] = {
    {"text_speed", "Text speed", "Normal", "gameplay", 0, 0, 3, 1, 0, 0},
    {"fps_counter", "FPS counter", "Off", "gameplay", 0, 0, 1, 1, 0, 0},
    {"upscaling", "Upscaler", "Off", "graphics", 0, 0, 2, 1, 1, 1},   /* (a restart's, held here) */
    {"crt_filter", "CRT filter", "Off", "graphics", 0, 0, 4, 1, 0, 0}};
static int fake_game_setting(int i, HosControlSetting *out) {
    if (i < 0 || i >= 4) return 0;
    *out = game_settings[i];
    return 1;
}
static int fake_game_setting_set(const char *key, int v, HosControlSetting *out) {
    for (int i = 0; i < 4; i++) {
        if (strcmp(game_settings[i].key, key)) continue;
        game_settings[i].value = v < game_settings[i].lo ? game_settings[i].lo : v > game_settings[i].hi ? game_settings[i].hi : v;
        snprintf(game_settings[i].text, sizeof game_settings[i].text, "g%d", game_settings[i].value);
        *out = game_settings[i];
        return 1;
    }
    return 0;
}
static void fake_log(const char *line) {
    if (getenv("CONTROL_TEST_VERBOSE")) fprintf(stderr, "log: %s\n", line);
    log_lock();
    snprintf(logged[nlogged++ % 64], sizeof logged[0], "%s", line);
    log_unlock();
    hos_control_log(line);   /* (as hos_log does) */
}
/* a fake mapped region [MEM_BASE, MEM_BASE + MEM_N): the only memory the fake game has */
#define MEM_BASE 0x10000ull
#define MEM_N 4096u
static unsigned char guest[MEM_N];
static int fake_mem_region(uint64_t addr, uint64_t size) {
    uint64_t end;
    if (!size || __builtin_add_overflow(addr, size, &end)) return 0;
    return addr >= MEM_BASE && end <= MEM_BASE + MEM_N;
}
static void fake_mem_read(uint64_t addr, void *dst, uint64_t size) { memcpy(dst, guest + (addr - MEM_BASE), size); }
static void fake_mem_write(uint64_t addr, const void *src, uint64_t size) { memcpy(guest + (addr - MEM_BASE), src, size); }
int hos_control_mem_level(const char *v);   /* (host/control.c) */
static void fake_quit(void) {
    fflush(NULL);
#ifdef _WIN32
    ExitProcess(0);
#else
    _exit(0);
#endif
}
static int fake_restart_yes(void) { return 1; }   /* (the builder took the restart) */
static int fake_restart_no(void) { return 0; }    /* (the builder refused it) */
static void fake_relaunch(void) {   /* (relaunch_case's child: its own exit code, after the bridge let go of the socket) */
    fflush(NULL);
#ifdef _WIN32
    ExitProcess(7);
#else
    _exit(7);
#endif
}
static const char *fake_renderer(void) { return "fake"; }
static int keys_typed[32], keys_n, keys_windowless;   /* (the key command's keys, as the window would have them) */
static int fake_key(int scancode) {
    if (keys_windowless) return 0;
    if (keys_n < 32) keys_typed[keys_n++] = scancode;
    return 1;
}
static int ptr_last[4] = {-1, -1, -1, -1}, ptr_calls;   /* (the pointer command's last action, x, y, button) */
static int fake_pointer(int action, int x, int y, uint32_t button) {
    if (keys_windowless) return 0;
    ptr_last[0] = action, ptr_last[1] = x, ptr_last[2] = y, ptr_last[3] = (int)button, ptr_calls++;
    return 1;
}
static char save_root[1100];   /* (a fake save folder, made by the saves case; empty: not opened yet) */
static int fake_save_root(char *out, size_t cap) {
    if (!save_root[0]) return 0;
    snprintf(out, cap, "%s", save_root);
    return 1;
}
/* (the game) the map and the teleport: a teleport asked for is taken by the game's thread at its next frame, as the player's
   update takes it, unless teleport_held (not in play: nobody takes it). Hero is the child: destination 2 has no child map,
   so it is refused, as the game side's teleport (game/crates/game-core travel.rs) refuses it */
static const char *const dest_child[3] = {"ForestFolkForest_Child", "OverworldField_Child", NULL};
static const char *const dest_adult[3] = {"ForestFolkForest_Adult", "OverworldField_Adult", "DesertClanFortress_Adult"};
static char fake_map_now[80];
static volatile int teleport_asked = -1, teleport_held;
static int tp_ticket, tp_done_ticket, tp_result, tp_taking;   /* (log_lock) */
static int fake_map(char *out, size_t cap) {
    log_lock();
    const int have = fake_map_now[0] != 0;
    if (have) snprintf(out, cap, "%s", fake_map_now);
    log_unlock();
    return have;
}
static int fake_destination(int i, const char **child, const char **adult) {
    if (i < 0 || i >= 3) return 0;
    *child = dest_child[i], *adult = dest_adult[i];
    return 1;
}
/* (the age switch: asked as a teleport is, with teleport_asked = AGE_ASKED + 1 for the adult, + 0 the child; taken, Hero
   that age already: nothing done (result 2), else his age flips and the map reloads in it, as the game side's age switch (game/crates/game-core travel.rs) does.
   stale_age: the state's sample of the age is the other one, as an old sample can be) */
enum { AGE_ASKED = 100 };
static volatile int fake_child = 1, stale_age;
static int fake_state(int *event, int *loading, int *child) {
    if (!fake_map(NULL, 0)) return 0;
    *event = 0, *loading = 1, *child = __atomic_load_n(&fake_child, __ATOMIC_RELAXED) ^ (stale_age != 0);
    return 1;
}
static uint64_t fake_sample_ask(void) { return 1; }
static void fake_sample_cancel(uint64_t ticket) { (void)ticket; }
static int fake_sample(uint64_t ticket, char *out, size_t cap) {
    (void)ticket;   /* this fixture's snapshot is immediately available; the stepped sampler tests demand/cadence */
    char map[80];
    if (!fake_map(map, sizeof map)) return 0;
    const int child = __atomic_load_n(&fake_child, __ATOMIC_RELAXED) ^ (stale_age != 0);
    const int n = snprintf(out, cap,
        "{\"t\":5.0,\"frame\":%lld,\"map\":\"%s\",\"pos\":[-20.1,0,6.8],\"facing\":108.6,\"camera\":45.0,"
        "\"event\":false,\"loading\":true,\"age\":\"%s\",\"life\":12,\"max_life\":16,\"rupees\":7,"
        "\"prompt\":\"Open\",\"music\":\"TestMusic\"}", (long long)fake_frame(), map, child ? "child" : "adult");
    return n >= 0 && (size_t)n < cap;
}
static int fake_teleport(int i) {
    if (i < 0 || i >= 3) return 0;
    log_lock();
    const int ticket = ++tp_ticket;
    __atomic_store_n(&teleport_asked, i, __ATOMIC_RELAXED);
    log_unlock();
    return ticket;
}
static int fake_teleport_result(int ticket, char *why, size_t why_cap, char *map, size_t map_cap, int *accepted) {
    log_lock();
    int r = -2;
    if (tp_done_ticket == ticket) {
        r = tp_result, *accepted = r == 1;
        snprintf(why, why_cap, "%s", r < 0 ? "this destination has no map for the child" : "");
        snprintf(map, map_cap, "%s", r == 1 ? fake_map_now : "");
    } else if (tp_taking == ticket || (tp_ticket == ticket && __atomic_load_n(&teleport_asked, __ATOMIC_RELAXED) >= 0)) r = 0;
    log_unlock();
    return r;
}
static int fake_age(int adult) {
    log_lock();
    const int ticket = ++tp_ticket;
    __atomic_store_n(&teleport_asked, AGE_ASKED + (adult ? 1 : 0), __ATOMIC_RELAXED);
    log_unlock();
    return ticket;
}
static void fake_teleport_cancel(int ticket) {
    log_lock();
    if (tp_ticket == ticket) __atomic_store_n(&teleport_asked, -1, __ATOMIC_RELAXED);
    log_unlock();
}
/* (the development build's trace and watch: what the bridge asks of them, and what it sends back) */
static char re_last[1200];
static int fake_trace(const char *stop_path, char *out, size_t cap) {
    snprintf(re_last, sizeof re_last, "trace %s", stop_path ? stop_path : "start");
    snprintf(out, cap, "\"units\":3");
    return 1;
}
static int fake_watch(uint64_t addr, uint64_t size, const char *stop_path, char *out, size_t cap) {
    snprintf(re_last, sizeof re_last, "watch %llx %llx %s", (unsigned long long)addr, (unsigned long long)size,
             stop_path ? stop_path : "start");
    if (!stop_path && size > 4096) return snprintf(out, cap, "watch: too wide"), 0;
    snprintf(out, cap, "\"hits\":0");
    return 1;
}
static HosControlGame game = {
    .trace = fake_trace, .watch = fake_watch,
    .frame = fake_frame, .frame_info = fake_frame_info, .shot = fake_shot,
    .game_setting = fake_game_setting, .game_setting_set = fake_game_setting_set,
    .mem_region = fake_mem_region, .mem_read = fake_mem_read,
    .mem_write = fake_mem_write, .save_root = fake_save_root, .log = fake_log, .quit = fake_quit,
    .renderer = fake_renderer, .version = "test", .map = fake_map, .destination = fake_destination,
    .teleport = fake_teleport, .teleport_result = fake_teleport_result, .teleport_cancel = fake_teleport_cancel,
    .age = fake_age, .game_state = fake_state, .game_sample_ask = fake_sample_ask,
    .game_sample_cancel = fake_sample_cancel, .game_sample = fake_sample, .picture = fake_picture, .key = fake_key,
    .pointer = fake_pointer};

static void *game_thread(void *unused) {
    (void)unused;
    for (;;) {
        sleep_ms(2);
        if (paused) continue;
        uint64_t b = 0;
        int32_t st[4] = {0, 0, 0, 0};
        const int ex = hos_control_input(&b, st);
        if (!teleport_held) {   /* (taken, then done a while later, as the game's update takes it and then asks for it) */
            log_lock();
            const int t = __atomic_exchange_n(&teleport_asked, -1, __ATOMIC_RELAXED);
            const int ticket = tp_ticket;
            if (t >= 0) tp_taking = ticket;
            log_unlock();
            if (t >= AGE_ASKED) {   /* (the age switch: the current map, reloaded in the age asked for; that age already: none) */
                sleep_ms(20);
                log_lock();
                const int child = t == AGE_ASKED;
                if (__atomic_load_n(&fake_child, __ATOMIC_RELAXED) == child) tp_result = 2;
                else {
                    __atomic_store_n(&fake_child, child, __ATOMIC_RELAXED);
                    snprintf(fake_map_now, sizeof fake_map_now, "%s", child ? dest_child[0] : dest_adult[0]);
                    tp_result = 1;
                }
                tp_done_ticket = ticket, tp_taking = 0;
                log_unlock();
            } else if (t >= 0) {
                sleep_ms(20);
                log_lock();
                tp_done_ticket = ticket, tp_result = dest_child[t] ? 1 : -1, tp_taking = 0;
                if (dest_child[t]) snprintf(fake_map_now, sizeof fake_map_now, "%s", dest_child[t]);
                log_unlock();
            }
        }
        const int64_t f = fake_frame();
        if (f < FRAMES) seen_buttons[f] = b, memcpy(seen_stick[f], st, sizeof st), seen_exclusive[f] = ex;
        draws_total += (int64_t)draws_per_frame;
        __atomic_store_n(&frame, f + 1, __ATOMIC_RELEASE);
    }
    return NULL;
}

/* ---- the client: a connection to the bridge, and the bytes after its last whole line ---- */
static char sock_path[300];
typedef struct {
#ifdef _WIN32
    HANDLE h;
#else
    int fd;
#endif
    char pend[1 << 16];
    size_t n;
} Client;

#ifdef _WIN32
static Client *dial(void) {
    Client *c = (Client *)calloc(1, sizeof *c);
    for (int i = 0; i < 500; i++) {   /* (the bridge has one instance waiting at a time: busy ones are waited for) */
        c->h = CreateFileA(sock_path, GENERIC_READ | GENERIC_WRITE | READ_CONTROL, 0, NULL, OPEN_EXISTING, 0, NULL);
        if (c->h != INVALID_HANDLE_VALUE) return c;
        if (GetLastError() == ERROR_PIPE_BUSY) WaitNamedPipeA(sock_path, 20);
        else sleep_ms(10);
    }
    CHECK(!"the pipe could not be opened");
    return NULL;
}
static void say_raw(Client *c, const void *p, size_t n) {
    DWORD wrote = 0;
    CHECK(WriteFile(c->h, p, (DWORD)n, &wrote, NULL) && wrote == n);
}
/* bytes waiting, ms at most: 1 some, 0 none yet, -1 the bridge's end closed */
static int wait_readable(Client *c, int ms) {
    for (int waited = 0;; waited++) {
        DWORD avail = 0;
        if (!PeekNamedPipe(c->h, NULL, 0, NULL, &avail, NULL)) return -1;
        if (avail) return 1;
        if (waited >= ms) return 0;
        sleep_ms(1);
    }
}
static long read_some(Client *c, void *p, size_t n) {
    DWORD avail = 0, got = 0;
    if (!PeekNamedPipe(c->h, NULL, 0, NULL, &avail, NULL) || !avail) return -1;
    if (!ReadFile(c->h, p, (DWORD)(avail < n ? avail : n), &got, NULL)) return -1;
    return (long)got;
}
static void hangup(Client *c) { CloseHandle(c->h), free(c); }
#else
static Client *dial(void) {
    Client *c = (Client *)calloc(1, sizeof *c);
    c->fd = socket(AF_UNIX, SOCK_STREAM, 0);
    struct sockaddr_un a = {0};
    a.sun_family = AF_UNIX;
    snprintf(a.sun_path, sizeof a.sun_path, "%s", sock_path);
    CHECK(connect(c->fd, (struct sockaddr *)&a, sizeof a) == 0);
    return c;
}
static void say_raw(Client *c, const void *p, size_t n) { CHECK(write(c->fd, p, n) == (ssize_t)n); }
static int wait_readable(Client *c, int ms) {
    struct pollfd p = {c->fd, POLLIN, 0};
    const int r = poll(&p, 1, ms);
    return r < 0 ? -1 : r > 0;
}
static long read_some(Client *c, void *p, size_t n) { return (long)read(c->fd, p, n); }
static void hangup(Client *c) { close(c->fd), free(c); }
#endif
static void say(Client *c, const char *s) { say_raw(c, s, strlen(s)); }
/* one line (without the newline), waiting ms at most: 0 when none came */
static int hear(Client *c, char *out, size_t cap, int ms) {
    for (;;) {
        char *nl = (char *)memchr(c->pend, '\n', c->n);
        if (nl) {
            const size_t n = (size_t)(nl - c->pend);
            CHECK(n < cap);
            memcpy(out, c->pend, n);
            out[n] = 0;
            memmove(c->pend, nl + 1, c->n - n - 1);
            c->n -= n + 1;
            return 1;
        }
        if (wait_readable(c, ms) <= 0) return 0;
        const long r = read_some(c, c->pend + c->n, sizeof c->pend - c->n);
        if (r <= 0) return 0;
        c->n += (size_t)r;
    }
}
/* the reply with this id (events and other replies skipped) */
static void ask(Client *c, const char *req, const char *id_text, char *out, size_t cap, int ms) {
    say(c, req);
    char want[64];
    snprintf(want, sizeof want, "{\"id\":%s,", id_text);
    for (;;) {
        CHECK(hear(c, out, cap, ms));
        if (!strncmp(out, want, strlen(want))) return;
    }
}
/* status until its line has want (and want2, if given), asked again for at most ms: its game state is the one the
   bridge's thread samples every 100 ms, so a change shows within that, not at the next frame */
static void status_until(Client *c, const char *id_text, const char *want, const char *want2, char *out, size_t cap,
                         int ms) {
    char req[64];
    snprintf(req, sizeof req, "{\"id\":%s,\"cmd\":\"status\"}\n", id_text);
    for (int waited = 0;; waited += 20) {
        ask(c, req, id_text, out, cap, 2000);
        if ((strstr(out, want) && (!want2 || strstr(out, want2))) || waited >= ms) return;
        sleep_ms(20);
    }
}
/* the replies with these two ids, whichever comes first (events and other replies skipped) */
static void hear_two(Client *c, const char *id_a, char *a, const char *id_b, char *b, size_t cap, int ms) {
    char want_a[64], want_b[64], line[8192];
    snprintf(want_a, sizeof want_a, "{\"id\":%s,", id_a);
    snprintf(want_b, sizeof want_b, "{\"id\":%s,", id_b);
    a[0] = b[0] = 0;
    while (!a[0] || !b[0]) {
        CHECK(hear(c, line, sizeof line, ms));
        if (!strncmp(line, want_a, strlen(want_a))) snprintf(a, cap, "%s", line);
        if (!strncmp(line, want_b, strlen(want_b))) snprintf(b, cap, "%s", line);
    }
}
static long long num_after(const char *s, const char *key) {
    const char *p = strstr(s, key);
    CHECK(p);
    return atoll(p + strlen(key));
}
/* a reply's "path", its JSON escapes (a Windows path's backslashes) undone */
static void path_of(const char *line, char *out, size_t cap) {
    const char *p = strstr(line, "\"path\":\"");
    CHECK(p);
    p += 8;
    size_t n = 0;
    for (; *p && *p != '"' && n + 1 < cap; p++) out[n++] = *p == '\\' && p[1] ? *++p : *p;
    out[n] = 0;
}
static int file_exists(const char *path) {
    FILE *f = fopen(path, "rb");
    if (f) fclose(f);
    return f != NULL;
}
static void make_dir(const char *p) {
#ifdef _WIN32
    CreateDirectoryA(p, NULL);
#else
    mkdir(p, 0700);
#endif
}
static void write_file(const char *path, const void *data, size_t n) {
    FILE *f = fopen(path, "wb");
    CHECK(f && fwrite(data, 1, n, f) == n);
    fclose(f);
}
static void wait_frames(int64_t n) { const int64_t to = fake_frame() + n; while (fake_frame() < to) sleep_ms(1); }

/* the transport's own name for this run: a socket in the folder, or a pipe named after the process */
static void transport_name(const char *folder, const char *tag) {
#ifdef _WIN32
    (void)folder;
    snprintf(sock_path, sizeof sock_path, "\\\\.\\pipe\\claysong-control-test-%lu-%s", (unsigned long)GetCurrentProcessId(), tag);
#else
    snprintf(sock_path, sizeof sock_path, "%s/%s.sock", folder, tag);
#endif
}

/* The builder's stand-in: it listens at sock_path and hands each client to the bridge (build_core::control) */
#ifdef _WIN32
static void *builder_main(void *unused) {
    (void)unused;
    for (int first = 1;; first = 0) {
        HANDLE h = CreateNamedPipeA(sock_path, PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | (first ? FILE_FLAG_FIRST_PIPE_INSTANCE : 0),
                                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                                    PIPE_UNLIMITED_INSTANCES, 65536, 65536, 0, NULL);
        CHECK(h != INVALID_HANDLE_VALUE);
        OVERLAPPED ov;
        memset(&ov, 0, sizeof ov);
        ov.hEvent = CreateEventA(NULL, TRUE, FALSE, NULL);
        DWORD unused_n;
        const BOOL now = ConnectNamedPipe(h, &ov);
        const DWORD e = now ? 0 : GetLastError();
        const int connected = now || e == ERROR_PIPE_CONNECTED || (e == ERROR_IO_PENDING && GetOverlappedResult(h, &ov, &unused_n, TRUE));
        CloseHandle(ov.hEvent);
        if (!connected || !hos_control_adopt((intptr_t)h)) CloseHandle(h);
    }
    return NULL;
}
static void builder_listen(void) {
    start_thread(builder_main, NULL);
    for (int i = 0; i < 500 && !WaitNamedPipeA(sock_path, 0) && GetLastError() == ERROR_FILE_NOT_FOUND; i++) sleep_ms(2);
}
#else
static int builder_fd = -1;
static void *builder_main(void *unused) {
    (void)unused;
    for (int failed = 0; failed < 100;) {   /* (a listener that keeps failing: given up, the cases fail on it) */
        const int fd = accept4(builder_fd, NULL, NULL, SOCK_CLOEXEC);
        if (fd < 0) {
            fprintf(stderr, "builder stand-in: accept4: %s\n", strerror(errno));
            failed++, sleep_ms(10);
            continue;
        }
        if (!hos_control_adopt(fd)) close(fd);
    }
    return NULL;
}
static void builder_listen(void) {
    struct sockaddr_un a = {0};
    a.sun_family = AF_UNIX;
    snprintf(a.sun_path, sizeof a.sun_path, "%s", sock_path);
    builder_fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    const int ok = builder_fd >= 0 && !bind(builder_fd, (struct sockaddr *)&a, sizeof a) && !listen(builder_fd, 16);
    if (!ok) fprintf(stderr, "builder stand-in: %s: %s\n", sock_path, strerror(errno));
    CHECK(ok);
    start_thread(builder_main, NULL);
}
#endif

#ifdef _WIN32
/* this program again, as a child (quitserve, relaunchserve): its exit code, or the running process */
static HANDLE spawn_self(const char *mode, const char *pipe) {
    char exe[MAX_PATH], cmd[MAX_PATH * 2 + 400];
    CHECK(GetModuleFileNameA(NULL, exe, MAX_PATH));
    snprintf(cmd, sizeof cmd, "\"%s\" . %s %s", exe, mode, pipe);
    STARTUPINFOA si = {sizeof si};
    PROCESS_INFORMATION pi;
    CHECK(CreateProcessA(exe, cmd, NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi));
    CloseHandle(pi.hThread);
    return pi.hProcess;
}
static DWORD wait_exit(HANDLE p, DWORD ms) {
    DWORD code = 999;
    CHECK(WaitForSingleObject(p, ms) == WAIT_OBJECT_0);
    GetExitCodeProcess(p, &code);
    CloseHandle(p);
    return code;
}
#endif

static void quit_case(const char *folder) {
    transport_name(folder, "quit");
#ifdef _WIN32
    HANDLE child = spawn_self("quitserve", sock_path);
#else
    const pid_t child = fork();
    if (child == 0) {
        builder_listen();
        if (!hos_control_serve(sock_path, &game)) _exit(3);
        start_thread(game_thread, NULL);
        for (;;) pause();
    }
    struct stat st;
    for (int i = 0; i < 500 && stat(sock_path, &st); i++) sleep_ms(2);
#endif
    Client *c = dial();
    char line[4096];
    ask(c, "{\"id\":9,\"cmd\":\"quit\"}\n", "9", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"quitting\":true"));
#ifdef _WIN32
    CHECK(wait_exit(child, 5000) == 0);
    hangup(c);
    CHECK(CreateFileA(sock_path, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING, 0, NULL) == INVALID_HANDLE_VALUE);
    puts("PASS: quit: the reply, then a clean exit, the pipe gone");
#else
    int status = 0;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0);
    CHECK(!hear(c, line, sizeof line, 2000));   /* (the connection ended with the game) */
    hangup(c);
    puts("PASS: quit: the reply, then a clean exit, the connection ended");
#endif
}

/* relaunch: the reply comes first, then the bridge lets go of its socket and the game's relaunch runs (here: an exit
   with its own code), so that the game started again can serve the same name */
static void relaunch_case(const char *folder) {
    transport_name(folder, "relaunch");
#ifdef _WIN32
    HANDLE child = spawn_self("relaunchserve", sock_path);
#else
    const pid_t child = fork();
    if (child == 0) {
        game.relaunch = fake_relaunch, game.restart_ask = fake_restart_yes;
        builder_listen();
        if (!hos_control_serve(sock_path, &game)) _exit(3);
        start_thread(game_thread, NULL);
        for (;;) pause();
    }
    struct stat st;
    for (int i = 0; i < 500 && stat(sock_path, &st); i++) sleep_ms(2);
#endif
    Client *c = dial();
    char line[4096];
    ask(c, "{\"id\":11,\"cmd\":\"relaunch\"}\n", "11", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"relaunching\":true"));
#ifdef _WIN32
    CHECK(wait_exit(child, 5000) == 7);
    hangup(c);
    CHECK(CreateFileA(sock_path, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING, 0, NULL) == INVALID_HANDLE_VALUE);
    puts("PASS: relaunch: the reply, then the game's relaunch, the pipe gone with it");
#else
    int status = 0;
    CHECK(waitpid(child, &status, 0) == child);
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 7);
    CHECK(!hear(c, line, sizeof line, 2000));   /* (the connection ended with the game: the client dials again) */
    hangup(c);
    puts("PASS: relaunch: the reply, then the game's relaunch, the connection ended");
#endif
}

static void level_unit(void) {
    struct { const char *v; int lvl; } cases[] = {
        {NULL, 0}, {"", 0}, {"ro", 1}, {"RO", 1}, {"r", 1}, {"read", 1}, {"Read", 1},
        {"rw", 2}, {"RW", 2}, {"readwrite", 2}, {"ReadWrite", 2},
        {"w", -1}, {"rwx", -1}, {"yes", -1}, {"1", -1}, {"readwritex", -1}};
    for (unsigned i = 0; i < sizeof cases / sizeof *cases; i++)
        CHECK(hos_control_mem_level(cases[i].v) == cases[i].lvl);
    puts("PASS: HOS_CONTROL_MEM levels (ro/r/read, rw/readwrite, bad values)");
}

static void mem_case(const char *folder) {
    const int level = hos_control_mem_level(getenv("HOS_CONTROL_MEM"));   /* what this run was started with */
    for (unsigned i = 0; i < MEM_N; i++) guest[i] = (unsigned char)(i * 7 + 3);
    transport_name(folder, "mem");
    builder_listen();
    CHECK(hos_control_serve(sock_path, &game));
    start_thread(game_thread, NULL);
    Client *c = dial();
    static char line[70000];
    if (level <= 0) {   /* unset, empty, or a bad value: every mem command is forbidden, with the hint */
        ask(c, "{\"id\":1,\"cmd\":\"mem_read\",\"addr\":65536,\"size\":4}\n", "1", line, sizeof line, 2000);
        CHECK(strstr(line, "\"error\":\"forbidden\"") && strstr(line, "HOS_CONTROL_MEM"));
        puts("PASS: memory off: mem_read is forbidden with the hint");
        paused = 1;
        return;
    }
    /* a read in range (ro and rw) */
    ask(c, "{\"id\":2,\"cmd\":\"mem_read\",\"addr\":65536,\"size\":8}\n", "2", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"format\":\"hex\"") && strstr(line, "\"data\":\"030a11181f262d34\""));
    ask(c, "{\"id\":3,\"cmd\":\"mem_read\",\"addr\":65536,\"size\":4,\"format\":\"base64\"}\n", "3", line, sizeof line, 2000);
    CHECK(strstr(line, "\"data\":\"AwoRGA==\""));
    /* out of range: below, above, and crossing the end */
    ask(c, "{\"id\":4,\"cmd\":\"mem_read\",\"addr\":0,\"size\":4}\n", "4", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"out_of_range\""));
    ask(c, "{\"id\":5,\"cmd\":\"mem_read\",\"addr\":69632,\"size\":1}\n", "5", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"out_of_range\""));
    ask(c, "{\"id\":6,\"cmd\":\"mem_read\",\"addr\":69630,\"size\":4}\n", "6", line, sizeof line, 2000);   /* crosses MEM_BASE+MEM_N */
    CHECK(strstr(line, "\"error\":\"out_of_range\""));
    ask(c, "{\"id\":7,\"cmd\":\"mem_read\",\"addr\":65536,\"size\":2000000}\n", "7", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));   /* over 1 MB */
    /* addresses as strings: 0x hex or decimal; no sign, no octal, no fraction, nothing past 64 bits */
    ask(c, "{\"id\":71,\"cmd\":\"mem_read\",\"addr\":\"0x10000\",\"size\":\"2\"}\n", "71", line, sizeof line, 2000);
    CHECK(strstr(line, "\"data\":\"030a\""));
    static const char *const bad_addrs[] = {"\"-1\"", "\"+65536\"", "\" 65536\"", "\"0x\"", "\"0x10000000000000000\"",
                                            "\"99999999999999999999999\"", "65536.5", "\"65536x\""};
    for (unsigned i = 0; i < sizeof bad_addrs / sizeof *bad_addrs; i++) {
        char req[200];
        snprintf(req, sizeof req, "{\"id\":72,\"cmd\":\"mem_read\",\"addr\":%s,\"size\":2}\n", bad_addrs[i]);
        ask(c, req, "72", line, sizeof line, 2000);
        CHECK(strstr(line, "\"error\":\"bad_request\""));
    }
    ask(c, "{\"id\":73,\"cmd\":\"mem_read\",\"addr\":\"065536\",\"size\":2}\n", "73", line, sizeof line, 2000);
    CHECK(strstr(line, "\"data\":\"030a\""));   /* (decimal, not octal) */
    /* many ranges in one snapshot */
    ask(c, "{\"id\":8,\"cmd\":\"mem_read_many\",\"ranges\":[{\"addr\":65536,\"size\":2},{\"addr\":65792,\"size\":2}]}\n",
        "8", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ranges\":[") && strstr(line, "\"addr\":65536") && strstr(line, "\"addr\":65792"));
    /* watch: allowed with reads on; its range checked as an address and a size */
    ask(c, "{\"id\":80,\"cmd\":\"watch\",\"addr\":\"0x10000\",\"size\":4}\n", "80", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && !strcmp(re_last, "watch 10000 4 start"));
    ask(c, "{\"id\":81,\"cmd\":\"watch\",\"addr\":\"-1\",\"size\":4}\n", "81", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    ask(c, "{\"id\":82,\"cmd\":\"watch\",\"addr\":65536,\"size\":100000}\n", "82", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"unavailable\"") && strstr(line, "too wide"));
    ask(c, "{\"id\":83,\"cmd\":\"watch\",\"action\":\"stop\",\"name\":\"w1\"}\n", "83", line, sizeof line, 2000);
    CHECK(strstr(line, "\"hits\":0") && strstr(line, "re-w1.watch"));
    if (level < 2) {   /* ro: writes refused */
        ask(c, "{\"id\":9,\"cmd\":\"mem_write\",\"addr\":65536,\"hex\":\"ff\"}\n", "9", line, sizeof line, 2000);
        CHECK(strstr(line, "\"error\":\"forbidden\"") && strstr(line, "rw"));
        CHECK(guest[0] == 3);   /* unchanged */
        puts("PASS: HOS_CONTROL_MEM=ro: reads work, bounds enforced, writes forbidden");
        paused = 1;
        return;
    }
    /* rw: a write, then read it back */
    ask(c, "{\"id\":10,\"cmd\":\"mem_write\",\"addr\":65536,\"hex\":\"deadbeef\"}\n", "10", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"wrote\":4"));
    ask(c, "{\"id\":11,\"cmd\":\"mem_read\",\"addr\":65536,\"size\":4}\n", "11", line, sizeof line, 2000);
    CHECK(strstr(line, "\"data\":\"deadbeef\""));
    CHECK(guest[0] == 0xde && guest[3] == 0xef);
    ask(c, "{\"id\":12,\"cmd\":\"mem_write\",\"addr\":0,\"hex\":\"00\"}\n", "12", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"out_of_range\""));
    ask(c, "{\"id\":13,\"cmd\":\"mem_write\",\"addr\":65536,\"hex\":\"zz\"}\n", "13", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    puts("PASS: HOS_CONTROL_MEM=rw: a write lands and reads back; bounds and bad bytes refused");
    paused = 1;
}

#ifndef _WIN32
/* The builder listens and hands each client over the game's channel (build_core::control, builder_connection's
   control_client). The builder listens from the game's hello, long before
   the game starts its bridge: a client handed then is kept until the bridge runs, and answered, never closed (it was
   closed, and dev.py ab's wait for ready=present said "the game closed the connection"). One handed after the start too;
   the game never makes a socket of its own */
static void handed_case(const char *folder) {
    int early[2], late[2];
    CHECK(!socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, early));
    CHECK(!socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, late));
    CHECK(hos_control_adopt(early[1]));   /* (the bridge not started yet) */
    snprintf(sock_path, sizeof sock_path, "%s/handed.sock", folder);
    CHECK(hos_control_serve(sock_path, &game));
    start_thread(game_thread, NULL);
    static char line[70000];
    Client *a = (Client *)calloc(1, sizeof *a);
    a->fd = early[0];
    ask(a, "{\"id\":1,\"cmd\":\"status\"}\n", "1", line, sizeof line, 5000);
    CHECK(strstr(line, "\"ok\":true"));
    CHECK(hos_control_adopt(late[1]));
    Client *b = (Client *)calloc(1, sizeof *b);
    b->fd = late[0];
    ask(b, "{\"id\":2,\"cmd\":\"status\"}\n", "2", line, sizeof line, 5000);
    CHECK(strstr(line, "\"ok\":true"));
    CHECK(!file_exists(sock_path));   /* (the builder's to listen at, not the game's) */
    puts("PASS: clients the builder hands over, before the bridge starts and after, are answered");
    paused = 1;
}
#endif

int main(int argc, char **argv) {
    CHECK(argc >= 2);
#ifdef _WIN32
    if (argc > 3 && !strcmp(argv[2], "quitserve")) {   /* (quit_case's child) */
        snprintf(sock_path, sizeof sock_path, "%s", argv[3]);
        builder_listen();
        if (!hos_control_serve(sock_path, &game)) return 3;
        start_thread(game_thread, NULL);
        for (;;) sleep_ms(1000);
    }
    if (argc > 3 && !strcmp(argv[2], "relaunchserve")) {   /* (relaunch_case's child) */
        snprintf(sock_path, sizeof sock_path, "%s", argv[3]);
        game.relaunch = fake_relaunch, game.restart_ask = fake_restart_yes;
        builder_listen();
        if (!hos_control_serve(sock_path, &game)) return 3;
        start_thread(game_thread, NULL);
        for (;;) sleep_ms(1000);
    }
#endif
    if (argc > 2 && !strcmp(argv[2], "quit")) return quit_case(argv[1]), 0;
    if (argc > 2 && !strcmp(argv[2], "relaunch")) return relaunch_case(argv[1]), 0;
    if (argc > 2 && !strcmp(argv[2], "level")) return level_unit(), 0;
    if (argc > 2 && !strcmp(argv[2], "mem")) return mem_case(argv[1]), 0;
#ifndef _WIN32
    if (argc > 2 && !strcmp(argv[2], "handed")) return handed_case(argv[1]), 0;
#endif
    static char line[70000];

    transport_name(argv[1], "game");
    builder_listen();
    CHECK(hos_control_serve(sock_path, &game));
    start_thread(game_thread, NULL);
    Client *c = dial();

    ask(c, "{\"id\":1,\"cmd\":\"status\"}\n", "1", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"frame\":") && strstr(line, "\"version\":\"test\"") &&
          strstr(line, "\"renderer\":\"fake\"") && strstr(line, "\"window\":{\"width\":1280,\"height\":720}"));
    CHECK(strstr(line, "\"game_picture\":null"));
    __atomic_store_n(&picture_ready, 1, __ATOMIC_RELAXED);
    ask(c, "{\"id\":\"picture\",\"cmd\":\"status\"}\n", "\"picture\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"window\":{\"width\":1280,\"height\":720}") &&
          strstr(line, "\"game_picture\":{\"texture_width\":2560,\"texture_height\":1440,\"width\":1920,\"height\":1080}"));
    puts("PASS: status");

    /* malformed requests: an error, and the connection goes on */
    say(c, "{not json\n");
    CHECK(hear(c, line, sizeof line, 2000) && strstr(line, "\"id\":null") && strstr(line, "\"error\":\"bad_json\""));
    ask(c, "{\"id\":\"x\",\"cmd\":\"fly\"}\n", "\"x\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"unknown_cmd\""));
    /* (a game that cannot start again: relaunch refused, and the connection goes on) */
    ask(c, "{\"id\":\"r\",\"cmd\":\"relaunch\"}\n", "\"r\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"unavailable\""));
    /* (a restart the builder refuses: said, nothing closed, and the connection goes on) */
    game.relaunch = fake_relaunch, game.restart_ask = fake_restart_no;
    ask(c, "{\"id\":\"r2\",\"cmd\":\"relaunch\"}\n", "\"r2\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"refused\""));
    game.relaunch = NULL, game.restart_ask = NULL;
    /* (keys: one, or a list in order; a scancode out of range or a list too long refused; no window, unavailable) */
    ask(c, "{\"id\":\"k1\",\"cmd\":\"key\",\"scancode\":73}\n", "\"k1\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"keys\":1") && keys_n == 1 && keys_typed[0] == 73);
    ask(c, "{\"id\":\"k2\",\"cmd\":\"key\",\"scancodes\":[81,40]}\n", "\"k2\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"keys\":2") && keys_n == 3 && keys_typed[1] == 81 && keys_typed[2] == 40);
    ask(c, "{\"id\":\"k3\",\"cmd\":\"key\",\"scancode\":256}\n", "\"k3\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\"") && keys_n == 3);
    ask(c, "{\"id\":\"k4\",\"cmd\":\"key\",\"scancodes\":[4,4,4,4,4,4,4,4,4,4,4,4,4,4,4,4,4]}\n", "\"k4\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\"") && keys_n == 3);
    ask(c, "{\"id\":\"k5\",\"cmd\":\"key\"}\n", "\"k5\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\"") && keys_n == 3);
    keys_windowless = 1;
    ask(c, "{\"id\":\"k6\",\"cmd\":\"key\",\"scancode\":4}\n", "\"k6\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"unavailable\""));
    ask(c, "{\"id\":\"p0\",\"cmd\":\"pointer\",\"x\":5,\"y\":6}\n", "\"p0\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"unavailable\"") && ptr_calls == 0);
    keys_windowless = 0;
    /* the pointer: moved, pressed and let go at a point of the window's pixels, given back; refused without a point or
       with a bad action or button */
    ask(c, "{\"id\":\"p1\",\"cmd\":\"pointer\",\"x\":1500,\"y\":300}\n", "\"p1\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"x\":1500") && ptr_last[0] == 0 && ptr_last[1] == 1500 && ptr_last[2] == 300);
    ask(c, "{\"id\":\"p2\",\"cmd\":\"pointer\",\"action\":\"down\",\"x\":7,\"y\":8,\"button\":\"right\"}\n", "\"p2\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && ptr_last[0] == 1 && ptr_last[1] == 7 && ptr_last[3] == 2);
    ask(c, "{\"id\":\"p3\",\"cmd\":\"pointer\",\"action\":\"up\",\"x\":7,\"y\":8}\n", "\"p3\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && ptr_last[0] == 2 && ptr_last[3] == 1);
    ask(c, "{\"id\":\"p4\",\"cmd\":\"pointer\",\"action\":\"leave\"}\n", "\"p4\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && ptr_last[0] == 3);
    const int calls = ptr_calls;
    ask(c, "{\"id\":\"p5\",\"cmd\":\"pointer\",\"action\":\"down\"}\n", "\"p5\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    ask(c, "{\"id\":\"p6\",\"cmd\":\"pointer\",\"action\":\"drag\",\"x\":1,\"y\":1}\n", "\"p6\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    ask(c, "{\"id\":\"p7\",\"cmd\":\"pointer\",\"x\":1,\"y\":1,\"button\":\"side\"}\n", "\"p7\"", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\"") && ptr_calls == calls);
    say(c, "[1,2]\n");
    CHECK(hear(c, line, sizeof line, 2000) && strstr(line, "\"error\":\"bad_request\""));
    ask(c, "{\"id\":{\"a\":[1,true]}}\n", "{\"a\":[1,true]}", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    ask(c, "{\"id\":2,\"cmd\":\"press\",\"buttons\":\"A+NOPE\"}\n", "2", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\"") && strstr(line, "NOPE"));
    ask(c, "{\"id\":3,\"cmd\":\"press\",\"buttons\":\"A\",\"frames\":0}\n", "3", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    say(c, "\n   \r\n");   /* (empty lines: nothing) */
    ask(c, "{\"id\":\"tab\\t\\u00e9\",\"cmd\":\"status\"}\n", "\"tab\\t\xc3\xa9\"", line, sizeof line, 2000);
    /* numbers past int64_t's range: refused, never converted (undefined behaviour) */
    ask(c, "{\"id\":5,\"cmd\":\"press\",\"buttons\":\"A\",\"frames\":1e300}\n", "5", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    ask(c, "{\"id\":6,\"cmd\":\"press\",\"buttons\":\"A\",\"at\":-1e300}\n", "6", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    ask(c, "{\"id\":7,\"cmd\":\"wait\",\"event\":\"present\",\"frames\":1e300}\n", "7", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    ask(c, "{\"id\":8,\"cmd\":\"wait\",\"event\":\"frame\",\"frame\":1e300,\"timeout\":0.05}\n", "8", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"timeout\""));
    ask(c, "{\"id\":9,\"cmd\":\"sequence\",\"script\":\"1e300:A\"}\n", "9", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    ask(c, "{\"id\":10,\"cmd\":\"sequence\",\"script\":\"0:A/1e300\",\"units\":\"hos\"}\n", "10", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    {   /* an id longer than 200 characters as JSON: refused (it was taken as null) */
        char big[400];
        memset(big, 'x', 260);
        big[260] = 0;
        char req[600];
        snprintf(req, sizeof req, "{\"id\":\"%s\",\"cmd\":\"status\"}\n", big);
        ask(c, req, "null", line, sizeof line, 2000);
        CHECK(strstr(line, "\"error\":\"bad_request\"") && strstr(line, "id: too long"));
    }
    puts("PASS: malformed JSON, unknown commands, bad arguments: errors, the connection kept");

    {   /* a line past 64 KB: refused, and the next request is served */
        static char big[100000];
        memset(big, 'x', sizeof big);
        say_raw(c, big, sizeof big);
        say(c, "\n");
        CHECK(hear(c, line, sizeof line, 2000) && strstr(line, "\"error\":\"too_long\""));
        ask(c, "{\"id\":4,\"cmd\":\"status\"}\n", "4", line, sizeof line, 2000);
        CHECK(strstr(line, "\"ok\":true"));
        puts("PASS: an oversized line is refused, the next one served");
    }

    /* press: held exactly its frames, from the first controller read after the request */
    ask(c, "{\"id\":5,\"cmd\":\"press\",\"buttons\":[\"A\"],\"frames\":5}\n", "5", line, sizeof line, 3000);
    CHECK(strstr(line, "\"ok\":true"));
    {
        const long long s = num_after(line, "\"start\":"), e = num_after(line, "\"end\":");
        CHECK(e == s + 5 && s >= 0);
        CHECK((s == 0 || !(seen_buttons[s - 1] & 1)) && !(seen_buttons[e] & 1));
        for (long long i = s; i < e; i++) CHECK(seen_buttons[i] == 1 && !seen_exclusive[i]);
        CHECK(num_after(line, "\"frame\":") >= e);
    }
    puts("PASS: press A for 5 frames: exactly frames start..end-1");

    ask(c, "{\"id\":6,\"cmd\":\"stick\",\"stick\":\"R\",\"x\":-1,\"y\":0.5,\"frames\":3,\"exclusive\":true}\n", "6", line,
        sizeof line, 3000);
    {
        const long long s = num_after(line, "\"start\":"), e = num_after(line, "\"end\":");
        CHECK(e == s + 3);
        for (long long i = s; i < e; i++)
            CHECK(seen_stick[i][2] == -32767 && seen_stick[i][3] == 16384 && seen_stick[i][0] == 0 && seen_exclusive[i]);
        CHECK(!seen_exclusive[e]);
    }
    puts("PASS: stick R (-1, 0.5) for 3 frames, exclusive while it lasts");

    ask(c, "{\"id\":7,\"cmd\":\"sequence\",\"script\":\"0:A/3,10:B+LX=-16000/2\"}\n", "7", line, sizeof line, 3000);
    {
        const long long s = num_after(line, "\"start\":"), e = num_after(line, "\"end\":");
        CHECK(e == s + 12);
        CHECK(seen_buttons[s] == 1 && seen_buttons[s + 2] == 1 && seen_buttons[s + 3] == 0);
        CHECK(seen_buttons[s + 10] == 2 && seen_stick[s + 10][0] == -16000 && seen_buttons[s + 12] == 0);
    }
    ask(c, "{\"id\":8,\"cmd\":\"sequence\",\"steps\":[{\"at\":0,\"buttons\":\"ZL\",\"frames\":4},{\"at\":2,\"lx\":1,\"frames\":1}]}\n",
        "8", line, sizeof line, 3000);
    {
        const long long s = num_after(line, "\"start\":");
        CHECK(seen_buttons[s] == 1 << 8 && seen_stick[s + 2][0] == 32767 && seen_stick[s + 3][0] == 0);
    }
    ask(c, "{\"id\":81,\"cmd\":\"sequence\",\"script\":\"1:A/100\",\"units\":\"hos\"}\n", "81", line, sizeof line, 3000);
    CHECK(num_after(line, "\"end\":") - num_after(line, "\"start\":") == 6);   /* (100 ms at 60 frames a second, from 1 s on) */
    puts("PASS: sequence: a script in frames, steps, HOS_INPUT units");

    ask(c, "{\"id\":9,\"cmd\":\"press\",\"buttons\":\"X\",\"frames\":50,\"wait\":false}\n", "9", line, sizeof line, 2000);
    CHECK(strstr(line, "\"queued\":1"));
    wait_frames(5);
    ask(c, "{\"id\":10,\"cmd\":\"release\"}\n", "10", line, sizeof line, 2000);
    CHECK(strstr(line, "\"released\":1"));
    wait_frames(3);
    CHECK(seen_buttons[fake_frame() - 1] == 0);
    puts("PASS: press without waiting, and release");

    {   /* inputs nobody waits for are freed once over: more of them than the queue holds, one after another */
        for (int i = 0; i < 300; i++) {
            char req[200], idt[16];
            snprintf(idt, sizeof idt, "%d", 1000 + i);
            snprintf(req, sizeof req, "{\"id\":%d,\"cmd\":\"press\",\"buttons\":\"B\",\"frames\":1,\"wait\":false}\n", 1000 + i);
            ask(c, req, idt, line, sizeof line, 2000);
            CHECK(strstr(line, "\"queued\":1"));
            if (i % 50 == 0) wait_frames(2);
        }
        wait_frames(10);
        sleep_ms(20);
        ask(c, "{\"id\":1400,\"cmd\":\"status\"}\n", "1400", line, sizeof line, 2000);
        CHECK(strstr(line, "\"queued\":0"));
        puts("PASS: presses without waiting are freed once over (300 of them; the queue holds 256)");
    }
    {   /* release: the caller's own inputs and those of clients gone; everyone's with all */
        Client *other = dial(), *left = dial();
        ask(other, "{\"id\":1,\"cmd\":\"press\",\"buttons\":\"X\",\"frames\":100000,\"wait\":false}\n", "1", line, sizeof line, 2000);
        ask(left, "{\"id\":1,\"cmd\":\"press\",\"buttons\":\"Y\",\"frames\":100000,\"wait\":false}\n", "1", line, sizeof line, 2000);
        hangup(left);   /* (its input stays: it asked for no wait) */
        say(other, "{\"id\":2,\"cmd\":\"press\",\"buttons\":\"ZR\",\"frames\":100000}\n");   /* (waited on) */
        wait_frames(5);
        ask(c, "{\"id\":1401,\"cmd\":\"release\"}\n", "1401", line, sizeof line, 2000);
        CHECK(strstr(line, "\"released\":1,\"all\":false"));   /* (the one left behind; not the other client's) */
        wait_frames(3);
        CHECK(seen_buttons[fake_frame() - 2] == ((1u << 2) | (1u << 9)));   /* (X and ZR still held, Y let go) */
        ask(c, "{\"id\":1402,\"cmd\":\"release\",\"all\":true}\n", "1402", line, sizeof line, 2000);
        CHECK(strstr(line, "\"released\":2,\"all\":true"));
        CHECK(hear(other, line, sizeof line, 2000) && strstr(line, "\"id\":2") && strstr(line, "\"error\":\"cancelled\""));
        wait_frames(3);
        CHECK(seen_buttons[fake_frame() - 2] == 0);
        hangup(other);
        puts("PASS: release: the caller's and abandoned inputs only; all: everyone's, a waited press told cancelled");
    }
#ifndef _WIN32
    {   /* a client that shuts its sending side after a request still gets the reply (printf ... | socat) */
        Client *half = dial();
        say(half, "{\"id\":1,\"cmd\":\"wait\",\"event\":\"present\",\"frames\":20}\n");
        CHECK(shutdown(half->fd, SHUT_WR) == 0);
        CHECK(hear(half, line, sizeof line, 3000) && strstr(line, "\"id\":1,\"ok\":true"));
        char rest[16];
        CHECK(wait_readable(half, 2000) > 0 && read_some(half, rest, sizeof rest) == 0);   /* (then closed) */
        hangup(half);
        puts("PASS: a half-closed client gets its reply, then the bridge closes it");
    }
#endif
    ask(c, "{\"id\":1403,\"cmd\":\"subscribe\",\"every\":1e18}\n", "1403", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));

    /* waits */
    ask(c, "{\"id\":11,\"cmd\":\"wait\",\"event\":\"present\",\"frames\":20}\n", "11", line, sizeof line, 3000);
    CHECK(strstr(line, "\"ok\":true") && num_after(line, "\"waited\":") >= 20);
    ask(c, "{\"id\":12,\"cmd\":\"wait\",\"event\":\"in_play\",\"timeout\":0.3}\n", "12", line, sizeof line, 3000);
    CHECK(strstr(line, "\"error\":\"timeout\"") && strstr(line, "\"state\":\"intro\""));
    say(c, "{\"id\":13,\"cmd\":\"wait\",\"event\":\"in_play\",\"timeout\":10}\n");
    draws_per_frame = 40;   /* a menu */
    ask(c, "{\"id\":14,\"cmd\":\"wait\",\"event\":\"state\",\"state\":\"menu\",\"timeout\":5}\n", "14", line, sizeof line, 6000);
    CHECK(strstr(line, "\"ok\":true"));
    draws_per_frame = 900;   /* play */
    CHECK(hear(c, line, sizeof line, 6000) && strstr(line, "\"id\":13") && strstr(line, "\"state\":\"play\""));
    say(c, "{\"id\":15,\"cmd\":\"wait\",\"event\":\"loading_start\",\"timeout\":5}\n");
    say(c, "{\"id\":16,\"cmd\":\"wait\",\"event\":\"loading_end\",\"timeout\":5}\n");
    sleep_ms(100);
    draws_per_frame = 5;   /* loading */
    CHECK(hear(c, line, sizeof line, 6000) && strstr(line, "\"id\":15") && strstr(line, "\"state\":\"loading\""));
    draws_per_frame = 1000;
    CHECK(hear(c, line, sizeof line, 6000) && strstr(line, "\"id\":16") && strstr(line, "\"state\":\"play\""));
    ask(c, "{\"id\":17,\"cmd\":\"wait\",\"event\":\"sunrise\"}\n", "17", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    puts("PASS: wait for frames, states, loading's start and end, with timeouts");

    /* shots */
    {
        char path[1100];
        ask(c, "{\"id\":18,\"cmd\":\"shot\"}\n", "18", line, sizeof line, 3000);
        CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"width\":640,\"height\":360"));   /* (the PNG's own size) */
        path_of(line, path, sizeof path);
#ifdef _WIN32
        CHECK(strstr(path, "\\shots\\shot_0001_f"));
#else
        CHECK(strstr(path, "/shots/shot_0001_f"));
#endif
        CHECK(file_exists(path));
        const long long target = fake_frame() + 30;
        char req[300];
        snprintf(req, sizeof req, "{\"id\":19,\"cmd\":\"shot\",\"path\":\"named.png\",\"after\":%lld}\n", target);
        ask(c, req, "19", line, sizeof line, 3000);
        CHECK(num_after(line, "\"present\":") > target);
        path_of(line, path, sizeof path);   /* (relative: the run folder's, the socket's own on Linux) */
        CHECK(file_exists(path) && strlen(path) > 9 && !strcmp(path + strlen(path) - 9, "named.png"));
#ifndef _WIN32
        snprintf(req, sizeof req, "%s/named.png", argv[1]);
        CHECK(!strcmp(path, req));
#endif
        ask(c, "{\"id\":20,\"cmd\":\"shot\",\"path\":\"/nonexistent-dir/x.png\"}\n", "20", line, sizeof line, 3000);
        CHECK(strstr(line, "\"error\":\"failed\""));
        /* (a staged shot: the client's name, in the game's stage folder, the socket's here with no game) */
        ask(c, "{\"id\":120,\"cmd\":\"shot\",\"stage\":\"shot-0123456789abcdef0123456789abcdef.png\"}\n", "120", line,
            sizeof line, 3000);
        path_of(line, path, sizeof path);
        CHECK(strstr(line, "\"ok\":true") && file_exists(path) && strstr(path, "shot-0123456789abcdef0123456789abcdef.png"));
        static const char *const bad[] = {"x.png", "shot-0123456789abcdef0123456789abcdeF.png", "shot-../../0123456789abcdef0123456.png",
                                          "shot-0123456789abcdef0123456789abcdef.png/x"};
        for (size_t i = 0; i < sizeof bad / sizeof *bad; i++) {
            snprintf(req, sizeof req, "{\"id\":121,\"cmd\":\"shot\",\"stage\":\"%s\"}\n", bad[i]);
            ask(c, req, "121", line, sizeof line, 3000);
            CHECK(strstr(line, "\"error\":\"bad_request\""));
        }
        puts("PASS: shots: the default folder, a relative path (the run folder), after a frame, an unwritable path, a staged name");
    }

    /* the game's settings (#2434 f: every mod's, the area mods' too, through its settings service) */
    ask(c, "{\"id\":21,\"cmd\":\"option_get\"}\n", "21", line, sizeof line, 2000);
    CHECK(strstr(line, "\"options\":[") && strstr(line, "\"key\":\"text_speed\"") && strstr(line, "\"key\":\"crt_filter\""));
    {
        const char *once = strstr(line, "\"key\":\"fps_counter\"");
        CHECK(once && !strstr(once + 1, "\"key\":\"fps_counter\""));
    }
    ask(c, "{\"id\":22,\"cmd\":\"option_set\",\"name\":\"Text speed\",\"value\":9}\n", "22", line, sizeof line, 2000);
    CHECK(strstr(line, "\"was\":0") && strstr(line, "\"value\":3") && strstr(line, "\"text\":\"g3\""));
    ask(c, "{\"id\":23,\"cmd\":\"option_set\",\"name\":\"fps-counter\",\"value\":true}\n", "23", line, sizeof line, 2000);
    CHECK(strstr(line, "\"value\":1") && game_settings[1].value == 1);
    ask(c, "{\"id\":24,\"cmd\":\"option_get\",\"name\":\"text_speed\"}\n", "24", line, sizeof line, 2000);
    CHECK(strstr(line, "\"option\":{\"key\":\"text_speed\"") && strstr(line, "\"value\":3"));
    ask(c, "{\"id\":25,\"cmd\":\"option_set\",\"name\":\"nope\",\"value\":1}\n", "25", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"not_found\""));
    ask(c, "{\"id\":27,\"cmd\":\"option_get\",\"name\":\"upscaling\"}\n", "27", line, sizeof line, 2000);
    CHECK(strstr(line, "\"restart\":true") && strstr(line, "\"fixed\":true"));
    ask(c, "{\"id\":28,\"cmd\":\"option_set\",\"name\":\"text_speed\",\"value\":1e300}\n", "28", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    ask(c, "{\"id\":30,\"cmd\":\"option_set\",\"name\":\"crt_filter\",\"value\":3}\n", "30", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"was\":0") && strstr(line, "\"value\":3") && strstr(line, "\"text\":\"g3\""));
    CHECK(game_settings[3].value == 3);
    ask(c, "{\"id\":31,\"cmd\":\"option_get\",\"name\":\"CRT filter\"}\n", "31", line, sizeof line, 2000);
    CHECK(strstr(line, "\"option\":{\"key\":\"crt_filter\"") && strstr(line, "\"value\":3"));
    puts("PASS: option_get and option_set by key or name, through the game's settings; a value out of range");

    {   /* saves: none before the game opens them; then the folder, newest slot first, caption.sav's fields when its
           layout is the game's */
        ask(c, "{\"id\":40,\"cmd\":\"saves\"}\n", "40", line, sizeof line, 2000);
        CHECK(strstr(line, "\"error\":\"unavailable\""));
#ifdef _WIN32
        const char sep = '\\';
#else
        const char sep = '/';
#endif
        char p[1300];
        snprintf(save_root, sizeof save_root, "%s%csave_user", argv[1], sep);
        make_dir(save_root);
        snprintf(p, sizeof p, "%s%caccount.sav", save_root, sep), write_file(p, "acct", 4);
        snprintf(p, sizeof p, "%s%cslot_00", save_root, sep), make_dir(p);
        snprintf(p, sizeof p, "%s%cslot_00%cprogress.sav", save_root, sep, sep), write_file(p, "old progress", 12);
        sleep_ms(1100);   /* (modification times in whole seconds) */
        snprintf(p, sizeof p, "%s%cslot_03", save_root, sep), make_dir(p);
        static unsigned char cap[1500];
        memset(cap, 0, sizeof cap);
        memcpy(cap, "\x04\x03\x02\x01", 4);
        memcpy(cap + 684, "ForestFolkForest", 12);
        memcpy(cap + 748, "ForestFolkForest/ForestFolkForest_Child", 31);
        cap[1392] = 100;   /* (the JPEG's length, little-endian) */
        cap[1396] = 0xff, cap[1397] = 0xd8;
        snprintf(p, sizeof p, "%s%cslot_03%ccaption.sav", save_root, sep, sep), write_file(p, cap, sizeof cap);
        snprintf(p, sizeof p, "%s%cslot_03%cprogress.sav", save_root, sep, sep), write_file(p, "new", 3);
        ask(c, "{\"id\":41,\"cmd\":\"saves\"}\n", "41", line, sizeof line, 2000);
        CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"account\":true") && strstr(line, "\"option\":false"));
        const char *s03 = strstr(line, "\"slot\":\"03\""), *s00 = strstr(line, "\"slot\":\"00\"");
        CHECK(s03 && s00 && s03 < s00);   /* (newest first) */
        CHECK(strstr(s03, "\"newest\":true") && strstr(s00, "\"newest\":false"));
        CHECK(strstr(s03, "\"name\":\"caption.sav\",\"size\":1500"));
        CHECK(strstr(s03, "\"caption\":{\"scene\":\"ForestFolkForest\",\"map\":\"ForestFolkForest/ForestFolkForest_Child\","
                          "\"thumbnail\":{\"format\":\"jpeg\",\"offset\":1396,\"size\":100}}"));
        CHECK(!strstr(s00, "\"caption\""));   /* (no caption.sav: no fields) */
        CHECK(strstr(s00, "\"name\":\"progress.sav\",\"size\":12"));
        puts("PASS: saves: unavailable before the game opens them, then the folder, newest slot first, caption fields");
    }

    ask(c, "{\"id\":26,\"cmd\":\"mem_read\",\"addr\":0,\"size\":4}\n", "26", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"forbidden\""));   /* (this run has no HOS_CONTROL_MEM) */
    ask(c, "{\"id\":261,\"cmd\":\"symbols\"}\n", "261", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"unavailable\""));
    puts("PASS: memory off without HOS_CONTROL_MEM; symbols not served");

    /* trace and watch (docs/dev/reference/reverse-engineering.md) */
    ask(c, "{\"id\":270,\"cmd\":\"trace\",\"action\":\"start\"}\n", "270", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"units\":3") && !strcmp(re_last, "trace start"));
    ask(c, "{\"id\":271,\"cmd\":\"trace\",\"action\":\"stop\",\"name\":\"../up\"}\n", "271", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));   /* (no folder in a name) */
    ask(c, "{\"id\":272,\"cmd\":\"trace\",\"action\":\"stop\"}\n", "272", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));   /* (a stop names its window) */
    ask(c, "{\"id\":273,\"cmd\":\"trace\",\"action\":\"stop\",\"name\":\"roll_a\"}\n", "273", line, sizeof line, 2000);
    CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"game_path\":") && strstr(line, "re-roll_a.trace") &&
          strstr(re_last, "re-roll_a.trace"));
    ask(c, "{\"id\":274,\"cmd\":\"trace\",\"action\":\"pause\"}\n", "274", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"bad_request\""));
    ask(c, "{\"id\":275,\"cmd\":\"watch\",\"addr\":4096,\"size\":4}\n", "275", line, sizeof line, 2000);
    CHECK(strstr(line, "\"error\":\"forbidden\""));   /* (what wrote guest memory, with which values: a read of it) */
    puts("PASS: trace: a window started and ended, its file staged by name; watch: forbidden without guest memory");

    /* subscribe: presents, state changes, log lines with a filter */
    {
        Client *sub = dial();
        ask(sub, "{\"id\":\"s\",\"cmd\":\"subscribe\",\"events\":[\"present\",\"state\",\"log\"],\"every\":10,\"log\":\"needle\"}\n",
            "\"s\"", line, sizeof line, 2000);
        CHECK(strstr(line, "\"events\":[\"present\",\"state\",\"log\"]"));
        int presents = 0, logs = 0, states = 0;
        game.log("a haystack line");
        game.log("a needle line");
        draws_per_frame = 30;
        for (int i = 0; i < 400 && (presents < 3 || !logs || !states); i++) {
            if (!hear(sub, line, sizeof line, 50)) continue;
            CHECK(strstr(line, "\"sub\":\"s\""));
            presents += strstr(line, "\"event\":\"present\"") != NULL;
            if (strstr(line, "\"event\":\"log\"")) {
                CHECK(strstr(line, "needle") && !strstr(line, "haystack"));
                logs++;
            }
            states += strstr(line, "\"event\":\"state\"") && strstr(line, "\"state\":\"menu\"");
        }
        CHECK(presents >= 3 && logs == 1 && states >= 1);
        ask(sub, "{\"id\":\"u\",\"cmd\":\"unsubscribe\"}\n", "\"u\"", line, sizeof line, 2000);
        hangup(sub);
        puts("PASS: subscribe: presents, state changes, filtered log lines; unsubscribe");
    }

    /* (the game) the map and the teleport */
    {
        ask(c, "{\"id\":70,\"cmd\":\"status\"}\n", "70", line, sizeof line, 2000);
        CHECK(strstr(line, "\"map\":null") && strstr(line, "\"game\":null"));
        ask(c, "{\"id\":71,\"cmd\":\"teleport\"}\n", "71", line, sizeof line, 2000);
        CHECK(strstr(line, "\"destinations\":[{\"index\":0,\"child\":\"ForestFolkForest_Child\"") &&
              strstr(line, "{\"index\":2,\"child\":null,\"adult\":\"DesertClanFortress_Adult\"}]"));
        ask(c, "{\"id\":72,\"cmd\":\"teleport\",\"to\":9}\n", "72", line, sizeof line, 2000);
        CHECK(strstr(line, "\"error\":\"not_found\""));
        ask(c, "{\"id\":73,\"cmd\":\"teleport\",\"to\":\"nowhere\"}\n", "73", line, sizeof line, 2000);
        CHECK(strstr(line, "\"error\":\"not_found\""));
        Client *sub = dial();
        ask(sub, "{\"id\":\"m\",\"cmd\":\"subscribe\",\"events\":[\"map\"]}\n", "\"m\"", line, sizeof line, 2000);
        CHECK(strstr(line, "\"events\":[\"map\"]"));
        /* (wait map's name in any case, as teleport takes it) */
        say(c, "{\"id\":74,\"cmd\":\"wait\",\"event\":\"map\",\"map\":\"overworldfield_child\",\"timeout\":5}\n");
        say(c, "{\"id\":75,\"cmd\":\"teleport\",\"to\":\"overworldfield_adult\"}\n");
        static char r74[8192], r75[8192];
        hear_two(c, "74", r74, "75", r75, sizeof r74, 5000);
        CHECK(strstr(r75, "\"ok\":true") && strstr(r75, "\"teleport\":1") && strstr(r75, "\"child\":\"OverworldField_Child\"") &&
              strstr(r75, "\"sent\":true,\"map\":\"OverworldField_Child\",\"accepted\":true"));
        CHECK(strstr(r74, "\"ok\":true") && strstr(r74, "\"map\":\"OverworldField_Child\""));
        CHECK(hear(sub, line, sizeof line, 2000) && strstr(line, "\"event\":\"map\"") &&
              strstr(line, "\"map\":\"OverworldField_Child\",\"from\":null"));
        say(c, "{\"id\":76,\"cmd\":\"wait\",\"event\":\"map\",\"timeout\":5}\n");   /* (any other map) */
        say(c, "{\"id\":77,\"cmd\":\"teleport\",\"to\":0}\n");
        hear_two(c, "76", r74, "77", r75, sizeof r74, 5000);
        CHECK(strstr(r74, "\"ok\":true") && strstr(r74, "\"map\":\"ForestFolkForest_Child\""));
        CHECK(strstr(r75, "\"sent\":true"));
        CHECK(hear(sub, line, sizeof line, 2000) && strstr(line, "\"from\":\"OverworldField_Child\""));
        /* refused by the game (no child map there): said, with the game's reason, not left to a wait map's timeout */
        ask(c, "{\"id\":771,\"cmd\":\"teleport\",\"to\":2}\n", "771", line, sizeof line, 3000);
        CHECK(strstr(line, "\"error\":\"refused\"") && strstr(line, "no map for the child"));
        /* not taken (not in play): a timeout that says so, and the ask is withdrawn */
        teleport_held = 1;
        ask(c, "{\"id\":772,\"cmd\":\"teleport\",\"to\":1,\"timeout\":0.2}\n", "772", line, sizeof line, 3000);
        CHECK(strstr(line, "\"error\":\"timeout\"") && strstr(line, "in play"));
        CHECK(__atomic_load_n(&teleport_asked, __ATOMIC_RELAXED) == -1);
        /* a later teleport replaces one not taken yet; without waiting, the reply is at once */
        say(c, "{\"id\":773,\"cmd\":\"teleport\",\"to\":1}\n");
        sleep_ms(30);
        ask(c, "{\"id\":774,\"cmd\":\"teleport\",\"to\":0,\"wait\":false}\n", "774", line, sizeof line, 3000);
        CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"sent\":null"));
        CHECK(hear(c, line, sizeof line, 3000) && strstr(line, "\"id\":773") && strstr(line, "\"error\":\"cancelled\""));
        teleport_held = 0;
        wait_frames(5);
        ask(c, "{\"id\":78,\"cmd\":\"status\"}\n", "78", line, sizeof line, 2000);
        CHECK(strstr(line, "\"map\":\"ForestFolkForest_Child\"") &&
              strstr(line, "\"game\":{\"t\":5.0,\"frame\":") &&
              strstr(line, "\"pos\":[-20.1,0,6.8],\"facing\":108.6,\"camera\":45.0") &&
              strstr(line, "\"event\":false,\"loading\":true,\"age\":\"child\"") &&
              strstr(line, "\"life\":12,\"max_life\":16,\"rupees\":7,\"prompt\":\"Open\",\"music\":\"TestMusic\"}"));
        /* the age switch: none is the other age, and the reply has it and the map it reloads; to the age Hero has already:
           said, nothing done; anything but child or adult: a bad request */
        ask(c, "{\"id\":79,\"cmd\":\"age\",\"to\":\"teen\"}\n", "79", line, sizeof line, 2000);
        CHECK(strstr(line, "\"error\":\"bad_request\""));
        ask(c, "{\"id\":791,\"cmd\":\"age\",\"to\":\"child\"}\n", "791", line, sizeof line, 2000);
        CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"age\":\"child\",\"sent\":false"));
        ask(c, "{\"id\":792,\"cmd\":\"age\"}\n", "792", line, sizeof line, 3000);
        CHECK(strstr(line, "\"ok\":true") &&
              strstr(line, "\"age\":\"adult\",\"sent\":true,\"map\":\"ForestFolkForest_Adult\",\"accepted\":true"));
        status_until(c, "793", "\"age\":\"adult\"", NULL, line, sizeof line, 2000);
        CHECK(strstr(line, "\"age\":\"adult\""));
        /* the bridge's sample of the age old (it says the child, Hero is the adult): the game checks the age asked for when
           it takes it, so "adult" does not flip the adult into the child, and none (the other age by the sample: the
           adult) neither; both say the adult already */
        stale_age = 1;
        ask(c, "{\"id\":7931,\"cmd\":\"age\",\"to\":\"adult\"}\n", "7931", line, sizeof line, 3000);
        CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"age\":\"adult\",\"sent\":false"));
        CHECK(__atomic_load_n(&fake_child, __ATOMIC_RELAXED) == 0);
        ask(c, "{\"id\":7932,\"cmd\":\"age\"}\n", "7932", line, sizeof line, 3000);
        CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"age\":\"adult\",\"sent\":false"));
        CHECK(__atomic_load_n(&fake_child, __ATOMIC_RELAXED) == 0);
        stale_age = 0;
        /* not taken (not in play): a timeout that names the age switch, and the ask is withdrawn; one not taken yet is
           replaced by a later teleport, as a teleport is */
        teleport_held = 1;
        ask(c, "{\"id\":794,\"cmd\":\"age\",\"to\":\"child\",\"timeout\":0.2}\n", "794", line, sizeof line, 3000);
        CHECK(strstr(line, "\"error\":\"timeout\"") && strstr(line, "age switch"));
        CHECK(__atomic_load_n(&teleport_asked, __ATOMIC_RELAXED) == -1);
        say(c, "{\"id\":795,\"cmd\":\"age\"}\n");
        sleep_ms(30);
        ask(c, "{\"id\":796,\"cmd\":\"teleport\",\"to\":0,\"wait\":false}\n", "796", line, sizeof line, 3000);
        CHECK(hear(c, line, sizeof line, 3000) && strstr(line, "\"id\":795") && strstr(line, "\"error\":\"cancelled\""));
        teleport_held = 0;
        wait_frames(5);
        /* without waiting, the reply is at once; the switch back to the child then happens at the next update */
        ask(c, "{\"id\":797,\"cmd\":\"age\",\"to\":\"child\",\"wait\":false}\n", "797", line, sizeof line, 2000);
        CHECK(strstr(line, "\"ok\":true") && strstr(line, "\"age\":\"child\",\"sent\":null"));
        status_until(c, "798", "\"age\":\"child\"", "\"map\":\"ForestFolkForest_Child\"", line, sizeof line, 2000);
        CHECK(strstr(line, "\"map\":\"ForestFolkForest_Child\"") && strstr(line, "\"age\":\"child\""));
        hangup(sub);
        puts("PASS: (the game) the map in status, events and waits; the teleport by index or map, and its list; the age switch");
    }

    /* a client gone in the middle of a press: its input is let go */
    {
        Client *gone = dial();
        say(gone, "{\"id\":1,\"cmd\":\"press\",\"buttons\":\"Y\",\"frames\":100000}\n");
        wait_frames(10);
        CHECK(seen_buttons[fake_frame() - 2] == 1 << 3);
        hangup(gone);
        wait_frames(20);
        CHECK(seen_buttons[fake_frame() - 2] == 0);
        ask(c, "{\"id\":27,\"cmd\":\"status\"}\n", "27", line, sizeof line, 2000);
        CHECK(strstr(line, "\"queued\":0"));
        puts("PASS: a client that disconnects mid-press: the press is let go, the bridge goes on");
    }

    /* a client that sends half a request and goes; too many clients */
    {
        Client *half = dial();
        say(half, "{\"id\":1,\"cmd\":\"sta");
        hangup(half);
        sleep_ms(50);
        Client *many[12];
        int refused = 0;
        for (int i = 0; i < 12; i++) many[i] = dial();
        for (int i = 0; i < 12; i++) {
            char got[512] = "";
            if (wait_readable(many[i], 300) > 0) {
                const long r = read_some(many[i], got, sizeof got - 1);
                if (r > 0) got[r] = 0;
            }
            refused += strstr(got, "too many clients") != NULL;
        }
        CHECK(refused >= 4);
        for (int i = 0; i < 12; i++) hangup(many[i]);
        sleep_ms(50);
        ask(c, "{\"id\":28,\"cmd\":\"status\"}\n", "28", line, sizeof line, 2000);
        CHECK(strstr(line, "\"ok\":true"));
        puts("PASS: a half request then a disconnect, and too many clients: the bridge goes on");
    }
    /* the game never waits for a silent client: one that reads nothing while presents stream to it */
    {
        Client *deaf = dial();
        say(deaf, "{\"id\":1,\"cmd\":\"subscribe\",\"every\":1,\"events\":[\"present\"]}\n");
        const int64_t f0 = fake_frame();
        wait_frames(300);
        CHECK(fake_frame() - f0 >= 300);
        hangup(deaf);
        puts("PASS: a client that never reads does not hold the game");
    }
    paused = 1;
    return 0;
}
