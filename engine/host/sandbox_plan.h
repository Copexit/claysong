/* (claysong) The process sandbox's decisions, as plain C with no system call (host/sandbox_linux.c applies them; docs/dev/reference/sandbox.md
   says what they mean for a player): what the game reads itself: HOS_SANDBOX's mode, what a Landlock ABI restricts, whether a
   player's script may start (and why not), and the seccomp filter that takes the network from it. The Landlock rules and the
   private folders are the builder's (build_core::sandbox_linux, build_core::private_folders). tests/test_sandbox_linux.py
   builds this header alone, with every ABI number, and runs the filter it makes through an interpreter of its own.

   The Landlock ABIs (the kernel's Documentation/userspace-api/landlock.rst):
     1 (5.13) files and folders            2 (5.19) REFER: a rename or symlink between folders
     3 (6.2)  TRUNCATE                      4 (6.7)  TCP bind and connect
     5 (6.10) IOCTL_DEV: ioctls on devices  6 (6.12) scopes: abstract UNIX sockets and signals
     7 (6.15) logging flags                  8 (7.0)  RESTRICT_SELF_TSYNC: every thread at once
     9 (7.1)  RESOLVE_UNIX: pathname UNIX sockets
   The constants are spelled here rather than taken from <linux/landlock.h>: a build machine's headers may be older than the
   kernel the game runs on, and the ABI number decides at run time what is asked for. */
#pragma once

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

/* ---- Landlock's rights ---- */
#define SBX_FS_EXECUTE (1ull << 0)
#define SBX_FS_WRITE_FILE (1ull << 1)
#define SBX_FS_READ_FILE (1ull << 2)
#define SBX_FS_READ_DIR (1ull << 3)
#define SBX_FS_REMOVE_DIR (1ull << 4)
#define SBX_FS_REMOVE_FILE (1ull << 5)
#define SBX_FS_MAKE_CHAR (1ull << 6)
#define SBX_FS_MAKE_DIR (1ull << 7)
#define SBX_FS_MAKE_REG (1ull << 8)
#define SBX_FS_MAKE_SOCK (1ull << 9)
#define SBX_FS_MAKE_FIFO (1ull << 10)
#define SBX_FS_MAKE_BLOCK (1ull << 11)
#define SBX_FS_MAKE_SYM (1ull << 12)
#define SBX_FS_REFER (1ull << 13)
#define SBX_FS_TRUNCATE (1ull << 14)
#define SBX_FS_IOCTL_DEV (1ull << 15)
#define SBX_FS_RESOLVE_UNIX (1ull << 16)
#define SBX_NET_BIND_TCP (1ull << 0)
#define SBX_NET_CONNECT_TCP (1ull << 1)
#define SBX_SCOPE_ABSTRACT_UNIX (1ull << 0)
#define SBX_SCOPE_SIGNAL (1ull << 1)
#define SBX_RESTRICT_TSYNC (1u << 3)
#define SBX_ABI_KNOWN 9   /* (the newest ABI this file knows: a newer kernel is asked for no more than this) */

/* ---- HOS_SANDBOX, and when the game confines itself ----
   Every run confines itself (through the builder) by default, mods or none, wherever the platform allows it: unset (or
   any word not below) and 1 are the same. A step the system refuses (no Landlock in the kernel, a rule refused, a drive
   with no ACLs) leaves the run unconfined with log lines saying why, and a player's script mod is then held
   (game/game.h game_set_confined). 0 turns it off (a player's script mods run unconfined then: for debugging), strict
   refuses to start unconfined. Read from the real environment only (the builder's build_core::game_env never takes it from
   claysong_env.txt or HOS_ENV_FILE's file, either of which a confined run could write). The builder's --prepare-shaders run, which runs no game, is not
   confined */
enum { SBX_MODE_OFF = 0, SBX_MODE_ON = 1, SBX_MODE_STRICT = 2, SBX_MODE_AUTO = 3 };
static inline int sbx_mode_of(const char *v) {
    if (!v || !*v) return SBX_MODE_AUTO;
    char low[16];
    size_t n = 0;
    for (; v[n] && n + 1 < sizeof low; n++) low[n] = (char)(v[n] >= 'A' && v[n] <= 'Z' ? v[n] + 32 : v[n]);
    low[n] = 0;
    if (v[n]) return SBX_MODE_AUTO;   /* (longer than any word here: not one of them) */
    if (!strcmp(low, "0") || !strcmp(low, "off") || !strcmp(low, "false") || !strcmp(low, "no")) return SBX_MODE_OFF;
    if (!strcmp(low, "1") || !strcmp(low, "on") || !strcmp(low, "true") || !strcmp(low, "yes")) return SBX_MODE_ON;
    if (!strcmp(low, "strict")) return SBX_MODE_STRICT;
    return SBX_MODE_AUTO;
}
/* Whether this run sets out to confine itself: every mode but off */
static inline int sbx_should_confine(int mode) { return mode != SBX_MODE_OFF; }
/* What a run's mode is called in the log */
static inline const char *sbx_mode_name(int mode) {
    return mode == SBX_MODE_STRICT ? "HOS_SANDBOX=strict" : mode == SBX_MODE_ON ? "HOS_SANDBOX=1" : mode == SBX_MODE_OFF ? "HOS_SANDBOX=0"
                                                                                                        : "the default";
}

/* ---- what an ABI allows ---- */
typedef struct {
    int abi;                 /* (as the kernel said, 0: no Landlock; capped at SBX_ABI_KNOWN) */
    uint64_t fs;             /* the file rights handled (denied unless a rule allows them) */
    uint64_t net;            /* TCP: handled with no rule, so no TCP bind or connect at all */
    uint64_t scoped;         /* signals (from ABI 6) and abstract UNIX sockets (from ABI 9) kept inside the sandbox */
    uint32_t restrict_flags; /* SBX_RESTRICT_TSYNC from ABI 8 */
    int private_folders;     /* (below ABI 9) the private folders hide /run, /tmp and $XDG_RUNTIME_DIR: sbx_private_* below */
} SbxAbiPlan;

/* Abstract sockets are scoped from ABI 9, or from 6 when the private folders are in place: with pathname sockets open
   (below 9, no private folders) the scope would close little and break obs-vkcapture (its abstract socket) for nothing.
   Where the session bus and the user's other pathname sockets are out of reach (ABI 9's RESOLVE_UNIX, or the private
   folders), the abstract ones are closed too: an old session's bus may be an abstract socket. X11's abstract address is
   one of them: xcb falls back to /tmp/.X11-unix's socket only on ENOENT or ECONNREFUSED, not the scope's EPERM, so the
   game is given DISPLAY in its path form (the builder: build_core::sandbox_linux x11_path_display): without an X server NVIDIA's Vulkan driver runs its EGL
   core, about 1.8x the recording thread's CPU */
static inline SbxAbiPlan sbx_abi_plan_for(int abi, int private_folders) {
    SbxAbiPlan p;
    memset(&p, 0, sizeof p);
    if (abi < 1) return p;
    if (abi > SBX_ABI_KNOWN) abi = SBX_ABI_KNOWN;
    p.abi = abi;
    p.private_folders = private_folders && abi < 9;
    p.fs = (1ull << 13) - 1;   /* (ABI 1: EXECUTE to MAKE_SYM) */
    if (abi >= 2) p.fs |= SBX_FS_REFER;
    if (abi >= 3) p.fs |= SBX_FS_TRUNCATE;
    if (abi >= 4) p.net = SBX_NET_BIND_TCP | SBX_NET_CONNECT_TCP;
    if (abi >= 5) p.fs |= SBX_FS_IOCTL_DEV;
    if (abi >= 6) p.scoped |= SBX_SCOPE_SIGNAL;
    if (abi >= 8) p.restrict_flags |= SBX_RESTRICT_TSYNC;
    if (abi >= 9) p.fs |= SBX_FS_RESOLVE_UNIX, p.scoped |= SBX_SCOPE_ABSTRACT_UNIX;
    if (abi >= 6 && p.private_folders) p.scoped |= SBX_SCOPE_ABSTRACT_UNIX;
    return p;
}
/* The plan with no private folders */
static inline SbxAbiPlan sbx_abi_plan(int abi) { return sbx_abi_plan_for(abi, 0); }

/* Whether a player's script mod may start: files and the network both confined (fs: Landlock held; net: the seccomp filter
   held) and the local services out of reach: from ABI 9 by Landlock (RESOLVE_UNIX), below it by the private folders
   (private_folders: the mount namespace in place and the session bus behind it, sbx_private_* below). With neither, every
   pathname socket is open: the session bus, and through it systemd --user's StartTransientUnit, would run a program
   unconfined for a script that took the game over, so a player's script waits (the log and hos_sandbox_held_why say why
   and how to let the namespace be made), or HOS_SANDBOX=0, the player's own choice (host/hos_main.c tells the game side,
   game/game.h game_set_confined). Mods of files alone and the system mods load either way */
#define SBX_ABI_SCRIPTS 9
static inline int sbx_lets_scripts(int fs, int net, int abi, int private_folders) {
    return fs && net && (abi >= SBX_ABI_SCRIPTS || (abi >= 1 && private_folders));
}

/* What stays open on this ABI, one item a call (i from 0; NULL past the last): first what an older Landlock leaves, then
   what no ABI closes. The seccomp filter is there whatever the ABI, so a new socket other than a UNIX or netlink one is
   refused on every kernel */
static inline const char *sbx_abi_open(const SbxAbiPlan *p, int i) {
    const char *open[16];
    int n = 0;
    if (p->abi < 1) open[n++] = "files and folders: Landlock is not in this kernel (or is turned off), so the game can read and "
                                "write whatever its user can";
    if (p->abi < 4) open[n++] = "TCP through a socket the game was handed already open (no TCP rights before ABI 4)";
    if (p->abi < 5) open[n++] = "ioctls on the devices the game may open (no IOCTL_DEV before ABI 5)";
    if (p->abi < 6) open[n++] = "signals to the user's other processes (no signal scope before ABI 6)";
    if (p->abi >= 1 && p->abi < 9 && p->private_folders) {
        open[n++] = "pathname UNIX sockets outside /run, /tmp and $XDG_RUNTIME_DIR, which the private folders do not hide (one "
                    "in the home folder: an ssh ControlMaster's, gpg-agent's when there is no runtime folder; no RESOLVE_UNIX "
                    "before ABI 9)";
        if (p->abi < 6) open[n++] = "abstract UNIX sockets (no scope before ABI 6): X11's, an old session's IBus";
    } else if (p->abi < 9) {
        open[n++] = "pathname UNIX sockets: the session bus, the system bus and any other local service of the user's "
                    "(ssh-agent, gpg-agent, a container engine), and abstract ones (no RESOLVE_UNIX before ABI 9): a "
                    "way out through a service that runs unconfined, so a player's script mods are held";
    }
    /* (open on every ABI: what the window and the sound need is a way into an unconfined server) */
    open[n++] = "the X11 server, when the game draws through X11: XTEST can type and click into the user's other windows, "
                "and another window's picture can be read";
    open[n++] = "PulseAudio's socket: a client can ask the server (not confined) to load a module, and some modules write "
                "files or listen on the network (PipeWire's pulse server refuses most)";
    open[n++] = "PipeWire's socket: a client sees the user's other streams and can record them (the microphone, a screen "
                "share)";
    open[n++] = "the kernel itself through the GPU's driver, /dev's devices the game may use, and /proc (other processes' "
                "command lines, and their oom_score_adj raised; their memory and environment are Landlock's to refuse)";
    return i >= 0 && i < n ? open[i] : NULL;
}

/* ---- the seccomp filter: no socket but UNIX and netlink ones, no namespace, none of the kernel's riskier corners ---- */
typedef struct { uint16_t code; uint8_t jt, jf; uint32_t k; } SbxBpf;   /* (struct sock_filter's layout) */
#define SBX_BPF_LD_ABS 0x20u   /* BPF_LD | BPF_W | BPF_ABS */
#define SBX_BPF_AND 0x54u      /* BPF_ALU | BPF_AND | BPF_K */
#define SBX_BPF_JEQ 0x15u      /* BPF_JMP | BPF_JEQ | BPF_K */
#define SBX_BPF_JGE 0x35u      /* BPF_JMP | BPF_JGE | BPF_K */
#define SBX_BPF_RET 0x06u      /* BPF_RET | BPF_K */
#define SBX_RET_ALLOW 0x7fff0000u
#define SBX_RET_ERRNO 0x00050000u
#define SBX_ARCH_X86_64 0xC000003Eu
#define SBX_ARCH_AARCH64 0xC00000B7u
#define SBX_X32_BIT 0x40000000u
#define SBX_EPERM 1
#define SBX_EACCES 13
#define SBX_ENOSYS 38
/* (struct seccomp_data: nr at 0, arch at 4, args[0] at 16; socket()'s family, clone()'s and unshare()'s flags are the low 32
   bits of the first argument on these little-endian machines) */
#define SBX_DATA_NR 0
#define SBX_DATA_ARCH 4
#define SBX_DATA_ARG0 16
/* the namespace flags (linux/sched.h): CLONE_NEWNS, CLONE_NEWCGROUP, CLONE_NEWUTS, CLONE_NEWIPC, CLONE_NEWUSER,
   CLONE_NEWPID, CLONE_NEWNET; and CLONE_NEWTIME, which only unshare() takes (clone()'s low byte is its exit signal) */
#define SBX_CLONE_NS 0x7E020000u
#define SBX_UNSHARE_NS (SBX_CLONE_NS | 0x80u)

typedef struct { int family; const char *name; int allowed; const char *why; } SbxFamily;
/* Every family named: the allowed ones are the filter's whole list, every other family is refused with EACCES */
static const SbxFamily sbx_families[] = {
    {1, "AF_UNIX", 1, "the window (Wayland, X11), the sound (PipeWire, PulseAudio) and the builder's pads"},
    /* (a game the builder confined opens no controller (its pads are the builder's: SDL's udev hotplug never starts) and
       nothing else it loads asks udev for events on its path: Mesa's monitor is for display events the renderer never
       registers. Allowed only to a game that reads its own pads, one the builder did not confine: deny_netlink) */
    {16, "AF_NETLINK", 1, "udev's events, for controllers plugged in while a game that reads its own pads runs"},
    {2, "AF_INET", 0, "IPv4: TCP and UDP (Landlock has no UDP right yet)"},
    {10, "AF_INET6", 0, "IPv6: TCP and UDP"},
    {17, "AF_PACKET", 0, "raw packets"},
};
#define SBX_FAMILIES ((int)(sizeof sbx_families / sizeof sbx_families[0]))

/* What the filter does with a call it names */
enum {
    SBX_CALL_SOCKET = 1,    /* socket(): its family checked against sbx_families */
    SBX_CALL_CLONE = 2,     /* clone(): EPERM with a namespace flag (SBX_CLONE_NS), else allowed */
    SBX_CALL_UNSHARE = 3,   /* unshare(): EPERM with a namespace flag (SBX_UNSHARE_NS), else allowed */
    SBX_CALL_NOSYS = 4,     /* ENOSYS, as on a kernel without it: the caller falls back (glibc's clone3 to clone) */
    SBX_CALL_EPERM = 5,     /* EPERM */
    SBX_CALL_EACCES = 6,    /* EACCES, as Landlock refuses: the game's file layer then asks the builder (host/hos_file_linux.c) */
};
typedef struct { uint32_t nr; int what; const char *name; } SbxCall;
#define SBX_CALLS_MAX 20
/* The calls the filter names on arch, into out (SBX_CALLS_MAX): their count, 0 when the architecture is not one the game is
   built for.
   - socket(): its family (the network: a UNIX or netlink socket only);
   - io_uring_setup: ENOSYS (its IORING_OP_SOCKET would make a socket past this filter);
   - clone3: ENOSYS (its flags are behind a pointer the filter cannot read; glibc and Rust fall back to clone, which is
     checked);
   - clone() and unshare() with a namespace flag, setns: EPERM. A user namespace would give the game CAP_NET_ADMIN over a
     network namespace of its own: netlink's nf_tables and the rest of the kernel's root-only code, the commonest way from a
     process to the kernel;
   - userfaultfd (stalls the kernel at a page fault of the caller's choosing, a race's best friend), keyctl, add_key and
     request_key (the user's keyrings: another process's secrets), perf_event_open (HOS_WATCH's breakpoints need
     HOS_SANDBOX=0), bpf and ptrace (Landlock scopes it to the game's own domain, but where Landlock is missing, with Yama's
     ptrace_scope 0, the game could attach to any process of the user's), process_vm_readv and process_vm_writev (another process's
     memory, gated by Yama alone: the crash record's reads are the builder's, from outside, host/hos_crash_record.h): EPERM. The game uses
     none of them;
   - execve and execveat: EPERM. The game, once started, runs no program: its restart, its browser's opens and its
     performance summaries are the builder's (over the channel), its clipboard its window's. A library loaded later
     (dlopen of a driver) is mmap, not execve. */
static inline int sbx_arch_calls(uint32_t arch, SbxCall *out) {
    /* x86-64's numbers, then aarch64's (the generic table) */
    static const SbxCall x86_64[] = {{41, SBX_CALL_SOCKET, "socket"}, {56, SBX_CALL_CLONE, "clone"}, {272, SBX_CALL_UNSHARE, "unshare"},
                                     {425, SBX_CALL_NOSYS, "io_uring_setup"}, {435, SBX_CALL_NOSYS, "clone3"},
                                     {308, SBX_CALL_EPERM, "setns"}, {323, SBX_CALL_EPERM, "userfaultfd"},
                                     {250, SBX_CALL_EPERM, "keyctl"}, {248, SBX_CALL_EPERM, "add_key"},
                                     {249, SBX_CALL_EPERM, "request_key"}, {298, SBX_CALL_EPERM, "perf_event_open"},
                                     {321, SBX_CALL_EPERM, "bpf"}, {101, SBX_CALL_EPERM, "ptrace"},
                                     {310, SBX_CALL_EPERM, "process_vm_readv"}, {311, SBX_CALL_EPERM, "process_vm_writev"},
                                     {59, SBX_CALL_EPERM, "execve"}, {322, SBX_CALL_EPERM, "execveat"}};
    static const SbxCall aarch64[] = {{198, SBX_CALL_SOCKET, "socket"}, {220, SBX_CALL_CLONE, "clone"}, {97, SBX_CALL_UNSHARE, "unshare"},
                                      {425, SBX_CALL_NOSYS, "io_uring_setup"}, {435, SBX_CALL_NOSYS, "clone3"},
                                      {268, SBX_CALL_EPERM, "setns"}, {282, SBX_CALL_EPERM, "userfaultfd"},
                                      {219, SBX_CALL_EPERM, "keyctl"}, {217, SBX_CALL_EPERM, "add_key"},
                                      {218, SBX_CALL_EPERM, "request_key"}, {241, SBX_CALL_EPERM, "perf_event_open"},
                                      {280, SBX_CALL_EPERM, "bpf"}, {117, SBX_CALL_EPERM, "ptrace"},
                                      {270, SBX_CALL_EPERM, "process_vm_readv"}, {271, SBX_CALL_EPERM, "process_vm_writev"},
                                      {221, SBX_CALL_EPERM, "execve"}, {281, SBX_CALL_EPERM, "execveat"}};
    const SbxCall *t = arch == SBX_ARCH_X86_64 ? x86_64 : arch == SBX_ARCH_AARCH64 ? aarch64 : NULL;
    if (!t) return 0;
    const int n = (int)(sizeof x86_64 / sizeof *x86_64);
    for (int i = 0; i < n; i++) out[i] = t[i];
    return n;
}

static inline SbxBpf sbx_insn(uint16_t code, uint8_t jt, uint8_t jf, uint32_t k) {
    SbxBpf b = {code, jt, jf, k};
    return b;
}
/* truncate(2)'s number on arch, 0 none: below Landlock ABI 3 (Linux 5.13 to 6.1) Landlock does not see a truncate by path,
   so the filter refuses it (SBX_CALL_EACCES) and the builder serves it (an open for writing, then ftruncate) */
static inline uint32_t sbx_truncate_nr(uint32_t arch) { return arch == SBX_ARCH_X86_64 ? 76 : arch == SBX_ARCH_AARCH64 ? 45 : 0; }

/* The filter for arch, into out (cap instructions): its length, 0 when it does not fit or arch is unknown.
   - another architecture's call (i386's int 0x80 from this x86-64 process, which has socketcall): ENOSYS, every call;
   - x86-64's x32 calls (the X32 bit): ENOSYS;
   - socket() with a family that is not allowed: EACCES, so a library sees "not permitted" and gives up;
   - the calls sbx_arch_calls names, as it says;
   - with deny_truncate (Landlock below ABI 3), truncate(2): EACCES;
   - with deny_netlink (the builder confined the game and reads its pads), a netlink socket: EACCES too;
   - anything else: allowed. */
static inline int sbx_family_allowed(int i, int deny_netlink) {
    return sbx_families[i].allowed && !(deny_netlink && sbx_families[i].family == 16);
}
static inline int sbx_seccomp_build_for(uint32_t arch, SbxBpf *out, int cap, int deny_truncate, int deny_netlink) {
    SbxCall calls[SBX_CALLS_MAX];
    int ncalls = sbx_arch_calls(arch, calls);
    if (!ncalls) return 0;
    if (deny_truncate && ncalls < SBX_CALLS_MAX) {
        SbxCall t = {sbx_truncate_nr(arch), SBX_CALL_EACCES, "truncate"};
        calls[ncalls++] = t;
    }
    int allowed = 0;
    for (int i = 0; i < SBX_FAMILIES; i++) allowed += sbx_family_allowed(i, deny_netlink);
    const int x32 = arch == SBX_ARCH_X86_64;
    /* the layout: ld arch, jeq arch, ld nr, [jge x32], a jeq a call, ret allow; then the labels:
       L_SOCK ld arg0, jeq family x allowed, ret eacces; L_CLONE and L_UNSHARE ld arg0, and flags, jeq 0;
       L_ALLOW ret allow; L_EPERM ret eperm; L_NOSYS ret enosys */
    const int table = 3 + x32;
    const int l_sock = table + ncalls + 1;
    const int l_eacces = l_sock + 1 + allowed;
    const int l_clone = l_eacces + 1;
    const int l_unshare = l_clone + 3;
    const int l_allow = l_unshare + 3;
    const int l_eperm = l_allow + 1;
    const int l_nosys = l_eperm + 1;
    const int n = l_nosys + 1;
    if (n > cap || l_nosys - 2 > 255) return 0;
    int at = 0;
#define SBX_TO(label) ((uint8_t)((label) - at - 1))
    out[at++] = sbx_insn(SBX_BPF_LD_ABS, 0, 0, SBX_DATA_ARCH);
    out[at] = sbx_insn(SBX_BPF_JEQ, 0, SBX_TO(l_nosys), arch), at++;
    out[at++] = sbx_insn(SBX_BPF_LD_ABS, 0, 0, SBX_DATA_NR);
    if (x32) out[at] = sbx_insn(SBX_BPF_JGE, SBX_TO(l_nosys), 0, SBX_X32_BIT), at++;
    for (int i = 0; i < ncalls; i++) {
        const int w = calls[i].what;
        const int to = w == SBX_CALL_SOCKET ? l_sock : w == SBX_CALL_CLONE ? l_clone : w == SBX_CALL_UNSHARE ? l_unshare
                     : w == SBX_CALL_NOSYS ? l_nosys : w == SBX_CALL_EACCES ? l_eacces : l_eperm;
        out[at] = sbx_insn(SBX_BPF_JEQ, SBX_TO(to), 0, calls[i].nr), at++;
    }
    out[at++] = sbx_insn(SBX_BPF_RET, 0, 0, SBX_RET_ALLOW);
    out[at++] = sbx_insn(SBX_BPF_LD_ABS, 0, 0, SBX_DATA_ARG0);   /* L_SOCK */
    for (int i = 0; i < SBX_FAMILIES; i++)
        if (sbx_family_allowed(i, deny_netlink)) out[at] = sbx_insn(SBX_BPF_JEQ, SBX_TO(l_allow), 0, (uint32_t)sbx_families[i].family), at++;
    out[at++] = sbx_insn(SBX_BPF_RET, 0, 0, SBX_RET_ERRNO | SBX_EACCES);
    out[at++] = sbx_insn(SBX_BPF_LD_ABS, 0, 0, SBX_DATA_ARG0);   /* L_CLONE */
    out[at++] = sbx_insn(SBX_BPF_AND, 0, 0, SBX_CLONE_NS);
    out[at] = sbx_insn(SBX_BPF_JEQ, SBX_TO(l_allow), SBX_TO(l_eperm), 0), at++;
    out[at++] = sbx_insn(SBX_BPF_LD_ABS, 0, 0, SBX_DATA_ARG0);   /* L_UNSHARE */
    out[at++] = sbx_insn(SBX_BPF_AND, 0, 0, SBX_UNSHARE_NS);
    out[at] = sbx_insn(SBX_BPF_JEQ, SBX_TO(l_allow), SBX_TO(l_eperm), 0), at++;
    out[at++] = sbx_insn(SBX_BPF_RET, 0, 0, SBX_RET_ALLOW);                 /* L_ALLOW */
    out[at++] = sbx_insn(SBX_BPF_RET, 0, 0, SBX_RET_ERRNO | SBX_EPERM);     /* L_EPERM */
    out[at++] = sbx_insn(SBX_BPF_RET, 0, 0, SBX_RET_ERRNO | SBX_ENOSYS);    /* L_NOSYS */
#undef SBX_TO
    return at == n ? n : 0;
}
static inline int sbx_seccomp_build(uint32_t arch, SbxBpf *out, int cap) { return sbx_seccomp_build_for(arch, out, cap, 0, 0); }

/* ---- the private folders: below Landlock ABI 9, the session bus and the user's other local services hidden ----
   Landlock has no right for a pathname socket before ABI 9 (RESOLVE_UNIX), so on an older kernel the game would reach
   every socket of the user's: the session bus, systemd --user, the system bus, tmux, ssh-agent, a container engine. As
   Flatpak and bubblewrap do, the game then makes a user and mount namespace of its own before Landlock and seccomp
   (host/sandbox_private.h applies it), and mounts a private tmpfs over the folders those sockets live in: /run (the user's
   /run/user/<uid>, the system bus, the system's services), /tmp (X11's folder, tmux's, ssh-agent's, an emacs server's) and
   $XDG_RUNTIME_DIR where it is under neither. Into them it binds back only what the rules name there: the Wayland, PipeWire
   and PulseAudio sockets, X11's folder, the builder's filter of the session bus, udev's database, the system log, the
   Steam's runtime, the game's own TMPDIR; the session bus itself is not among them. What the rules
   name is all Landlock lets the game read there anyway (from ABI 1), so the game sees no less of those folders than before,
   only no socket it was not given. A process with a thread already running cannot join a user namespace: then, and where
   the system refuses user namespaces (Ubuntu's AppArmor restriction, kernel.unprivileged_userns_clone=0,
   user.max_user_namespaces=0, a Flatpak), a player's script waits as before and sbx_private_why says why and what lets it */
#define SBX_HIDDEN_MAX 4
#define SBX_PATH_MAX 4096
#define SBX_PRIVATE_SOURCE "claysong-private"   /* (the tmpfs's source in /proc/self/mountinfo: how a restart knows it) */

/* Whether path is dir or below it (whole paths, no trailing slash but the root's) */
static inline int sbx_under(const char *path, const char *dir) {
    if (!path || !dir || !*dir) return 0;
    size_t k = strlen(dir);
    while (k > 1 && dir[k - 1] == '/') k--;
    if (k == 1 && dir[0] == '/') return path[0] == '/';
    return !strncmp(path, dir, k) && (path[k] == 0 || path[k] == '/');
}

/* The folders hidden, into out (SBX_HIDDEN_MAX): /run and /tmp, and $XDG_RUNTIME_DIR when it is whole and under neither.
   Their count */
static inline int sbx_hidden_dirs(const char *runtime_dir, const char **out) {
    int n = 0;
    out[n++] = "/run";
    out[n++] = "/tmp";
    if (runtime_dir && runtime_dir[0] == '/' && runtime_dir[1] && !strstr(runtime_dir, "/../") && !sbx_under(runtime_dir, "/run") &&
        !sbx_under(runtime_dir, "/tmp"))
        out[n++] = runtime_dir;
    return n;
}

/* Whether /proc/self/mountinfo's text has the private folders' tmpfs on top at dir: its last mount there (the one on top)
   a tmpfs whose source is SBX_PRIVATE_SOURCE. Only a process with CAP_SYS_ADMIN in its mount namespace's user namespace
   mounts, which a confined game never has (no namespace of its own, seccomp; its capabilities dropped): a restart reads
   from it that the run before made the private folders */
static inline int sbx_mountinfo_private(const char *text, const char *dir) {
    int top = 0;
    for (const char *line = text; line && *line;) {
        const char *end = strchr(line, '\n');
        const size_t len = end ? (size_t)(end - line) : strlen(line);
        /* id parent major:minor root mount-point options [optional...] - fstype source super-options */
        const char *f = line, *point = NULL;
        size_t point_n = 0;
        for (int field = 0; field < 5 && f < line + len; field++) {
            const char *sp = memchr(f, ' ', (size_t)(line + len - f));
            if (!sp) break;
            if (field == 4) point = f, point_n = (size_t)(sp - f);
            f = sp + 1;
        }
        char mp[SBX_PATH_MAX];
        size_t o = 0;
        for (size_t i = 0; point && i < point_n && o + 1 < sizeof mp; i++) {   /* (octal escapes: \040 a space) */
            if (point[i] == '\\' && i + 3 < point_n && point[i + 1] >= '0' && point[i + 1] <= '3')
                mp[o++] = (char)((point[i + 1] - '0') * 64 + (point[i + 2] - '0') * 8 + (point[i + 3] - '0')), i += 3;
            else mp[o++] = point[i];
        }
        mp[o] = 0;
        if (point && !strcmp(mp, dir)) {
            const char *dash = NULL;
            for (const char *q = f; q + 2 < line + len; q++)
                if (q[0] == '-' && q[1] == ' ' && q[-1] == ' ') {
                    dash = q;
                    break;
                }
            top = 0;
            if (dash) {
                const char *fs = dash + 2;
                const size_t sl = strlen(SBX_PRIVATE_SOURCE);
                top = (size_t)(line + len - fs) > 6 + sl && !strncmp(fs, "tmpfs ", 6) && !strncmp(fs + 6, SBX_PRIVATE_SOURCE, sl) &&
                      (fs[6 + sl] == ' ' || fs + 6 + sl == line + len);
            }
        }
        line = end ? end + 1 : NULL;
    }
    return top;
}

/* What became of the private folders */
enum {
    SBX_PRIVATE_OK = 0,           /* in place (made now, or by the run before a restart) */
    SBX_PRIVATE_NOT_NEEDED = 1,   /* ABI 9 or later (Landlock closes the sockets), or no Landlock (files open: held anyway) */
    SBX_PRIVATE_BUS_ELSEWHERE = 2,/* the session bus's address is a path outside the hidden folders */
    SBX_PRIVATE_BUS_ABSTRACT = 3, /* the session bus is an abstract socket, and no scope closes those below ABI 6 */
    SBX_PRIVATE_ROOT = 4,         /* the game runs as root */
    SBX_PRIVATE_THREADS = 5,      /* a thread was already running: a user namespace takes a process alone */
    SBX_PRIVATE_USERNS = 6,       /* unshare(CLONE_NEWUSER) refused (err) */
    SBX_PRIVATE_STEP = 7,         /* a step in the new namespace failed (step, err): the process left as it was */
    SBX_PRIVATE_JOIN = 8,         /* joining the namespace made failed (step, err) */
    SBX_PRIVATE_PLAN = 9,         /* too many paths to bind back, or one too long */
    SBX_PRIVATE_RESTART = 10,     /* a restart over a confined run that had none: a confined process cannot make them */
};
typedef struct {
    int status, err;            /* (err: an errno) */
    const char *step;           /* (STEP, JOIN: which) */
    int threads;                /* (THREADS) how many were running */
    int apparmor_restrict;      /* kernel.apparmor_restrict_unprivileged_userns: 1 Ubuntu's restriction on, 0 off, -1 none */
    int userns_clone;           /* kernel.unprivileged_userns_clone (Debian's, older kernels): 0 off, -1 none */
    long max_userns;            /* user.max_user_namespaces, -1 unread */
    int flatpak;                /* /.flatpak-info: the game runs in a Flatpak, whose own sandbox refuses user namespaces */
    const char *exe;            /* the executable, for an AppArmor profile */
} SbxPrivate;

/* Why a player's script mod is held for the private folders, and what lets it run, into out (cap): the log's line and the
   Mods tab's (hos_sandbox_held_why). Only for a status other than OK and NOT_NEEDED */
static inline void sbx_private_why(const SbxPrivate *p, int abi, char *out, size_t cap) {
    char what[640] = "";
    const int refused = p->status == SBX_PRIVATE_USERNS ||
                        (p->status == SBX_PRIVATE_STEP && (p->err == SBX_EPERM || p->err == SBX_EACCES));
    if (p->status == SBX_PRIVATE_BUS_ELSEWHERE)
        snprintf(what, sizeof what, "the session bus's address (DBUS_SESSION_BUS_ADDRESS) names a socket outside /run, /tmp and "
                 "$XDG_RUNTIME_DIR, which the private folders do not hide");
    else if (p->status == SBX_PRIVATE_BUS_ABSTRACT)
        snprintf(what, sizeof what, "the session bus is an abstract socket, which Landlock closes from ABI 6 only (kernel 6.12)");
    else if (p->status == SBX_PRIVATE_ROOT)
        snprintf(what, sizeof what, "the game runs as root: run it as your own user");
    else if (p->status == SBX_PRIVATE_THREADS)
        snprintf(what, sizeof what, "%d threads were already running when the sandbox started (a library in LD_PRELOAD started "
                 "them), and a user namespace takes a process alone", p->threads);
    else if (p->status == SBX_PRIVATE_RESTART)
        snprintf(what, sizeof what, "the run before this restart did not make them (its log says why), and a confined process "
                 "cannot make them any more: quit the game and start it again");
    else if (p->status == SBX_PRIVATE_PLAN)
        snprintf(what, sizeof what, "too many folders and sockets to bind back into them, or a path too long");
    else if (refused && p->flatpak)
        snprintf(what, sizeof what, "user namespaces are refused inside a Flatpak (its own sandbox): run Claysong outside it");
    else if (refused && p->apparmor_restrict == 1)
        snprintf(what, sizeof what, "user namespaces are refused by Ubuntu's AppArmor restriction "
                 "(kernel.apparmor_restrict_unprivileged_userns=1). To let Claysong make one, give %s an AppArmor profile "
                 "with \"userns,\" (docs/dev/reference/sandbox.md#the-private-folders), or turn the restriction off: "
                 "sudo sysctl kernel.apparmor_restrict_unprivileged_userns=0", p->exe && *p->exe ? p->exe : "the game's executable");
    else if (refused && p->userns_clone == 0)
        snprintf(what, sizeof what, "user namespaces are turned off (kernel.unprivileged_userns_clone=0). To turn them on: sudo "
                 "sysctl kernel.unprivileged_userns_clone=1 (and the same line in /etc/sysctl.d/ to keep it)");
    else if ((p->status == SBX_PRIVATE_USERNS || p->status == SBX_PRIVATE_STEP) && (p->max_userns == 0 || p->err == 28 /* ENOSPC */))
        snprintf(what, sizeof what, "user namespaces are turned off (user.max_user_namespaces=%ld). To turn them on: sudo sysctl "
                 "user.max_user_namespaces=10000 (and the same line in /etc/sysctl.d/ to keep it)", p->max_userns < 0 ? 0 : p->max_userns);
    else if (p->status == SBX_PRIVATE_USERNS)
        snprintf(what, sizeof what, "the system refused a user namespace (%s%d: a container or a security policy that blocks "
                 "them)", "errno ", p->err);
    else if (p->status == SBX_PRIVATE_STEP || p->status == SBX_PRIVATE_JOIN)
        snprintf(what, sizeof what, "a step of the private folders failed (%s: errno %d)%s", p->step ? p->step : "?", p->err,
                 p->status == SBX_PRIVATE_JOIN && p->step && !strcmp(p->step, "join the mount namespace")
                     ? "; the game is left in a user namespace of its own user alone, which reaches nothing more"
                     : "; the game is left as it was");
    else snprintf(what, sizeof what, "the private folders were not made");
    snprintf(out, cap, "a player's script mod is held (the game plays without it): Landlock ABI %d leaves the session bus and "
             "the user's other local services reachable, and the private folders that would hide them are not in place: %s. "
             "Landlock ABI %d (kernel 7.1) closes them without it; HOS_SANDBOX=0 runs script mods unconfined, the player's "
             "own choice", abi, what, SBX_ABI_SCRIPTS);
}
