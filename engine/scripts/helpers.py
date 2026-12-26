"""What the build, SDK and third-party scripts share: the checkout's root, SHA-256 of a file, pinned downloads, archives
(read and unpacked), atomic writes and subprocesses that stop with a clear message. Python's
standard library only.

fetch.py, renhdrum.py, check_third_party.py and longshot_builder.py import it. python -I leaves
scripts/ off sys.path, so each puts its own folder there first. (The release tool, release.py, lives in ClaysongDev/Tooling
and does not import it.)
"""
import hashlib
import io
import os
import subprocess
import sys
import tarfile
import urllib.request
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def urlopen(url, timeout):
    return urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "claysong"}), timeout=timeout)


def read_url(url, timeout=120):
    with urlopen(url, timeout) as r:
        return r.read()


def download(urls, dest, sha256, size=None, timeout=600, tries=1, opener=None, progress=None):
    """The first of urls (one URL or a list) that gives bytes with this SHA-256, into dest through dest.part, which is
    removed whatever happens: True when downloaded, False when dest has those bytes already. A URL whose connection fails
    is asked again, tries times in all; more than size bytes are refused. Raises OSError (no answer) or ValueError (other
    bytes) for the last URL. opener(url, timeout=...): a file-like answer in place of urllib's (the tests);
    progress(bytes so far) after each block."""
    if os.path.isfile(dest) and sha256_file(dest) == sha256:
        return False
    os.makedirs(os.path.dirname(dest) or ".", exist_ok=True)
    part, error = dest + ".part", OSError("no URL")
    for url in [urls] if isinstance(urls, str) else urls:
        for _ in range(tries):
            try:
                _fetch(url, part, sha256, size, timeout, opener or urlopen, progress)
                os.replace(part, dest)
                return True
            except ValueError as e:
                error = e
                break   # (other bytes: asking again gives the same)
            except OSError as e:
                error = OSError("%s: %s" % (url, e))
            finally:
                if os.path.exists(part):
                    os.remove(part)
    raise error


def _fetch(url, part, sha256, size, timeout, opener, progress):
    h, have = hashlib.sha256(), 0
    with opener(url, timeout=timeout) as r, open(part, "wb") as f:
        for block in iter(lambda: r.read(1 << 20), b""):
            have += len(block)
            if size is not None and have > size:
                raise ValueError("%s: larger than the %d bytes pinned" % (url, size))
            h.update(block)
            f.write(block)
            if progress:
                progress(have)
    if h.hexdigest() != sha256:
        raise ValueError("%s: not the file pinned (SHA-256 %s, want %s): not used" % (url, h.hexdigest(), sha256))


def archive_files(source, lead=""):
    """{name less lead: bytes} of the files whose name starts with lead in a zip or a tar (.gz, .xz, .bz2); source is the
    archive's path or its bytes"""
    f = io.BytesIO(source) if isinstance(source, bytes) else open(source, "rb")
    with f:
        if zipfile.is_zipfile(f):
            with zipfile.ZipFile(f) as z:
                return {m.filename[len(lead):]: z.read(m) for m in z.infolist()
                        if not m.is_dir() and m.filename.startswith(lead)}
        f.seek(0)
        with tarfile.open(fileobj=f) as t:
            return {m.name[len(lead):]: t.extractfile(m).read() for m in t.getmembers()
                    if m.isfile() and m.name.startswith(lead)}


def inside_filter(member, dest):
    """tarfile's "data" filter, but a symlink's target resolved from the member's own folder: Python 3.10's and 3.11's
    backports resolved a relative symlink from the destination instead (gh-107845), refusing llvm-mingw's
    `<arch>/include -> ../generic-w64-mingw32/include`. Nothing written or linked outside dest"""
    dest = os.path.realpath(dest)

    def plain(name):
        # (Windows reads a \ as a separator and a : as a drive's or a stream's; build-tools' paths.rs refuses both too)
        return not (name.startswith("/") or "\\" in name or ":" in name)

    def inside(path):
        return os.path.commonpath([dest, path]) == dest

    # (where the member lands, the links already unpacked followed: what a relative symlink is resolved from)
    folder = os.path.realpath(os.path.join(dest, os.path.dirname(member.name)))
    # (and what is written there: through a symlink at its own place too. A symlink member replaces what is there)
    place = folder if member.issym() else os.path.realpath(os.path.join(dest, member.name))
    if not plain(member.name) or ".." in member.name.split("/") or not inside(folder) or not inside(place):
        raise tarfile.OutsideDestinationError(member, member.name)
    if member.issym() or member.islnk():
        target = os.path.join(folder if member.issym() else dest, member.linkname)
        if not plain(member.linkname) or not inside(os.path.realpath(target)):
            raise tarfile.LinkOutsideDestinationError(member, target)
        return member.replace(mode=None if member.issym() else member.mode & 0o755, uid=None, gid=None,
                              uname=None, gname=None, deep=False)
    if not (member.isfile() or member.isdir()):
        raise tarfile.SpecialFileError(member)
    return member.replace(mode=member.mode & 0o755 | (0o600 if member.isfile() else 0o700), uid=None, gid=None,
                          uname=None, gname=None, deep=False)


def extract(archive, folder):
    """A zip's or a tar's members into folder. A tar goes through the "data" filter on Python 3.12 and later, else
    inside_filter (the same rules, with the backports' symlink bug fixed): nothing written outside folder, its links inside
    it kept"""
    if zipfile.is_zipfile(archive):
        with zipfile.ZipFile(archive) as z:
            z.extractall(folder)
        return
    with tarfile.open(archive) as t:
        if sys.version_info >= (3, 12):
            t.extractall(folder, filter="data")
        elif hasattr(tarfile, "data_filter"):
            t.extractall(folder, filter=inside_filter)
        else:
            t.extractall(folder)


def lock_lines(name, system):
    """tools.lock's lines of the tool name for system (one an archive), each (version, sha256, size, prefix, urls): Rust's
    rustc, cargo and standard library are three. For what must run before there is a build-tools program (builder/crates/
    build-tools, the lock's reader); SystemExit when there is none"""
    found = []
    with open(os.path.join(ROOT, "tools.lock"), encoding="utf-8") as f:
        for line in f:
            w = line.split()
            if len(w) >= 9 and w[0] == "tool" and (w[1], w[3]) == (name, system):
                found.append((w[2], w[4], int(w[5]), w[7], w[8:]))
    if not found:
        raise SystemExit("tools.lock has no %s line for %s" % (name, system))
    return found


def write_text(path, text):
    """text into path as UTF-8 with \\n line ends, through path.new: never a half-written file"""
    with open(path + ".new", "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    os.replace(path + ".new", path)


def run(cmd, what=None, cwd=None):
    """cmd's standard output (text). SystemExit naming what (default: the program) with its exit status and its output
    when it fails, or with the reason when it cannot start"""
    what = what or os.path.basename(str(cmd[0]))
    try:
        r = subprocess.run([str(c) for c in cmd], cwd=cwd, capture_output=True)
    except OSError as e:
        raise SystemExit("%s: %s" % (what, e))
    if r.returncode:
        raise SystemExit("%s failed (%d)\n%s%s" % (what, r.returncode, r.stdout.decode("utf-8", "replace"),
                                                   r.stderr.decode("utf-8", "replace")))
    return r.stdout.decode("utf-8", "replace")


def through_symlink(folder, rel):
    """The first folder of rel (a relative path with /, under folder) that is a symlink already there, or None.
    An unpacker writes nothing whose path goes through a symlink it wrote (a/b -> .., then a/b/c -> .. escapes), nor over
    a path that is there already (a symlink there would be written through)"""
    parts = rel.split("/")
    for i in range(1, len(parts) + 1):
        p = os.path.join(folder, *parts[:i])
        if os.path.islink(p):
            return "/".join(parts[:i])
    return None
