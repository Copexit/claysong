/* (claysong, Linux) The process sandbox (docs/dev/reference/sandbox.md): the builder confines the game, the game adds its
   seccomp filter.

   The builder (builder/crates/build-core/src/sandbox_linux.rs, the rules of host/sandbox_plan.h ported) applies Landlock
   and no_new_privs between its fork and the game's exec, and below Landlock ABI 9 first makes the private folders there (a
   user and mount namespace of the game's own whose /run, /tmp and $XDG_RUNTIME_DIR hold only what the rules name:
   builder/crates/build-core/src/private_folders.rs). It asks the builder for what they keep from it (CLAYSONG_PADS_FD,
   CLAYSONG_BUS_DIR) and tells the game the ABI and what became of the private folders in its channel's hello
   (game_builder_said: "landlock", "private"). The game takes neither word alone: it checks with the kernel that it is
   under Landlock (the root folder refused) and that the private folders hold (/proc/self/mountinfo), then routes mods' network to the builder, puts the session bus through its filter, and
   applies the seccomp filter that leaves it no network socket (Landlock has TCP from ABI 4 and nothing for UDP). The game
   never confines its own files any more: when the builder did not, they stay open, the log says so, and a player's script
   mod is held.

   When: every run of the game, by default (host/sandbox_plan.h sbx_mode_of): HOS_SANDBOX=0 turns it off, strict refuses to
   start unconfined. HOS_SANDBOX comes from the real environment only: the builder never takes it from a file of
   switches (build_core::game_env). What it did decides whether a player's script mod may start (game/game.h game_set_confined: files and
   the network both confined, and the local services out of reach: ABI 9, or the private folders).

   hos_sandbox_start runs in main() before SDL, the sound or Vulkan start a thread (the builder's channel's reader has
   started: its hello said the ABI); seccomp's TSYNC covers every thread. What it did is kept and logged once the log is open (hos_sandbox_log).

   tests/test_sandbox_linux.py builds this file with HOS_SANDBOX_TEST: the system calls go to the test's stand-ins. */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "sandbox.h"
#ifdef __linux__
#include "hos_paths.h"   /* (hos_game_path_a: the game folder as everything else finds it; windows.h from host/posix) */
#include "sandbox_plan.h"
#include "../game/game.h"   /* (game_builder_net_*: mods' network is the builder's) */
#if defined(__has_include)
#if __has_include("net_engine.h")
#include "net_engine.h"
#define HOS_HAS_NET_ENGINE 1
#endif
#endif
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>

#ifndef SYS_landlock_create_ruleset
#define SYS_landlock_create_ruleset 444
#endif
#ifndef SYS_seccomp
#if defined(__x86_64__)
#define SYS_seccomp 317
#elif defined(__aarch64__)
#define SYS_seccomp 277
#endif
#endif
#define LL_CREATE_RULESET_VERSION 1u
#define SECCOMP_SET_MODE_FILTER_ 1u
#define SECCOMP_FILTER_FLAG_TSYNC_ 1u
/* (no Spectre v4 mitigation forced on the game's threads by the filter: older kernels' seccomp turned on SSBD for every
   filtered thread, a cost on every thread with nothing to protect here) */
#define SECCOMP_FILTER_FLAG_SPEC_ALLOW_ 4u
#if defined(__x86_64__)
#define SBX_ARCH_NATIVE SBX_ARCH_X86_64
#elif defined(__aarch64__)
#define SBX_ARCH_NATIVE SBX_ARCH_AARCH64
#else
#define SBX_ARCH_NATIVE 0u
#endif

#ifdef HOS_SANDBOX_TEST   /* (tests/test_sandbox_linux.py: the kernel's calls are the test's) */
long sbx_test_syscall(long nr, ...);
int sbx_test_prctl(int op, unsigned long arg);
int sbx_test_socket(int domain, int type, int protocol);
int sbx_test_open(const char *path, int flags);
const char *sbx_test_proc(const char *path);   /* (/proc/self/mountinfo and /proc/sys's files: the test's own) */
#define SBX_SYSCALL sbx_test_syscall
#define SBX_PRCTL(op, arg) sbx_test_prctl(op, arg)
#define SBX_SOCKET sbx_test_socket
#define SBX_OPEN sbx_test_open
#define SBX_PROCFILE(path) sbx_test_proc(path)
#else
#define SBX_SYSCALL syscall
#define SBX_PRCTL(op, arg) prctl(op, arg, 0, 0, 0)
#define SBX_SOCKET socket
#define SBX_OPEN open
#define SBX_PROCFILE(path) (path)
#endif

struct sbx_fprog { unsigned short len; SbxBpf *filter; };

static char said[32 << 10];
static size_t said_n;
static int confined, network_closed, lets_scripts;
static SbxPrivate priv;          /* what became of the private folders (below ABI 9) */
static char held_why[2048];      /* why a player's script mod is held, "" when it is not: hos_sandbox_held_why */

static void say(const char *fmt, ...) {
    if (said_n >= sizeof said - 2) return;
    va_list ap;
    va_start(ap, fmt);
    const int n = vsnprintf(said + said_n, sizeof said - said_n - 1, fmt, ap);
    va_end(ap);
    if (n < 0) return;
    said_n += (size_t)n < sizeof said - said_n - 1 ? (size_t)n : sizeof said - said_n - 2;
    said[said_n++] = '\n';
    said[said_n] = 0;
}

int hos_sandbox_confined(void) { return confined; }
int hos_sandbox_lets_scripts(void) { return lets_scripts; }
const char *hos_sandbox_held_why(void) { return lets_scripts ? "" : held_why; }
const char *hos_sandbox_note(void) {
    return lets_scripts ? "" : "Sandbox: not confined whole on this system, and a player's script mods are held (the log's "
                               "sandbox lines say why; HOS_SANDBOX=0 turns the sandbox off)";
}
#ifdef HOS_SANDBOX_TEST
const char *hos_sandbox_said(void) { return said; }
#endif

void hos_sandbox_log(void) {
    void hos_log(const char *fmt, ...);
    for (char *line = said; *line;) {
        char *end = strchr(line, '\n');
        if (end) *end = 0;
        if (*line) hos_log("%s", line);
        if (!end) break;
        *end = '\n';
        line = end + 1;
    }
}

/* ---- the folders, as the game will find them ---- */
static char pool[8][PATH_MAX];
static int pooled;
static const char *keep(const char *fmt, ...) {
    if (pooled >= (int)(sizeof pool / sizeof *pool)) return NULL;
    va_list ap;
    va_start(ap, fmt);
    const int n = vsnprintf(pool[pooled], PATH_MAX, fmt, ap);
    va_end(ap);
    return n > 0 && n < PATH_MAX ? pool[pooled++] : NULL;
}
static const char *env(const char *name) {
    const char *v = getenv(name);
    return v && *v ? v : NULL;
}
static int is_dir(const char *p) {
    struct stat st;
    return p && stat(p, &st) == 0 && S_ISDIR(st.st_mode);
}
static char *read_small(const char *path, size_t cap, size_t *len) {
    FILE *f = fopen(path, "rb");
    if (!f) return NULL;
    char *t = (char *)malloc(cap + 1);
    size_t n = t ? fread(t, 1, cap + 1, f) : 0;
    fclose(f);
    if (!t || n > cap) return free(t), NULL;
    t[n] = 0;
    if (len) *len = n;
    return t;
}
static int task_count(void) {
    DIR *d = opendir("/proc/self/task");
    int n = 0;
    if (!d) return -1;
    for (struct dirent *e; (e = readdir(d));) n += e->d_name[0] != '.';
    closedir(d);
    return n;
}

/* why a player's script mod is held, into held_why and the log: files or the network not confined, else the private
   folders not in place below ABI 9 (sbx_lets_scripts, sbx_private_why) */
static void say_scripts_held(int fs, int net, int abi) {
    if (!fs || !net)
        snprintf(held_why, sizeof held_why, "a player's script mod is held (the game plays without it): it runs only with files "
                 "and the network both confined, and %s (the log's sandbox lines say why)",
                 !fs && !net ? "neither is" : !fs ? "files are not" : "the network is not");
    else sbx_private_why(&priv, abi, held_why, sizeof held_why);
    say("sandbox: %s", held_why);
}

static int read_sysctl(const char *name, long *v) {   /* (a /proc/sys file's number) */
    char path[128], text[32];
    snprintf(path, sizeof path, "/proc/sys/%s", name);
    FILE *f = fopen(SBX_PROCFILE(path), "r");
    if (!f) return 0;
    const int ok = fgets(text, sizeof text, f) != NULL;
    fclose(f);
    char *end;
    *v = ok ? strtol(text, &end, 10) : 0;
    return ok && end != text;
}
/* whether every hidden folder there has the private folders' tmpfs on top (a restart: the run before made them) */
static int private_already(const char *const *hidden, int nh) {
    size_t n = 0;
    char *text = read_small(SBX_PROCFILE("/proc/self/mountinfo"), 4u << 20, &n);
    if (!text) return 0;
    int all = 1, any = 0;
    for (int h = 0; h < nh; h++)
        if (is_dir(hidden[h])) any = 1, all &= sbx_mountinfo_private(text, hidden[h]);
    free(text);
    return any && all;
}

/* (deny_truncate: Landlock below ABI 3, sbx_truncate_nr; deny_netlink: the builder confined the game and reads its pads) */
static int apply_seccomp(int threads, int deny_truncate, int deny_netlink) {
#if defined(TRACY_ENABLE)
    (void)threads, (void)deny_truncate, (void)deny_netlink;
    say("sandbox: the network stays open: a CLAYSONG_TRACY build talks to the profiler over TCP");
    return 0;
#else
    SbxBpf prog[64];
    const int n = SBX_ARCH_NATIVE ? sbx_seccomp_build_for(SBX_ARCH_NATIVE, prog, 64, deny_truncate, deny_netlink) : 0;
#ifdef SYS_seccomp
    if (n) {
        struct sbx_fprog f = {(unsigned short)n, prog};
        SBX_PRCTL(PR_SET_NO_NEW_PRIVS, 1);
        unsigned spec = SECCOMP_FILTER_FLAG_SPEC_ALLOW_;
        long r = SBX_SYSCALL(SYS_seccomp, SECCOMP_SET_MODE_FILTER_, SECCOMP_FILTER_FLAG_TSYNC_ | spec, &f);
        if (r < 0 && errno == EINVAL) { /* (a kernel before 4.17 knows no SPEC_ALLOW) */
            spec = 0;
            r = SBX_SYSCALL(SYS_seccomp, SECCOMP_SET_MODE_FILTER_, SECCOMP_FILTER_FLAG_TSYNC_, &f);
        }
        int every = 1;
        if (r != 0) {
            /* (TSYNC refused: a positive answer is a thread it could not sync, -1 the filter itself. With no other thread the
               calling one is all there is) */
            say("sandbox: seccomp's TSYNC was refused (%s): %s", r > 0 ? "a thread could not take it" : strerror(errno),
                threads <= 1 ? "this thread alone, the only one" : "the threads already running stay outside");
            r = SBX_SYSCALL(SYS_seccomp, SECCOMP_SET_MODE_FILTER_, spec, &f);
            every = 0;
        }
        if (r == 0) {
            char allowed[128] = "", refused[256] = "";
            for (int i = 0; i < SBX_FAMILIES; i++) {
                char *to = sbx_family_allowed(i, deny_netlink) ? allowed : refused;
                const size_t cap = sbx_family_allowed(i, deny_netlink) ? sizeof allowed : sizeof refused;
                snprintf(to + strlen(to), cap - strlen(to), "%s%s", *to ? ", " : "", sbx_families[i].name);
            }
            say("sandbox: the network closed (seccomp, %s): sockets %s only; %s and every other family refused, and io_uring; "
                "no namespaces (clone and unshare's flags, setns, clone3), userfaultfd, keyrings, perf_event_open or bpf",
                every ? "every thread" : "this thread and those it starts", allowed, refused);
            return 1;
        }
        say("sandbox: the seccomp filter was refused (%s): the network stays open", strerror(errno));
        return 0;
    }
#endif
    (void)threads;
    say("sandbox: no seccomp filter for this architecture: the network stays open");
    return 0;
#endif
}

/* Whether this process is under a Landlock domain already, as the kernel says: the root folder, which no rule of the plan
   lists, is refused (EACCES). The builder's word (hello's "landlock") is never taken alone */
static int confined_by_builder(void) {
    const int fd = SBX_OPEN("/", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (fd >= 0) return close(fd), 0;
    return errno == EACCES;
}

/* What became of the private folders: in place when the kernel shows their tmpfs on every hidden folder, else the
   builder's reason (hello's "private", for the held reason alone), into priv */
static void private_status(int abi) {
    memset(&priv, 0, sizeof priv);
    long v;
    priv.apparmor_restrict = read_sysctl("kernel/apparmor_restrict_unprivileged_userns", &v) ? (int)v : -1;
    priv.userns_clone = read_sysctl("kernel/unprivileged_userns_clone", &v) ? (int)v : -1;
    priv.max_userns = read_sysctl("user/max_user_namespaces", &v) ? v : -1;
    priv.flatpak = access("/.flatpak-info", F_OK) == 0;
    priv.exe = keep("%s", "the game (longshot-game)");
    priv.step = "";
    if (abi < 1 || abi >= SBX_ABI_SCRIPTS) {
        priv.status = SBX_PRIVATE_NOT_NEEDED;
        return;
    }
    const char *hidden[SBX_HIDDEN_MAX];
    const int nh = sbx_hidden_dirs(env("XDG_RUNTIME_DIR"), hidden);
    if (private_already(hidden, nh)) {
        priv.status = SBX_PRIVATE_OK;
        return;
    }
    int status = SBX_PRIVATE_STEP, err = 0;
    char told[64];
    if (game_builder_said("private", told, sizeof told) <= 0 || sscanf(told, "%d %d", &status, &err) < 1 ||
        status == SBX_PRIVATE_OK || status == SBX_PRIVATE_NOT_NEEDED)
        status = SBX_PRIVATE_STEP, err = 0;   /* (said in place, or not told, and the kernel shows none) */
    priv.status = status, priv.err = err;
    priv.step = status == SBX_PRIVATE_STEP ? "the builder's (its log says which)" : "";
}

/* Left to the game, whether or not the builder confined its files (fs: the kernel says it did, at Landlock ABI abi):
   mods' network routed to the builder, the session bus's address unset behind the private folders, and the seccomp filter
   (a restart keeps the one the run before added, so a network socket refused already means it is in place) */
static int builder_confined(int mode, int abi, const char *game, int fs) {
    (void)game;
#ifdef HOS_HAS_NET_ENGINE
    /* (a run the sandbox set out to confine: mods' network is the builder's or none, never an engine of the game's; the
       channel opens with the game, game_init) */
    bnet_use_builder(game_builder_net_running, game_builder_net_channel);
#endif
    if (fs) say("sandbox: files and folders confined by the builder (Landlock ABI %d)", abi);
    else say("sandbox: files and folders not confined: the builder did not confine the game (its log says why)");
    say("sandbox: mods' network and local IPC, links, logs, downloads and performance summaries go through the builder");
    private_status(fs ? abi : 0);
    const int hidden = priv.status == SBX_PRIVATE_OK;
    if (hidden) say("sandbox: the private folders hold (made by the builder): the session bus and the user's other local "
                    "services are out of reach");
    if (hidden && env("DBUS_SESSION_BUS_ADDRESS")) {   /* (it names a socket hidden now) */
        unsetenv("DBUS_SESSION_BUS_ADDRESS");
        say("sandbox: no session bus (DBUS_SESSION_BUS_ADDRESS unset): the builder holds the screen saver off and tells GameMode "
            "for the game");
    }
    const int s = SBX_SOCKET(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (s >= 0) close(s);
    const int net = s < 0 ? 1 : apply_seccomp(task_count(), fs && abi < 3, fs);
    if (s < 0) say("sandbox: the network closed already (the run before this restart)");
    confined = fs, network_closed = net, lets_scripts = sbx_lets_scripts(fs, net, abi, hidden);
    if (mode == SBX_MODE_STRICT && (!fs || !net)) {
        fprintf(stderr, "%s", said);
        fprintf(stderr, "sandbox: HOS_SANDBOX=strict and the game could not be confined whole: it does not start\n");
        return -1;
    }
    const SbxAbiPlan p = sbx_abi_plan_for(fs ? abi : 0, hidden);
    for (int i = 0; sbx_abi_open(&p, i); i++) say("sandbox: stays open on this kernel: %s", sbx_abi_open(&p, i));
    say("sandbox: %s (HOS_SANDBOX=0 turns it off, for debugging; docs/dev/reference/sandbox.md)",
        fs && net ? "confined" : fs ? "files confined, the network open" : net ? "the network closed, files open" : "not confined");
    if (!lets_scripts) say_scripts_held(fs, net, abi);
    return 0;
}

// doc: docs/dev/reference/sandbox.md#what-is-confined
// doc: docs/dev/reference/sandbox.md#what-is-confined
int hos_sandbox_start(int argc, char **argv) {
    (void)argc, (void)argv;
    const char *value = getenv("HOS_SANDBOX");
    const int mode = sbx_mode_of(value);
    char game[PATH_MAX];
    DWORD g = hos_game_path_a(game, sizeof game);
    while (g && game[g - 1] != '/') g--;
    if (g > 1) game[g - 1] = 0;
    else snprintf(game, sizeof game, ".");

    if (!sbx_should_confine(mode)) {
        say("sandbox: off (HOS_SANDBOX=%s): the game runs with everything its user can do, and so do a player's script mods",
            value);
        return 0;
    }
    const int abi_raw = (int)SBX_SYSCALL(SYS_landlock_create_ruleset, NULL, (size_t)0, LL_CREATE_RULESET_VERSION);
    const int abi_err = errno;   /* (ENOSYS: not built in; EOPNOTSUPP: built in, turned off at boot) */
    const SbxAbiPlan plan = sbx_abi_plan(abi_raw > 0 ? abi_raw : 0);
    if (mode == SBX_MODE_STRICT && plan.abi < 1) {
        fprintf(stderr, "sandbox: HOS_SANDBOX=strict and this kernel has no Landlock (%s): the game does not start unconfined\n",
                abi_raw < 0 ? strerror(abi_err) : "ABI 0");
        return -1;
    }
    say("sandbox: confining the game (%s)", sbx_mode_name(mode));
    if (plan.abi < 1)
        say("sandbox: no Landlock in this kernel (%s): files and folders are not confined", abi_raw < 0 ? strerror(abi_err) : "ABI 0");
    /* (the builder's word taken only with the kernel's: build_core::sandbox_linux confined the game between its fork and
       the exec) */
    char by[16];
    const int told = game_builder_said("landlock", by, sizeof by) > 0 && atoi(by) > 0;
    const int fs = plan.abi >= 1 && told && confined_by_builder();
    if (told && !fs) say("sandbox: the builder said it confined the game, but the kernel lets it list /");
    return builder_confined(mode, plan.abi, game, fs);
}
#else
typedef int sandbox_linux_unused;   /* (Windows: host/sandbox_windows.c) */
#endif
