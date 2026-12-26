#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Independent Leak Gate A for Claysong public releases.

Fast deterministic scanner for forbidden title/franchise/place/character terms,
game file extensions, large unknown binary blobs, personal paths, private keys,
em dashes, and AI attribution strings.

Two modes. With the private map (scrub_map.json next to this file, or --map) every check runs, the map's banned
terms included. Without it (the public tree, where the map is not published) only the generic checks run: personal
paths, keys, game file extensions and game-derived binaries, unknown large binaries, em dashes and AI tool names.
"""

from __future__ import annotations

import argparse
import base64
import codecs
import fnmatch
import hashlib
import json
import os
import re
import sys
import unicodedata
import zipfile
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Dict, List, Optional, Sequence, Tuple

SCRIPT_DIR = Path(__file__).resolve().parent
DEFAULT_MAP_PATH = SCRIPT_DIR / "scrub_map.json"
TERM_CATEGORIES = (
    "title_words",
    "franchise_terms",
    "place_names",
    "character_names",
    "ai_tool_names",
)
# No per-path exemption (term_keep) ever applies to these.
NO_KEEP_CATEGORIES = {"ai_tool_names", "ai_attribution"}
# Files that hold or decode the private dictionary: never in a published tree. With the map, also the file names of
# its export_exclude_globs entries under release/ (the private tools).
PRIVATE_DICTIONARY_FILES = {"scrub_map.json"}
KANA = "\u30a0-\u30fa\u30fc-\u30ff"  # katakana, without the middle dot that joins two names
COMBINING_MARK_RE = re.compile("[\u0300-\u036f]")
# Public mode: AI tool names as whole words (base64 so this file does not flag itself) and the generic settings.
PUBLIC_AI_TOOL_NAMES_B64 = ("Y2xhdWRl", "YW50aHJvcGlj", "Z2VtaW5p", "b3BlbmFp", "Y2hhdGdwdA==", "Y29waWxvdA==", "Y29kZXg=")
PUBLIC_SETTINGS: Dict[str, object] = {
    "forbidden_extensions": [".nup", ".nsp", ".xci", ".nca", ".sav", ".szs", ".bfres", ".bntx"],
    "binary_allowlist_globs": ["*.ttf", "*.otf", "*.woff2", "*.png", "*.webp", "*.svg",
                               "claysong-android-publicDist-release.apk"],
    "max_unknown_binary_bytes": 524288,
    "pem_literal_allowlist_globs": ["game/crates/modtool/src/cmd/publish.rs", "engine/game/crates/modtool/src/cmd/publish.rs"],
    "home_path_fixture_names": ["ANA", "Ana", "J", "JOHNSM", "PLAYER", "a", "al", "alice", "alice-x", "alice2", "ana",
                                "ana2", "ann", "bob", "deck", "i", "jerome", "me", "p", "player", "private-user", "someone",
                                "tester-fixture", "u", "x", "you"],
}

SKIP_DIRS = {
    ".git",
    ".hg",
    ".svn",
    "__pycache__",
    ".pytest_cache",
    ".gradle",
    "build",
    "jniLibs",
    "dist",
}

SKIP_FILES = {"local.properties"}

PRIVATE_KEY_EXTENSIONS = {".keystore", ".jks", ".p12", ".pfx", ".key"}
PRIVATE_KEY_RE = re.compile(
    r"-----" + r"BEGIN (?:[A-Z0-9 ]+ )?PRIVATE" + r" KEY-----"
)
PERSONAL_PATH_RE = re.compile(
    r"(?:" + r"/" + r"home/|" + r"/" + r"Users/|[A-Za-z]:\\Users\\)([A-Za-z0-9._-]+)"
)
EM_DASH_CHAR = "\u2014"
GAME_DERIVED_LIB_RE = re.compile(
    r"(?:^|/)(?:libclaysong\.so|libgame[^/]*\.so|obj_lifted(?:/|$)|image\.bin)$",
    re.IGNORECASE,
)
MAX_GAME_FREE_SO_BYTES = 64 * 1024 * 1024  # 64 MB ceiling for any game-free native library
# The one native library allowed over the ceiling: the on-phone compiler (LLVM), by its exact bytes. Update the hash with
# the natives tarball; any other large library, or other bytes under this name, still fails.
PINNED_LARGE_SO_SHA256 = {"lib/arm64-v8a/libllvm_exec.so": "c8148cfac1b35859fb189c4338850a735f424827db1be23400c47f68fe5bafb9"}


def _is_pinned_large_so(zf: zipfile.ZipFile, member: str) -> bool:
    want = PINNED_LARGE_SO_SHA256.get(member)
    if want is None:
        return False
    digest = hashlib.sha256()
    with zf.open(member, "r") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest() == want


BRANDING_ALLOWLIST_GLOBS: Tuple[str, ...] = (
    "ATTRIBUTION.md",
    "CONTRIBUTORS.md",
    "GPL-COMPLIANCE.md",
    "THIRD_PARTY_NOTICES.md",
    "PROVENANCE.md",
    "PROVENANCE.txt",
    "LICENSE-*",
    "licenses/*",
    "generate_attribution.py",
    "RELEASE-CHECKLIST.md",
    "LICENSE",
    "LICENSE.*",
    "COPYING",
    "NOTICE",
    "test_*.py",
    "*Test.kt",
    "ShaderCacheManager.kt",
)
BRANDING_LINE_ALLOWLIST_RE = re.compile(
    r"(?:SPDX-License-Identifier:|Copyright\s*\(|ATTRIBUTION\.md)",
    re.IGNORECASE,
)


@dataclass
class Finding:
    rule: str
    severity: str
    path: str
    line: Optional[int]
    detail: str


def _decode_b64(encoded: str) -> str:
    return base64.b64decode(encoded.encode("ascii")).decode("utf-8")


def fold(text: str) -> str:
    """Compatibility forms and accents folded (accented or full-width letters match the plain ones); kana keep their marks."""
    return unicodedata.normalize("NFC", COMBINING_MARK_RE.sub("", unicodedata.normalize("NFKD", text)))


def _term_regex(item: Dict[str, object], term: str) -> re.Pattern[str]:
    pat = re.escape(fold(term))
    if item.get("token_boundary", False):
        pat = f"(?<![A-Za-z0-9_]){pat}(?![A-Za-z0-9_])"
    elif item.get("alpha_boundary", False):
        pat = f"(?<![A-Za-z]){pat}(?![A-Za-z])"
    if item.get("kana_boundary", False):
        pat = f"(?<![{KANA}]){pat}(?![{KANA}])"
    if item.get("not_followed_by"):
        pat += f"(?!{re.escape(str(item['not_followed_by']))})"
    return re.compile(pat, 0 if item.get("case_sensitive", False) else re.IGNORECASE)


class RegexTerms:
    """Private mode: the map's patterns. kept: the term_keep patterns of the file's path."""

    def __init__(self, rules: List[Tuple[str, re.Pattern[str]]]) -> None:
        self.rules = rules

    def hit(self, line: str, kept: Sequence[re.Pattern[str]]) -> Optional[str]:
        stripped = line
        for pat in kept:
            stripped = pat.sub("", stripped)
        for cat, pat in self.rules:
            if pat.search(line if cat in NO_KEEP_CATEGORIES else stripped):
                return cat
        return None


def _gate_only_categories(data: Dict[str, object]) -> Tuple[str, ...]:
    """The map's other term lists that only the gates use: entries with a pattern and no replacement or path."""
    return tuple(
        k for k, v in data.items()
        if k not in TERM_CATEGORIES and isinstance(v, list) and v and all(
            isinstance(i, dict) and "pattern_b64" in i and not ({"replacement", "path_glob"} & i.keys()) for i in v)
    )


def branding_regex(data: Dict[str, object]) -> Optional[re.Pattern[str]]:
    """The legacy names: the map's branding renames that are bare words (the URL ones contain them)."""
    names = [_decode_b64(str(i["pattern_b64"])) for i in data.get("branding_renames", [])]  # type: ignore[union-attr]
    names = [n for n in names if n.isalnum()]
    return re.compile("|".join(map(re.escape, names)), re.IGNORECASE) if names else None


def private_tool_files(data: Dict[str, object]) -> set:
    """File names of the private tools: the map's export_exclude_globs entries under release/ without a wildcard."""
    return {
        g.rsplit("/", 1)[-1] for g in data.get("export_exclude_globs", [])  # type: ignore[union-attr]
        if g.startswith("release/") and not any(c in g for c in "*?[")
    }


def _load_rules(map_path: Path) -> Dict[str, object]:
    """Private mode with the map; public mode (generic checks only) when the map is absent."""
    public = not map_path.is_file()
    if public:
        data: Dict[str, object] = dict(PUBLIC_SETTINGS)
    else:
        with map_path.open("r", encoding="utf-8") as handle:
            data = json.load(handle)

    filename_rules: List[object] = []
    ai_rules: List[re.Pattern[str]] = []
    term_keep: List[Tuple[str, object]] = []
    if public:
        matcher = RegexTerms([
            ("ai_tool_names", re.compile(rf"(?<![A-Za-z]){_decode_b64(e)}(?![A-Za-z])", re.IGNORECASE))
            for e in PUBLIC_AI_TOOL_NAMES_B64
        ])
    else:
        matcher = RegexTerms([
            (cat, _term_regex(item, _decode_b64(str(item["pattern_b64"]))))
            for cat in TERM_CATEGORIES + _gate_only_categories(data) for item in data.get(cat, [])  # type: ignore[union-attr]
        ])
        for item in data.get("game_filenames", []):  # type: ignore[union-attr]
            filename_rules.append(re.compile(re.escape(_decode_b64(str(item["pattern_b64"]))), re.IGNORECASE))
        for enc in data.get("ai_attribution_b64", []):  # type: ignore[union-attr]
            ai_rules.append(re.compile(re.escape(fold(_decode_b64(str(enc)))), re.IGNORECASE))
        term_keep = [
            (str(item["path_glob"]), re.compile(re.escape(fold(_decode_b64(str(item["pattern_b64"])))), re.IGNORECASE))
            for item in data.get("term_keep", [])  # type: ignore[union-attr]
        ]

    keep = sorted((_decode_b64(str(e)) for e in data.get("branding_keep_b64", [])), key=len, reverse=True)
    keep_re = (
        re.compile(r"(?<![A-Za-z0-9_])(?:" + "|".join(map(re.escape, keep)) + r")(?![A-Za-z0-9_])")
        if keep
        else None
    )
    return {
        "mode": "public" if public else "private",
        "check_branding": not public,  # (the legacy names kept on purpose are listed in the map)
        "branding_re": None if public else branding_regex(data),
        "private_files": PRIVATE_DICTIONARY_FILES | (set() if public else private_tool_files(data)),
        "keep_re": keep_re,
        "term_keep": term_keep,
        "pem_literal_globs": list(data.get("pem_literal_allowlist_globs", [])),
        "home_fixture_names": set(data.get("home_path_fixture_names", [])),
        "matcher": matcher,
        "filename_rules": filename_rules,
        "ai_rules": ai_rules,
        "forbidden_extensions": {
            ext.lower() for ext in data.get("forbidden_extensions", [])
        },
        "binary_allowlist_globs": list(data.get("binary_allowlist_globs", [])),
        "max_unknown_binary_bytes": int(data.get("max_unknown_binary_bytes", 524288)),
    }


def _is_binary_sample(sample: bytes) -> bool:
    if b"\x00" in sample:
        return True
    try:
        # final=False: a sample cut inside a multi-byte character (Japanese text) is still text
        codecs.getincrementaldecoder("utf-8")().decode(sample, final=False)
        return False
    except UnicodeDecodeError:
        return True


def _matches_allowlist(rel_posix: str, filename: str, globs: Sequence[str]) -> bool:
    return any(
        fnmatch.fnmatch(filename.lower(), g.lower())
        or fnmatch.fnmatch(rel_posix.lower(), g.lower())
        for g in globs
    )


def _is_branding_allowlisted(rel_posix: str, filename: str) -> bool:
    return _matches_allowlist(rel_posix, filename, BRANDING_ALLOWLIST_GLOBS)


def _check_apk_or_zip_game_libs(
    fpath: Path, rel_posix: str, findings: List[Finding], branding_re: Optional[re.Pattern[str]] = None
) -> None:
    if fpath.suffix.lower() not in {".apk", ".aab", ".zip"}:
        return
    try:
        with zipfile.ZipFile(fpath, "r") as zf:
            for info in zf.infolist():
                if info.is_dir():
                    continue
                member = info.filename.replace("\\", "/")
                if GAME_DERIVED_LIB_RE.search(member):
                    findings.append(
                        Finding(
                            rule="game_derived_library",
                            severity="CRITICAL",
                            path=f"{rel_posix}!/{member}",
                            line=None,
                            detail="Release archive bundles a game-derived binary (must be built from player dump, never shipped)",
                        )
                    )
                elif (
                    member.lower().endswith(".so")
                    and info.file_size > MAX_GAME_FREE_SO_BYTES
                    and not _is_pinned_large_so(zf, info.filename)
                ):
                    findings.append(
                        Finding(
                            rule="game_derived_library",
                            severity="CRITICAL",
                            path=f"{rel_posix}!/{member}",
                            line=None,
                            detail=f"Release archive bundles oversized native library ({info.file_size} bytes > 64 MB ceiling)",
                        )
                    )
                if branding_re and member.startswith("lib/") and branding_re.search(member):
                    findings.append(
                        Finding(
                            rule="branding_leak",
                            severity="HIGH",
                            path=f"{rel_posix}!/{member}",
                            line=None,
                            detail="Release archive lib/ entry contains legacy pre-rebrand identifier",
                        )
                    )
    except zipfile.BadZipFile:
        findings.append(
            Finding(
                rule="corrupt_archive",
                severity="HIGH",
                path=rel_posix,
                line=None,
                detail="Archive is corrupt and could not be scanned for game-derived libraries",
            )
        )


def scan_directory(
    target_dir: Path,
    map_path: Path = DEFAULT_MAP_PATH,

) -> Dict[str, object]:
    target_dir = target_dir.resolve()
    rules = _load_rules(map_path)
    branding_re: Optional[re.Pattern[str]] = rules["branding_re"]  # type: ignore[assignment]
    if target_dir.is_file():
        findings: List[Finding] = []
        rel_posix = target_dir.name
        if GAME_DERIVED_LIB_RE.search(rel_posix):
            findings.append(
                Finding(
                    rule="game_derived_library",
                    severity="CRITICAL",
                    path=rel_posix,
                    line=None,
                    detail="Game-derived binary detected (must be built from player dump, never shipped)",
                )
            )
        _check_apk_or_zip_game_libs(target_dir, rel_posix, findings, branding_re)
        return {
            "gate": "leak_scan_a",
            "target": str(target_dir),
            "files_scanned": 1,
            "passed": len(findings) == 0,
            "finding_count": len(findings),
            "findings": [asdict(f) for f in findings],
        }
    matcher = rules["matcher"]
    filename_rules: List[re.Pattern[str]] = rules["filename_rules"]  # type: ignore[assignment]
    ai_rules: List[re.Pattern[str]] = rules["ai_rules"]  # type: ignore[assignment]
    forbidden_exts: set[str] = rules["forbidden_extensions"]  # type: ignore[assignment]
    allowlist_globs: List[str] = rules["binary_allowlist_globs"]  # type: ignore[assignment]
    max_binary_bytes: int = rules["max_unknown_binary_bytes"]  # type: ignore[assignment]
    keep_re: Optional[re.Pattern[str]] = rules["keep_re"]  # type: ignore[assignment]
    term_keep: List[Tuple[str, object]] = rules["term_keep"]  # type: ignore[assignment]
    pem_literal_globs: List[str] = rules["pem_literal_globs"]  # type: ignore[assignment]
    home_fixture_names: set[str] = rules["home_fixture_names"]  # type: ignore[assignment]

    target_dir = target_dir.resolve()
    if not target_dir.is_dir():
        raise FileNotFoundError(f"Target directory does not exist: {target_dir}")

    findings: List[Finding] = []
    files_scanned = 0

    for root, dirs, files in os.walk(target_dir):
        dirs[:] = sorted(d for d in dirs if d not in SKIP_DIRS)
        root_path = Path(root)

        for fname in sorted(files):
            if fname in SKIP_FILES:
                continue
            fpath = root_path / fname
            if fpath.is_symlink():
                continue

            files_scanned += 1
            rel_posix = fpath.relative_to(target_dir).as_posix()
            ext = fpath.suffix.lower()

            if fname in rules["private_files"]:  # type: ignore[operator]
                findings.append(
                    Finding(
                        rule="private_dictionary_file",
                        severity="CRITICAL",
                        path=rel_posix,
                        line=None,
                        detail="File holds or decodes the private term dictionary (never published)",
                    )
                )

            if ext in forbidden_exts:
                findings.append(
                    Finding(
                        rule="forbidden_extension",
                        severity="CRITICAL",
                        path=rel_posix,
                        line=None,
                        detail=f"Forbidden game file extension detected: {ext}",
                    )
                )

            if GAME_DERIVED_LIB_RE.search(rel_posix):
                findings.append(
                    Finding(
                        rule="game_derived_library",
                        severity="CRITICAL",
                        path=rel_posix,
                        line=None,
                        detail="Game-derived binary detected in release tree (must be built from player dump, never shipped)",
                    )
                )

            _check_apk_or_zip_game_libs(fpath, rel_posix, findings, branding_re)

            if ext in PRIVATE_KEY_EXTENSIONS:
                findings.append(
                    Finding(
                        rule="private_key_file",
                        severity="CRITICAL",
                        path=rel_posix,
                        line=None,
                        detail=f"Private key or keystore file detected: {ext}",
                    )
                )

            for fn_re in filename_rules:
                if fn_re.search(rel_posix):
                    findings.append(
                        Finding(
                            rule="forbidden_filename",
                            severity="HIGH",
                            path=rel_posix,
                            line=None,
                            detail="Path matches forbidden game filename pattern",
                        )
                    )
                    break

            size = fpath.stat().st_size
            with fpath.open("rb") as handle:
                sample = handle.read(8192)

            is_bin = _is_binary_sample(sample)
            if is_bin:
                if size > max_binary_bytes and not _matches_allowlist(
                    rel_posix, fname, allowlist_globs
                ):
                    findings.append(
                        Finding(
                            rule="large_unknown_binary",
                            severity="HIGH",
                            path=rel_posix,
                            line=None,
                            detail=(
                                f"Unknown binary blob ({size} bytes) exceeds "
                                f"limit ({max_binary_bytes} bytes)"
                            ),
                        )
                    )
                continue

            # Text file checks
            branding_allowlisted = not rules["check_branding"] or _is_branding_allowlisted(rel_posix, fname)
            kept_terms = [pat for glob, pat in term_keep if fnmatch.fnmatch(rel_posix, glob)]
            pem_literal_ok = _matches_allowlist(rel_posix, fname, pem_literal_globs)
            path_for_brand = keep_re.sub("", rel_posix) if keep_re else rel_posix
            if not branding_allowlisted and branding_re and branding_re.search(path_for_brand):
                findings.append(
                    Finding(
                        rule="branding_leak",
                        severity="HIGH",
                        path=rel_posix,
                        line=None,
                        detail="Path contains legacy pre-rebrand identifier",
                    )
                )
            text = fpath.read_text(encoding="utf-8", errors="replace")
            for lineno, line in enumerate(text.splitlines(), start=1):
                brand_line = keep_re.sub("", line) if keep_re else line
                folded = fold(line)
                if (
                    not branding_allowlisted
                    and branding_re
                    and branding_re.search(brand_line)
                    and not BRANDING_LINE_ALLOWLIST_RE.search(line)
                ):
                    findings.append(
                        Finding(
                            rule="branding_leak",
                            severity="HIGH",
                            path=rel_posix,
                            line=lineno,
                            detail="Legacy pre-rebrand identifier detected in public source/resource",
                        )
                    )
                cat = matcher.hit(folded, kept_terms)  # type: ignore[attr-defined]
                if cat == "ai_attribution":
                    findings.append(
                        Finding(rule="ai_attribution", severity="HIGH", path=rel_posix, line=lineno,
                                detail="AI attribution string detected")
                    )
                elif cat:
                    findings.append(
                        Finding(
                            rule=f"forbidden_term:{cat}",
                            severity="CRITICAL",
                            path=rel_posix,
                            line=lineno,
                            detail=f"Matched encoded {cat} pattern",
                        )
                    )

                if any(
                    m.group(1).rstrip(".") not in home_fixture_names
                    for m in PERSONAL_PATH_RE.finditer(line)
                ):
                    findings.append(
                        Finding(
                            rule="personal_path",
                            severity="HIGH",
                            path=rel_posix,
                            line=lineno,
                            detail="Personal home directory path detected",
                        )
                    )

                if PRIVATE_KEY_RE.search(line) and not pem_literal_ok:
                    findings.append(
                        Finding(
                            rule="private_key_material",
                            severity="CRITICAL",
                            path=rel_posix,
                            line=lineno,
                            detail="PEM private key header detected",
                        )
                    )

                if EM_DASH_CHAR in line:
                    findings.append(
                        Finding(
                            rule="em_dash",
                            severity="MEDIUM",
                            path=rel_posix,
                            line=lineno,
                            detail="Unicode em dash (U+2014) detected",
                        )
                    )

                for ai_re in ai_rules:
                    if ai_re.search(folded):
                        findings.append(
                            Finding(
                                rule="ai_attribution",
                                severity="HIGH",
                                path=rel_posix,
                                line=lineno,
                                detail="AI attribution string detected",
                            )
                        )
                        break

    return {
        "gate": "leak_scan_a",
        "mode": rules["mode"],
        "target": target_dir.as_posix(),
        "files_scanned": files_scanned,
        "passed": len(findings) == 0,
        "finding_count": len(findings),
        "findings": [asdict(f) for f in findings],
    }


def parse_args(argv: Optional[Sequence[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Independent Leak Gate A scanner for Claysong releases."
    )
    parser.add_argument(
        "target",
        type=Path,
        help="Directory to scan.",
    )
    parser.add_argument(
        "--map",
        type=Path,
        default=DEFAULT_MAP_PATH,
        help="Path to scrub_map.json.",
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        default=None,
        help="Optional path to write structured JSON report.",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Print structured JSON report to stdout.",
    )
    return parser.parse_args(argv)


def main(argv: Optional[Sequence[str]] = None) -> int:
    args = parse_args(argv)
    report = scan_directory(args.target, map_path=args.map)

    if args.json_out is not None:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")

    if args.json:
        print(json.dumps(report, indent=2))
    else:
        status = "PASS" if report["passed"] else "FAIL"
        print(
            f"[Leak Gate A: {status}] ({report.get('mode', 'archive')} terms) Scanned {report['files_scanned']} files, "
            f"findings: {report['finding_count']}"
        )
        for item in report["findings"]:
            loc = f"{item['path']}:{item['line']}" if item["line"] else item["path"]
            print(f"  - [{item['severity']}] {item['rule']} at {loc}: {item['detail']}")

    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
