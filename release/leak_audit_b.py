#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Independent Leak Audit B for Claysong public releases.

Second-pass auditor that inspects archives for nested forbidden files, checks
high-entropy or unknown magic-byte blobs, verifies GPL-3.0 LICENSE and SPDX
header presence, and verifies ATTRIBUTION.md has zero email addresses.
"""

from __future__ import annotations

import argparse
import base64
import fnmatch
import hashlib
import json
import math
import os
import re
import sys
import tarfile
import zipfile
from collections import Counter
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Dict, List, Optional, Sequence, Tuple

SCRIPT_DIR = Path(__file__).resolve().parent
DEFAULT_MAP_PATH = SCRIPT_DIR / "scrub_map.json"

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

ZIP_ARCHIVE_EXTS = {".zip", ".jar", ".apk", ".aab"}
TAR_ARCHIVE_SUFFIXES = (".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tar.xz")
GAME_DERIVED_LIB_RE = re.compile(
    r"(?:^|/)(?:libclaysong\.so|libgame[^/]*\.so|obj_lifted(?:/|$)|image\.bin)$",
    re.IGNORECASE,
)
MAX_GAME_FREE_SO_BYTES = 64 * 1024 * 1024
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


def _is_branding_allowlisted(rel_posix: str, filename: str) -> bool:
    return any(
        fnmatch.fnmatch(filename.lower(), g.lower())
        or fnmatch.fnmatch(rel_posix.lower(), g.lower())
        for g in BRANDING_ALLOWLIST_GLOBS
    )

# Known-safe binary magic prefixes (images, fonts, compressed standard formats)
KNOWN_SAFE_MAGIC: Tuple[bytes, ...] = (
    b"\x89PNG\r\n\x1a\n",
    b"\xff\xd8\xff",
    b"RIFF",
    b"GIF87a",
    b"GIF89a",
    b"\x00\x01\x00\x00",  # TTF
    b"OTTO",              # OTF
    b"wOF2",              # WOFF2
    b"wOFF",              # WOFF
    b"PK\x03\x04",        # ZIP/JAR/APK
    b"\x1f\x8b",          # GZIP
    b"BZh",               # BZIP2
    b"\xfd7zXZ\x00",      # XZ
    b"\x7fELF",           # ELF (checked separately if unexpected)
    b"ASTCVEC1",          # random ASTC test blocks + reference answers (engine tests, scripts/gen_texdecode_astc_vectors.py)
)

# Game-format magic headers (must never appear in public repos)
FORBIDDEN_MAGIC: Dict[bytes, str] = {
    b"PFS0": "Switch partition filesystem (PFS0)",
    b"HFS0": "Switch hashed filesystem (HFS0)",
    b"NCA3": "Switch encrypted content archive (NCA3)",
    b"NCA2": "Switch encrypted content archive (NCA2)",
    b"Yaz0": "Compressed game archive (Yaz0)",
    b"FRES": "Binary resource archive (BFRES)",
    b"BNTX": "Binary texture container (BNTX)",
    b"SARC": "Game resource archive (SARC)",
}

CODE_EXTENSIONS = {".py", ".kt", ".kts", ".java", ".c", ".cc", ".cpp", ".h", ".hpp", ".sh"}
EMAIL_RE = re.compile(
    r"(?<![A-Za-z0-9._%+-])[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}(?![A-Za-z0-9._%+-])"
)
HIGH_ENTROPY_THRESHOLD = 7.5
HIGH_ENTROPY_MIN_BYTES = 65536


@dataclass
class AuditIssue:
    check: str
    severity: str
    path: str
    detail: str


def _decode_b64(encoded: str) -> str:
    return base64.b64decode(encoded.encode("ascii")).decode("utf-8")


# Without the private map (the public tree) only generic checks run: game file extensions and AI tool names
# (base64 so this file does not flag itself); no term list is published.
PUBLIC_FORBIDDEN_EXTS = {".nup", ".nsp", ".xci", ".nca", ".sav", ".szs", ".bfres", ".bntx"}
PUBLIC_AI_TOOL_NAMES_B64 = ("Y2xhdWRl", "YW50aHJvcGlj", "Z2VtaW5p", "b3BlbmFp", "Y2hhdGdwdA==", "Y29waWxvdA==", "Y29kZXg=")


def _load_public_patterns() -> Dict[str, object]:
    return {
        "public": True,
        "keep_re": None,
        "forbidden_exts": set(PUBLIC_FORBIDDEN_EXTS),
        "name_patterns": [],
        "text_patterns": [re.compile(rf"(?<![A-Za-z]){_decode_b64(e)}(?![A-Za-z])", re.IGNORECASE)
                          for e in PUBLIC_AI_TOOL_NAMES_B64],
    }


def _load_audit_patterns(map_path: Path) -> Dict[str, object]:
    if not map_path.is_file():
        return _load_public_patterns()
    with map_path.open("r", encoding="utf-8") as handle:
        data = json.load(handle)

    forbidden_exts = {ext.lower() for ext in data.get("forbidden_extensions", [])}
    name_patterns: List[re.Pattern[str]] = []
    for item in data.get("game_filenames", []):
        term = _decode_b64(str(item["pattern_b64"]))
        name_patterns.append(re.compile(re.escape(term), re.IGNORECASE))

    text_patterns: List[re.Pattern[str]] = []
    for cat in ("title_words", "franchise_terms", "place_names", "character_names"):
        for item in data.get(cat, []):
            term = _decode_b64(str(item["pattern_b64"]))
            escaped = re.escape(term)
            if item.get("alpha_boundary", False):
                pat = f"(?<![A-Za-z]){escaped}(?![A-Za-z])"
            else:
                pat = escaped
            flags = 0 if item.get("case_sensitive", False) else re.IGNORECASE
            text_patterns.append(re.compile(pat, flags))

    keep = sorted((_decode_b64(str(e)) for e in data.get("branding_keep_b64", [])), key=len, reverse=True)
    keep_re = (
        re.compile(r"(?<![A-Za-z0-9_])(?:" + "|".join(map(re.escape, keep)) + r")(?![A-Za-z0-9_])")
        if keep
        else None
    )
    names = [_decode_b64(str(i["pattern_b64"])) for i in data.get("branding_renames", [])]
    names = [n for n in names if n.isalnum()]  # (the legacy names: the bare-word renames; the URL ones contain them)
    return {
        "keep_re": keep_re,
        "branding_re": re.compile("|".join(map(re.escape, names)), re.IGNORECASE) if names else None,
        "forbidden_exts": forbidden_exts,
        "name_patterns": name_patterns,
        "text_patterns": text_patterns,
    }


def shannon_entropy(data: bytes) -> float:
    if not data:
        return 0.0
    counts = Counter(data)
    total = len(data)
    return -sum((c / total) * math.log2(c / total) for c in counts.values())


def _is_tar_archive(name: str) -> bool:
    lower = name.lower()
    return any(lower.endswith(sfx) for sfx in TAR_ARCHIVE_SUFFIXES)


def _check_nested_member(
    archive_rel: str,
    member_name: str,
    member_bytes: Optional[bytes],
    forbidden_exts: set[str],
    name_patterns: Sequence[re.Pattern[str]],
    text_patterns: Sequence[re.Pattern[str]],
    issues: List[AuditIssue],
    branding_re: Optional[re.Pattern[str]] = None,
) -> None:
    member_path = Path(member_name)
    ext = member_path.suffix.lower()
    full_label = f"{archive_rel}!/{member_name}"

    if ext in forbidden_exts:
        issues.append(
            AuditIssue(
                check="archive_nested_forbidden_ext",
                severity="CRITICAL",
                path=full_label,
                detail=f"Nested forbidden game file extension in archive: {ext}",
            )
        )

    member_posix = member_name.replace("\\", "/")
    if GAME_DERIVED_LIB_RE.search(member_posix):
        issues.append(
            AuditIssue(
                check="game_derived_library",
                severity="CRITICAL",
                path=full_label,
                detail="Release archive bundles a game-derived binary (must be built from player dump, never shipped)",
            )
        )

    if branding_re and member_posix.startswith("lib/") and branding_re.search(member_posix):
        issues.append(
            AuditIssue(
                check="branding_leak",
                severity="HIGH",
                path=full_label,
                detail="Release archive lib/ entry contains legacy pre-rebrand identifier",
            )
        )

    if ext in {".keystore", ".jks", ".p12", ".key"}:
        issues.append(
            AuditIssue(
                check="archive_nested_private_key",
                severity="CRITICAL",
                path=full_label,
                detail=f"Nested private key or keystore in archive: {ext}",
            )
        )

    for pat in name_patterns:
        if pat.search(member_name):
            issues.append(
                AuditIssue(
                    check="archive_nested_forbidden_name",
                    severity="HIGH",
                    path=full_label,
                    detail="Nested archive entry matches forbidden filename pattern",
                )
            )
            break

    if member_bytes:
        for magic, desc in FORBIDDEN_MAGIC.items():
            if member_bytes.startswith(magic):
                issues.append(
                    AuditIssue(
                        check="archive_nested_forbidden_magic",
                        severity="CRITICAL",
                        path=full_label,
                        detail=f"Nested archive entry has forbidden magic header: {desc}",
                    )
                )
                break
        if b"\x00" not in member_bytes[:2048] and len(member_bytes) <= 262144:
            try:
                text = member_bytes.decode("utf-8")
            except UnicodeDecodeError:
                text = ""
            if text:
                for pat in text_patterns:
                    if pat.search(text):
                        issues.append(
                            AuditIssue(
                                check="archive_nested_forbidden_term",
                                severity="CRITICAL",
                                path=full_label,
                                detail="Nested text entry inside archive matches forbidden term",
                            )
                        )
                        break


def _inspect_zip(
    fpath: Path,
    rel_posix: str,
    patterns: Dict[str, object],
    issues: List[AuditIssue],
) -> None:
    forbidden_exts: set[str] = patterns["forbidden_exts"]  # type: ignore[assignment]
    name_patterns: Sequence[re.Pattern[str]] = patterns["name_patterns"]  # type: ignore[assignment]
    text_patterns: Sequence[re.Pattern[str]] = patterns["text_patterns"]  # type: ignore[assignment]

    try:
        with zipfile.ZipFile(fpath, "r") as zf:
            for info in zf.infolist():
                if info.is_dir():
                    continue
                if (
                    info.filename.lower().endswith(".so")
                    and info.file_size > MAX_GAME_FREE_SO_BYTES
                    and not _is_pinned_large_so(zf, info.filename)
                ):
                    issues.append(
                        AuditIssue(
                            check="game_derived_library",
                            severity="CRITICAL",
                            path=f"{rel_posix}!/{info.filename}",
                            detail=f"Release archive bundles oversized native library ({info.file_size} bytes > 64 MB ceiling)",
                        )
                    )
                sample: Optional[bytes] = None
                if info.file_size <= 262144:
                    sample = zf.read(info.filename)
                else:
                    with zf.open(info.filename, "r") as mf:
                        sample = mf.read(4096)
                _check_nested_member(
                    rel_posix,
                    info.filename,
                    sample,
                    forbidden_exts,
                    name_patterns,
                    text_patterns,
                    issues,
                    patterns.get("branding_re"),  # type: ignore[arg-type]
                )
    except zipfile.BadZipFile:
        issues.append(
            AuditIssue(
                check="corrupt_archive",
                severity="MEDIUM",
                path=rel_posix,
                detail="Archive has ZIP extension but failed to open as valid ZIP",
            )
        )


def _inspect_tar(
    fpath: Path,
    rel_posix: str,
    patterns: Dict[str, object],
    issues: List[AuditIssue],
) -> None:
    forbidden_exts: set[str] = patterns["forbidden_exts"]  # type: ignore[assignment]
    name_patterns: Sequence[re.Pattern[str]] = patterns["name_patterns"]  # type: ignore[assignment]
    text_patterns: Sequence[re.Pattern[str]] = patterns["text_patterns"]  # type: ignore[assignment]

    try:
        with tarfile.open(fpath, "r:*") as tf:
            for member in tf.getmembers():
                if not member.isfile():
                    continue
                sample: Optional[bytes] = None
                extracted = tf.extractfile(member)
                if extracted is not None:
                    sample = extracted.read(262144 if member.size <= 262144 else 4096)
                _check_nested_member(
                    rel_posix,
                    member.name,
                    sample,
                    forbidden_exts,
                    name_patterns,
                    text_patterns,
                    issues,
                    patterns.get("branding_re"),  # type: ignore[arg-type]
                )
    except tarfile.TarError:
        issues.append(
            AuditIssue(
                check="corrupt_archive",
                severity="MEDIUM",
                path=rel_posix,
                detail="Archive has TAR extension but failed to open as valid TAR",
            )
        )


def audit_directory(
    target_dir: Path,
    map_path: Path = DEFAULT_MAP_PATH,
    require_license: bool = True,
    require_spdx: bool = True,
    spdx_exempt: Sequence[str] = (),
    require_attribution: bool = False,
) -> Dict[str, object]:
    patterns = _load_audit_patterns(map_path)
    target_dir = target_dir.resolve()
    if target_dir.is_file():
        issues: List[AuditIssue] = []
        rel_posix = target_dir.name
        if GAME_DERIVED_LIB_RE.search(rel_posix):
            issues.append(
                AuditIssue(
                    check="game_derived_library",
                    severity="CRITICAL",
                    path=rel_posix,
                    detail="Game-derived binary detected (must be built from player dump, never shipped)",
                )
            )
        if target_dir.suffix.lower() in ZIP_ARCHIVE_EXTS:
            _inspect_zip(target_dir, rel_posix, patterns, issues)
        return {
            "audit": "leak_audit_b",
            "target": str(target_dir),
            "files_audited": 1,
            "archives_inspected": 1 if target_dir.suffix.lower() in ZIP_ARCHIVE_EXTS else 0,
            "passed": len(issues) == 0,
            "issue_count": len(issues),
            "issues": [asdict(i) for i in issues],
        }
    if not target_dir.is_dir():
        raise FileNotFoundError(f"Target directory does not exist: {target_dir}")

    issues: List[AuditIssue] = []
    files_audited = 0
    archives_inspected = 0
    code_files_checked = 0
    code_files_with_spdx = 0
    license_found = False
    license_is_gpl3 = False
    attribution_files_checked = 0

    for root, dirs, files in os.walk(target_dir):
        dirs[:] = sorted(d for d in dirs if d not in SKIP_DIRS)
        root_path = Path(root)

        for fname in sorted(files):
            if fname in SKIP_FILES:
                continue
            fpath = root_path / fname
            if fpath.is_symlink():
                continue

            files_audited += 1
            rel_posix = fpath.relative_to(target_dir).as_posix()
            ext = fpath.suffix.lower()

            # Check LICENSE files at root
            if root_path == target_dir and fname in ("LICENSE", "LICENSE.txt", "LICENSE.md", "COPYING"):
                license_found = True
                lic_text = fpath.read_text(encoding="utf-8", errors="replace")
                if "GNU GENERAL PUBLIC LICENSE" in lic_text.upper() and "VERSION 3" in lic_text.upper():
                    license_is_gpl3 = True

            # Check ATTRIBUTION.md for zero email addresses
            if fname == "ATTRIBUTION.md":
                attribution_files_checked += 1
                attr_text = fpath.read_text(encoding="utf-8", errors="replace")
                emails = EMAIL_RE.findall(attr_text)
                if emails:
                    issues.append(
                        AuditIssue(
                            check="attribution_email_leak",
                            severity="CRITICAL",
                            path=rel_posix,
                            detail=f"Found {len(emails)} email address(es) in ATTRIBUTION.md",
                        )
                    )

            # Archive inspection
            if ext in ZIP_ARCHIVE_EXTS:
                archives_inspected += 1
                _inspect_zip(fpath, rel_posix, patterns, issues)
                continue
            if _is_tar_archive(fname):
                archives_inspected += 1
                _inspect_tar(fpath, rel_posix, patterns, issues)
                continue

            raw = fpath.read_bytes()

            # Forbidden game magic-byte check
            for magic, desc in FORBIDDEN_MAGIC.items():
                if raw.startswith(magic):
                    issues.append(
                        AuditIssue(
                            check="forbidden_magic_bytes",
                            severity="CRITICAL",
                            path=rel_posix,
                            detail=f"File starts with forbidden game magic bytes: {desc}",
                        )
                    )
                    break

            # High-entropy unknown binary blob check
            is_bin = b"\x00" in raw[:4096]
            if is_bin and len(raw) >= HIGH_ENTROPY_MIN_BYTES:
                has_known_magic = any(raw.startswith(m) for m in KNOWN_SAFE_MAGIC)
                if not has_known_magic:
                    ent = shannon_entropy(raw[:131072])
                    if ent >= HIGH_ENTROPY_THRESHOLD:
                        issues.append(
                            AuditIssue(
                                check="high_entropy_unknown_blob",
                                severity="HIGH",
                                path=rel_posix,
                                detail=(
                                    f"Unknown magic-byte blob ({len(raw)} bytes) "
                                    f"with high entropy ({ent:.2f} bits/byte)"
                                ),
                            )
                        )

            # Branding leak check on non-binary public files (respecting Category E allowlist)
            keep_re = patterns["keep_re"]
            unkept = (lambda t: keep_re.sub("", t)) if keep_re else (lambda t: t)  # type: ignore[union-attr]
            # (public mode: the legacy names kept on purpose are listed only in the private map)
            branding_re = patterns.get("branding_re")
            if branding_re and not is_bin and not _is_branding_allowlisted(rel_posix, fname):
                if branding_re.search(unkept(rel_posix)):  # type: ignore[union-attr]
                    issues.append(
                        AuditIssue(
                            check="branding_leak",
                            severity="HIGH",
                            path=rel_posix,
                            detail="Path contains legacy pre-rebrand identifier",
                        )
                    )
                else:
                    text_body = raw.decode("utf-8", errors="replace")
                    for lineno, line in enumerate(text_body.splitlines(), start=1):
                        if branding_re.search(unkept(line)) and not BRANDING_LINE_ALLOWLIST_RE.search(line):
                            issues.append(
                                AuditIssue(
                                    check="branding_leak",
                                    severity="HIGH",
                                    path=f"{rel_posix}:{lineno}",
                                    detail="Legacy pre-rebrand identifier detected in public source/resource",
                                )
                            )
                            break

            # SPDX header presence on source files
            if (
                require_spdx
                and ext in CODE_EXTENSIONS
                and not is_bin
                and not rel_posix.startswith(tuple(d.rstrip("/") + "/" for d in spdx_exempt))
            ):
                code_files_checked += 1
                head = raw[:1024].decode("utf-8", errors="replace")
                if "SPDX-License-Identifier:" in head:
                    code_files_with_spdx += 1
                else:
                    issues.append(
                        AuditIssue(
                            check="missing_spdx_header",
                            severity="MEDIUM",
                            path=rel_posix,
                            detail="Source file is missing an SPDX-License-Identifier header",
                        )
                    )

    if require_license:
        if not license_found:
            issues.append(
                AuditIssue(
                    check="missing_license_file",
                    severity="HIGH",
                    path="LICENSE",
                    detail="Root GPL-3.0 LICENSE file is missing",
                )
            )
        elif not license_is_gpl3:
            issues.append(
                AuditIssue(
                    check="invalid_license_version",
                    severity="HIGH",
                    path="LICENSE",
                    detail="Root LICENSE file does not declare GNU General Public License Version 3",
                )
            )

    if require_attribution and attribution_files_checked == 0:
        issues.append(
            AuditIssue(
                check="missing_attribution_file",
                severity="HIGH",
                path="ATTRIBUTION.md",
                detail="ATTRIBUTION.md was required but not found",
            )
        )

    return {
        "gate": "leak_audit_b",
        "target": target_dir.as_posix(),
        "files_audited": files_audited,
        "archives_inspected": archives_inspected,
        "code_files_checked": code_files_checked,
        "code_files_with_spdx": code_files_with_spdx,
        "license_found": license_found,
        "license_is_gpl3": license_is_gpl3,
        "attribution_files_checked": attribution_files_checked,
        "passed": len(issues) == 0,
        "issue_count": len(issues),
        "issues": [asdict(i) for i in issues],
    }


def render_markdown_report(report: Dict[str, object]) -> str:
    status = "PASS" if report["passed"] else "FAIL"
    lines = [
        "# Claysong Release Audit B Report",
        "",
        f"- **Status:** {status}",
        f"- **Target:** `{report['target']}`",
        f"- **Files audited:** {report['files_audited']}",
        f"- **Archives inspected:** {report['archives_inspected']}",
        f"- **SPDX headers:** {report['code_files_with_spdx']}/{report['code_files_checked']} source files",
        f"- **GPL-3.0 LICENSE:** {'Present' if report['license_is_gpl3'] else 'Missing or non-GPL-3.0'}",
        f"- **Issues found:** {report['issue_count']}",
        "",
    ]
    if report["issues"]:
        lines.append("## Findings")
        lines.append("")
        lines.append("| Severity | Check | Path | Detail |")
        lines.append("|---|---|---|---|")
        for item in report["issues"]:
            lines.append(
                f"| {item['severity']} | `{item['check']}` | `{item['path']}` | {item['detail']} |"
            )
    else:
        lines.append("All independent Audit B checks passed with zero issues.")
    lines.append("")
    return "\n".join(lines)


def parse_args(argv: Optional[Sequence[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Independent Leak Audit B second-pass verifier for Claysong releases."
    )
    parser.add_argument("target", type=Path, help="Directory to audit.")
    parser.add_argument(
        "--map",
        type=Path,
        default=DEFAULT_MAP_PATH,
        help="Path to scrub_map.json.",
    )
    parser.add_argument(
        "--skip-license-check",
        action="store_true",
        help="Do not require a root GPL-3.0 LICENSE file.",
    )
    parser.add_argument(
        "--skip-spdx-check",
        action="store_true",
        help="Do not require SPDX headers in source files.",
    )
    parser.add_argument(
        "--spdx-exempt",
        action="append",
        default=[],
        metavar="DIR",
        help="Top folder whose files need no SPDX header (engine: upstream files, covered by the root LICENSE).",
    )
    parser.add_argument(
        "--require-attribution",
        action="store_true",
        help="Fail if ATTRIBUTION.md is not present.",
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        default=None,
        help="Optional path to write JSON audit report.",
    )
    parser.add_argument(
        "--md-out",
        type=Path,
        default=None,
        help="Optional path to write Markdown audit report.",
    )
    return parser.parse_args(argv)


def main(argv: Optional[Sequence[str]] = None) -> int:
    args = parse_args(argv)
    report = audit_directory(
        args.target,
        map_path=args.map,
        require_license=not args.skip_license_check,
        require_spdx=not args.skip_spdx_check,
        spdx_exempt=args.spdx_exempt,
        require_attribution=args.require_attribution,
    )

    if args.json_out is not None:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")

    if args.md_out is not None:
        args.md_out.parent.mkdir(parents=True, exist_ok=True)
        args.md_out.write_text(render_markdown_report(report), encoding="utf-8")

    status = "PASS" if report["passed"] else "FAIL"
    print(
        f"[Leak Audit B: {status}] Audited {report['files_audited']} files "
        f"({report['archives_inspected']} archives), issues: {report['issue_count']}"
    )
    for item in report["issues"]:
        print(
            f"  - [{item['severity']}] {item['check']} at {item['path']}: {item['detail']}"
        )

    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
