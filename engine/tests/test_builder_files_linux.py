"""The builder's file service run for real on Linux (build_core::files_linux serving, through the build-core example
files_serve_linux), and the game's side of it: host/hos_file_linux.c over the game's own client (builder_connection's slots.rs
and files.rs, built alone as build-core's example files_client_linux, a static library), linked as the game links them,
with the --wrap flags of builder/crates/build-compile/src/lib.rs LINUX_FILE_WRAPS. The policy alone is
build_core::files_rules' tests, the opening's corners build_core::files_linux's.

The server holds the roots (a game folder read, its cache/ written, its language.txt written in place) and starts the
child under Landlock with the system's folders read and nothing of the test's folder; the child checks that the kernel
refuses it the folder itself, then uses libc and Rust's std::fs as the game does:

- stat and access are not refused by Landlock (so the layer serves no STAT);
- open, fopen and mmap of the game folder's file through the builder; a write there refused;
- the cache: fopen("w"), creat, rename, mkdir, opendir's listing, an openat and an unlinkat relative to a served
  folder's descriptor, truncate, mkstemp, rmdir, unlink, remove; relative paths, doubled and trailing '/' made whole;
- a lock held by this process on one served descriptor, refused to a second process on its own;
- language.txt written in place, never removed; outside the roots and a '..' out of the cache refused;
- Rust's std::fs (read, create_dir, write, rename, read_dir, remove_file, remove_dir) through the same wraps: the symlink
  reaches the standard library's libc calls (the wraps' check, game-free): once plainly, once with the C at -flto=thin
  and the Rust as the game's is built (its profile's thin LTO).

    python -I -B tests/test_builder_files_linux.py    (Linux, needs clang, ld.lld and cargo, and a kernel with Landlock)
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

CHILD = r"""
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <unistd.h>

int hos_file_whole(int dirfd, const char *path, char *out, size_t cap);
int __open_2(const char *path, int flags);   /* (a fortified open's: libstdc++'s std::filesystem has __openat_2) */
int __openat_2(int dirfd, const char *path, int flags);
long long files_test_rust_read(const char *path);
int files_test_rust_ops(const char *dir);

static int failed, checks;
#define CHECK(name, cond) do { checks++; if (cond) printf("ok %s\n", name); else { printf("FAIL %s (errno %d)\n", name, errno); failed = 1; } } while (0)

static char root[1024];
static const char *at(const char *rel) {
    static char bufs[8][1200];
    static int k;
    char *b = bufs[k++ & 7];
    snprintf(b, 1200, "%s/%s", root, rel);
    return b;
}
static long size_of(const char *p) { struct stat st; return stat(p, &st) == 0 ? (long)st.st_size : -1; }
static int has(const char *dir, const char *name) {
    DIR *d = opendir(dir);
    int found = 0;
    for (struct dirent *e; d && (e = readdir(d));) found |= !strcmp(e->d_name, name);
    if (d) closedir(d);
    return found;
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    snprintf(root, sizeof root, "%s", argv[1]);
    setvbuf(stdout, NULL, _IONBF, 0);
    CHECK("the kernel refuses the folder itself", syscall(SYS_openat, AT_FDCWD, at("game/image.bin"), O_RDONLY) < 0 && errno == EACCES);
    struct stat st;
    CHECK("stat is not refused", stat(at("game/image.bin"), &st) == 0 && st.st_size == 11);
    CHECK("access is not refused", access(at("game/image.bin"), R_OK) == 0);

    char got[64] = {0};
    int fd = open(at("game/image.bin"), O_RDONLY);
    CHECK("open through the builder", fd >= 0 && read(fd, got, sizeof got) == 11 && !memcmp(got, "image bytes", 11));
    CHECK("its descriptor close-on-exec as asked", fd >= 0 && !(fcntl(fd, F_GETFD) & FD_CLOEXEC));
    void *m = fd >= 0 ? mmap(NULL, 11, PROT_READ, MAP_PRIVATE, fd, 0) : MAP_FAILED;
    CHECK("mapped", m != MAP_FAILED && !memcmp(m, "image bytes", 11));
    if (m != MAP_FAILED) munmap(m, 11);
    if (fd >= 0) close(fd);
    FILE *f = fopen(at("game/image.bin"), "rb");
    memset(got, 0, sizeof got);
    CHECK("fopen through the builder", f && fread(got, 1, sizeof got - 1, f) == 11 && !strcmp(got, "image bytes"));
    if (f) fclose(f);
    CHECK("a write in the game folder refused", !fopen(at("game/image.bin"), "r+b") && errno == EACCES);
    CHECK("a new file in the game folder refused", open(at("game/new"), O_WRONLY | O_CREAT, 0644) < 0 && errno == EACCES);

    f = fopen(at("game/cache/a.tmp"), "wb");
    CHECK("a file made in the cache", f && fwrite("hello cache", 1, 11, f) == 11);
    if (f) fclose(f);
    CHECK("renamed", rename(at("game/cache/a.tmp"), at("game/cache/b.bin")) == 0 && size_of(at("game/cache/b.bin")) == 11);
    fd = creat(at("game/cache/c.bin"), 0644);
    CHECK("creat", fd >= 0 && write(fd, "c", 1) == 1);
    if (fd >= 0) close(fd);
    fd = creat(at("game/cache/n.bin"), 0644);
    if (fd >= 0) close(fd);
    CHECK("renameat2's RENAME_NOREPLACE kept (POSIX: 1 refuses a target there)",
          renameat2(AT_FDCWD, at("game/cache/n.bin"), AT_FDCWD, at("game/cache/b.bin"), RENAME_NOREPLACE) < 0 && errno == EEXIST &&
          size_of(at("game/cache/b.bin")) == 11);
    CHECK("renameat2 with no flag replaces", renameat2(AT_FDCWD, at("game/cache/n.bin"), AT_FDCWD, at("game/cache/b.bin"), 0) == 0 &&
          size_of(at("game/cache/b.bin")) == 0);
    CHECK("renamed over another", rename(at("game/cache/c.bin"), at("game/cache/b.bin")) == 0 && size_of(at("game/cache/b.bin")) == 1);
    CHECK("truncate", truncate(at("game/cache/b.bin"), 5) == 0 && size_of(at("game/cache/b.bin")) == 5);
    CHECK("a folder made", mkdir(at("game/cache/sub"), 0755) == 0 && size_of(at("game/cache/sub")) >= 0);
    CHECK("a folder there already", mkdir(at("game/cache/sub"), 0755) < 0 && errno == EEXIST);
    CHECK("listed", has(at("game/cache"), "b.bin") && has(at("game/cache"), "sub") && has(at("game"), "image.bin"));
    int dir = open(at("game/cache/sub"), O_RDONLY | O_DIRECTORY);
    int in = dir >= 0 ? openat(dir, "x.bin", O_WRONLY | O_CREAT | O_EXCL, 0600) : -1;
    CHECK("openat beside a served folder's descriptor", in >= 0 && size_of(at("game/cache/sub/x.bin")) == 0);
    if (in >= 0) close(in);
    CHECK("unlinkat beside it", dir >= 0 && unlinkat(dir, "x.bin", 0) == 0 && size_of(at("game/cache/sub/x.bin")) < 0);
    if (dir >= 0) close(dir);
    char tmpl[1200];
    snprintf(tmpl, sizeof tmpl, "%s", at("game/cache/t.XXXXXX"));
    fd = mkstemp(tmpl);
    CHECK("mkstemp", fd >= 0 && strstr(tmpl, "XXXXXX") == NULL && size_of(tmpl) == 0);
    if (fd >= 0) close(fd), unlink(tmpl);
    CHECK("a folder removed", rmdir(at("game/cache/sub")) == 0 && size_of(at("game/cache/sub")) < 0);
    CHECK("removed (remove())", remove(at("game/cache/b.bin")) == 0 && size_of(at("game/cache/b.bin")) < 0);
    CHECK("a missing file is not found", open(at("game/cache/none"), O_RDONLY) < 0 && errno == ENOENT);
    fd = __open_2(at("game/image.bin"), O_RDONLY);
    CHECK("a fortified open (__open_2) through the builder", fd >= 0);
    if (fd >= 0) close(fd);
    int gd = open(at("game"), O_RDONLY | O_DIRECTORY);
    fd = gd >= 0 ? __openat_2(gd, "image.bin", O_RDONLY) : -1;
    CHECK("a fortified openat (__openat_2) beside a served folder's descriptor", fd >= 0);
    if (fd >= 0) close(fd);
    if (gd >= 0) close(gd);
    CHECK("a file never made of a folder's form", open(at("game/cache/f/"), O_WRONLY | O_CREAT, 0644) < 0 && errno == EISDIR &&
                                                  size_of(at("game/cache/f")) < 0);
    f = fopen(at("game/cache/g"), "w");
    if (f) fclose(f);
    CHECK("a file not removed by a folder's form", unlink(at("game/cache/g/")) < 0 && errno == ENOTDIR && size_of(at("game/cache/g")) == 0);
    unlink(at("game/cache/g"));

    char whole[4096];
    CHECK("doubled and trailing / made whole", hos_file_whole(AT_FDCWD, "/a//b/./c/", whole, sizeof whole) && !strcmp(whole, "/a/b/c"));
    CHECK("a .. resolved", hos_file_whole(AT_FDCWD, at("game/cache/../image.bin"), whole, sizeof whole) && !strcmp(whole, at("game/image.bin")));
    CHECK("into the working folder", chdir(at("game/cache")) == 0);
    f = fopen("rel.txt", "w");
    CHECK("a relative path", f && fputs("r", f) >= 0);
    if (f) fclose(f);
    CHECK("there", size_of(at("game/cache/rel.txt")) == 1 && unlink("./rel.txt") == 0);
    CHECK("a trailing / on a folder", mkdir(at("game/cache/d2/"), 0755) == 0 && rmdir(at("game/cache//d2")) == 0);

    /* a lock: held here on one served descriptor, refused to a second process on its own */
    int lk = open(at("game/cache/lock"), O_RDWR | O_CREAT, 0644);
    CHECK("the lock taken", lk >= 0 && flock(lk, LOCK_EX | LOCK_NB) == 0);
    pid_t pid = fork();
    if (pid == 0) {
        int other = open(at("game/cache/lock"), O_RDWR);
        _exit(other >= 0 && flock(other, LOCK_EX | LOCK_NB) < 0 && errno == EWOULDBLOCK ? 0 : 1);
    }
    int status = -1;
    CHECK("refused to the second process", pid > 0 && waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0);
    if (lk >= 0) close(lk), unlink(at("game/cache/lock"));

    f = fopen(at("game/language.txt"), "r+");
    CHECK("language.txt written in place", f && fputs("fr", f) >= 0);
    if (f) fclose(f);
    CHECK("language.txt never removed", unlink(at("game/language.txt")) < 0 && errno == EACCES);
    CHECK("outside the roots", !fopen(at("outside/secret.txt"), "rb") && errno == EACCES);
    CHECK("a .. out of the cache", open(at("game/cache/../../outside/secret.txt"), O_RDONLY) < 0 && errno == EACCES);
    f = fopen(at("game/cache/e.bin"), "w");
    if (f) fclose(f);
    CHECK("a rename out of the cache", rename(at("game/cache/e.bin"), at("game/e.bin")) < 0 &&
                                       rename(at("game/cache/e.bin"), at("outside/e.bin")) < 0);
    unlink(at("game/cache/e.bin"));

    CHECK("Rust's std::fs::read through the wraps", files_test_rust_read(at("game/image.bin")) == 11);
    CHECK("Rust's std::fs outside the roots refused", files_test_rust_read(at("outside/secret.txt")) == -EACCES);
    int step = files_test_rust_ops(at("game/cache"));
    if (step) printf("(Rust's step %d failed)\n", step);
    CHECK("Rust's std::fs made, wrote, renamed, listed and removed through the wraps", step == 0);
    printf("checks %d\n", checks);
    return failed;
}
"""


def wraps():
    """LINUX_FILE_WRAPS of builder/crates/build-compile/src/lib.rs: the names the game's links wrap"""
    text = (ROOT / "builder/crates/build-compile/src/lib.rs").read_text(encoding="utf-8")
    m = re.search(r"pub const LINUX_FILE_WRAPS: \[&str; \d+\] = \[(.*?)\];", text, re.S)
    if not m:
        raise SystemExit("FAIL: no LINUX_FILE_WRAPS in build-compile's lib.rs")
    return re.findall(r'"(\w+)"', m.group(1))


# (the calls that open, make, remove or rename by path; each found undefined in an archive the game links is wrapped, or
#  is here with why it is not)
CANDIDATES = {"symlink", "linkat", "symlink", "symlinkat", "mkdtemp", "mkstemps", "mkstemps64", "mkostemps", "mkostemps64",
              "tmpfile", "tmpfile64", "scandir", "scandir64", "nftw", "nftw64", "ftw", "ftw64", "mknod", "mknodat",
              "mkfifo", "mkfifoat", "name_to_handle_at", "open_by_handle_at"}
UNWRAPPED = {
    "symlink": "a hardlink (std::filesystem::create_hard_link): not served, the game makes none",
    "linkat": "as symlink",
    "symlink": "a symlink (std::filesystem::create_symlink): not served, the game makes none",
    "symlinkat": "as symlink",
    "tmpfile": "in the private TMPDIR, a rule",
    "tmpfile64": "as tmpfile",
    "mkdtemp": "in the private TMPDIR, a rule",
    "mkfifo": "a FIFO (Rust's std::os::unix::fs::mkfifo): not served, the game makes none",
    "mkfifoat": "as mkfifo",
}


def link_map(names, archives):
    """The symlink-map check: every file call an archive the game links leaves undefined is wrapped (or named in
    UNWRAPPED with why): what lld's --wrap does not list stays the system's, and Landlock refuses it"""
    nm = shutil.which("llvm-nm") or shutil.which("nm")
    bad, seen = [], set()
    for a in archives:
        out = subprocess.run([nm, "-u", "--format=just-symbols", str(a)], capture_output=True, text=True).stdout
        und = {l.split("@")[0].strip() for l in out.splitlines() if l.strip() and not l.endswith(":")}
        for n in sorted(und & (CANDIDATES | set(names))):
            seen.add(n)
            if n not in names and n not in UNWRAPPED:
                bad.append("%s leaves %s undefined: neither wrapped (LINUX_FILE_WRAPS) nor known" % (Path(a).name, n))
    for b in bad:
        print("FAIL: " + b)
    print("symlink map: %s checked; file calls found: %s" % (", ".join(Path(a).name for a in archives), ", ".join(sorted(seen))))
    return not bad


def main():
    if not sys.platform.startswith("linux"):
        print("SKIP: Linux only")
        return 0
    for tool in ("clang", "ld.lld", "cargo"):
        if not shutil.which(tool):
            print("SKIP: needs %s on PATH" % tool)
            return 0
    names = wraps()
    for n in ("open64", "fopen", "opendir", "rename", "mkstemp"):
        if n not in names:
            raise SystemExit("FAIL: the game's links do not wrap %s" % n)
    target = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target")
    target = target if target.is_absolute() else ROOT / target
    # (the client twice: as a test builds it, and as the game's Rust is built, the game profile: thin LTO, one unit)
    for example, profile in (("files_serve_linux", "dev"), ("files_client_linux", "dev"), ("files_client_linux", "game")):
        built = subprocess.run(["cargo", "build", "--quiet", "-p", "build-core", "--example", example, "--profile", profile],
                               cwd=ROOT, capture_output=True, text=True, errors="replace", timeout=1800)
        if built.returncode:
            raise SystemExit("FAIL: %s did not build:\n%s" % (example, built.stderr[-3000:]))
    server = target / "debug/examples/files_serve_linux"
    clients = {False: target / "debug/examples/libfiles_client_linux.a", True: target / "game/examples/libfiles_client_linux.a"}
    for f in (server, *clients.values()):
        if not f.exists():
            raise SystemExit("FAIL: the built %s is not there" % f)
    failed = False
    # (the static C++ runtime the game's links take, and the game's Rust's standard library as both profiles build it)
    cxx = subprocess.run(["clang", "-print-file-name=libstdc++.a"], capture_output=True, text=True).stdout.strip()
    archives = [p for p in [Path(cxx)] if p.is_file()] + list(clients.values())
    if not link_map(names, archives):
        failed = True
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        (tmp / "bin").mkdir()
        (tmp / "bin/child.c").write_text(CHILD, encoding="utf-8")
        for lto in ([], ["-flto=thin"]):
            child = tmp / "bin" / ("child-lto" if lto else "child")
            subprocess.run(["clang", "-std=gnu11", "-O1", "-Wall", "-Werror", "-fuse-ld=lld", *lto,
                            "-I", str(ROOT / "host"), "-I", str(ROOT / "game"), str(tmp / "bin/child.c"),
                            str(ROOT / "host/hos_file_linux.c"), str(clients[bool(lto)]), "-o", str(child),
                            *["-Wl,--wrap=%s" % n for n in names], "-lpthread", "-ldl", "-lm"],
                           check=True, timeout=300)
            # (the symlink: every call of a wrapped name in the program goes to its wrap; libc's own are libc's)
            nm = subprocess.run(["llvm-nm" if shutil.which("llvm-nm") else "nm", "--undefined-only", str(child)],
                                capture_output=True, text=True).stdout
            if "__wrap_" in nm:
                print("FAIL: a wrap left undefined in the symlink:\n" + nm)
                failed = True
            files = tmp / "files"
            shutil.rmtree(files, ignore_errors=True)
            (files / "game/cache").mkdir(parents=True)
            (files / "outside").mkdir()
            (files / "game/image.bin").write_bytes(b"image bytes")
            (files / "game/language.txt").write_bytes(b"en")
            (files / "outside/secret.txt").write_bytes(b"secret")
            r = subprocess.run([str(server), str(files), str(child), str(files)], capture_output=True, text=True,
                               errors="replace", timeout=120)
            print("%s:\n%s%s" % (child.name, r.stdout, r.stderr[-2000:]))
            if r.returncode == 77:
                print("SKIP: no Landlock in this kernel")
                return 0
            if r.returncode or "FAIL" in r.stdout:
                failed = True
            if (files / "game/language.txt").read_bytes() != b"fr":
                print("FAIL: language.txt was not written in place")
                failed = True
    if failed:
        raise SystemExit("FAIL: the builder's file service on Linux")
    print("PASS: the builder's file service on Linux, through host/hos_file_linux.c and the symlink's wraps")
    return 0


if __name__ == "__main__":
    sys.exit(main())
