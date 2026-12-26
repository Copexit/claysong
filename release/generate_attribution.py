#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Generate release/ATTRIBUTION.md from local upstream git logs (read-only).

Collects and deduplicates contributor display names/handles from upstream
repositories without any email addresses, filters automated bot accounts,
and preserves third-party component credits.
"""

from __future__ import annotations

import argparse
import base64
import json
import re
import subprocess
import sys
from pathlib import Path
from typing import Dict, Iterable, List, Optional, Sequence, Tuple

SCRIPT_DIR = Path(__file__).resolve().parent
DEFAULT_OUT_PATH = SCRIPT_DIR / "ATTRIBUTION.md"
DEFAULT_MAP_PATH = SCRIPT_DIR / "scrub_map.json"

# The upstream projects; each one's git clone is <src root>/<name> unless --repo NAME=DIR says otherwise.
UPSTREAM_REPOS: Tuple[str, ...] = ("Hookshot", "Longshot", "HeyListen", "ARM_Linux_Longshot")

THIRD_PARTY_CREDITS: Tuple[Tuple[str, str, str], ...] = (
    ("suyu", "GPL-3.0-or-later", "Upstream emulation and shader architecture foundations"),
    ("eden", "GPL-3.0-or-later", "Graphics, Android platform, and GPU driver integration work"),
    ("sirit", "BSD-3-Clause (every source file); folder license files AGPL-3.0 and GPL-3.0 (Eden fork), treated as AGPL-3.0", "SPIR-V shader emitter, see the License Notes below"),
    ("AMD FidelityFX (FSR API headers, FSR 3.1 GPU sources)", "MIT (the AMD SDK licence lists these files under its MIT section)", "Spatial and temporal upscaling passes"),
    ("Qualcomm SGSR", "BSD-3-Clause", "Snapdragon Game Super Resolution mobile upscaling"),
    ("libadrenotools", "BSD-2-Clause", "Adreno custom Vulkan driver loading on Android"),
    ("Mesa / Turnip", "MIT", "Open-source Vulkan driver for Qualcomm Adreno GPUs"),
    ("SDL2", "Zlib", "Cross-platform input, windowing, and gamepad support"),
    ("Noto Fonts", "OFL-1.1", "Open-license UI typography"),
)

EMAIL_RE = re.compile(
    r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}"
)
ANGLE_BRACKET_RE = re.compile(r"<[^>]*>")
EM_DASH = "\u2014"

# Exact automated bot / non-human author names to exclude (base64 encoded for AI names)
EXCLUDED_EXACT_LOWER = {
    "dependabot[bot]",
    "dependabot-preview[bot]",
    "github-actions[bot]",
    "renovate[bot]",
    "pre-commit-ci[bot]",
    "root",
    "unknown",
    base64.b64decode(b"Y2xhdWRl").decode("ascii"),
    base64.b64decode(b"Y29waWxvdA==").decode("ascii"),
    base64.b64decode(b"Y2hhdGdwdA==").decode("ascii"),
    base64.b64decode(b"Z2VtaW5p").decode("ascii"),
    base64.b64decode(b"Y29kZXg=").decode("ascii"),
    base64.b64decode(b"b3BlbmFp").decode("ascii"),
    base64.b64decode(b"YW50aHJvcGlj").decode("ascii"),
}


def _load_forbidden_term_patterns(map_path: Path) -> List[re.Pattern[str]]:
    if not map_path.is_file():
        return []
    data = json.loads(map_path.read_text(encoding="utf-8"))
    patterns: List[re.Pattern[str]] = []
    for cat in ("title_words", "franchise_terms", "place_names", "character_names"):
        for item in data.get(cat, []):
            term = base64.b64decode(str(item["pattern_b64"]).encode("ascii")).decode("utf-8")
            escaped = re.escape(term)
            if item.get("alpha_boundary", False):
                pat = f"(?<![A-Za-z]){escaped}(?![A-Za-z])"
            else:
                pat = escaped
            flags = 0 if item.get("case_sensitive", False) else re.IGNORECASE
            patterns.append(re.compile(pat, flags))
    for enc in data.get("ai_attribution_b64", []):
        term = base64.b64decode(str(enc).encode("ascii")).decode("utf-8")
        patterns.append(re.compile(re.escape(term), re.IGNORECASE))
    return patterns


def read_git_authors(repo_path: Path) -> List[str]:
    """Read author display names from a local git repo (read-only)."""
    if not repo_path.exists():
        return []
    git_marker = repo_path / ".git"
    if not git_marker.exists():
        return []
    try:
        proc = subprocess.run(
            ["git", "-C", str(repo_path), "log", "--format=%aN"],
            capture_output=True,
            text=True,
            check=False,
        )
    except OSError:
        return []
    if proc.returncode != 0:
        return []
    return [line.strip() for line in proc.stdout.splitlines() if line.strip()]


def sanitize_author_name(
    raw: str, forbidden_patterns: Sequence[re.Pattern[str]]
) -> Optional[str]:
    cleaned = ANGLE_BRACKET_RE.sub("", raw)
    cleaned = EMAIL_RE.sub("", cleaned)
    cleaned = cleaned.replace(EM_DASH, "-")
    cleaned = " ".join(cleaned.split()).strip(" ,;-")
    if not cleaned:
        return None
    if "@" in cleaned:
        # Strip any residual malformed email-like token.
        parts = [p for p in cleaned.split() if "@" not in p]
        cleaned = " ".join(parts).strip(" ,;-")
        if not cleaned:
            return None
    lower = cleaned.lower()
    if lower in EXCLUDED_EXACT_LOWER or lower.endswith("[bot]"):
        return None
    for pat in forbidden_patterns:
        if pat.search(cleaned):
            return None
    return cleaned


def deduplicate_authors(
    names: Iterable[str], forbidden_patterns: Sequence[re.Pattern[str]]
) -> List[str]:
    chosen: Dict[str, str] = {}
    for raw in names:
        clean = sanitize_author_name(raw, forbidden_patterns)
        if not clean:
            continue
        key = clean.casefold()
        existing = chosen.get(key)
        if existing is None:
            chosen[key] = clean
        else:
            # Prefer mixed-case over all-lowercase when deduplicating.
            if existing.islower() and not clean.islower():
                chosen[key] = clean
    return sorted(chosen.values(), key=lambda s: s.casefold())


LICENSE_NOTES: List[str] = [
    '## License Notes',
    '',
    '- sirit (`gpu/vk/sirit/` in the engine source): every source file is BSD-3-Clause (sirit 2019), while the folder',
    "  carries the AGPL-3.0 (`LICENSE`) and GPL-3.0 (`LICENSE.txt`) files of Eden's fork. The release treats the folder",
    '  as AGPL-3.0, the strictest reading. GPL-3.0 section 13 allows combining GPL-3.0 code with AGPL-3.0 code, so the',
    '  whole distribution stays GPL-3.0-or-later. Consequences: the AGPL-3.0 text ships with the source and the APK',
    '  (`licenses/sirit-AGPL-3.0.txt`), the sirit part keeps its AGPL-3.0 terms, including section 13 (offering the',
    '  source to users who interact with a modified version over a network; Claysong has no such network service),',
    '  and no part of the distribution may be GPL-2.0-only.',
    "- AMD FidelityFX: `third_party/fidelityfx/LICENSE.md` is AMD's SDK licence. Its binary-only terms cover the SDK's",
    '  other files; the four vendored headers (`ffx_api.h`, `ffx_api_types.h`, `vk/ffx_api_vk.h`, `ffx_upscale.h`) are',
    '  listed in its MIT section and carry the MIT header. `third_party/fidelityfx-sdk/` is MIT (`LICENSE.txt`).',
    '- Prebuilt native libraries (Turnip, libadrenotools, libc++): `licenses/PROVENANCE.md`.',
    '',
]


def generate_attribution_markdown(
    src_root: Path,
    map_path: Path = DEFAULT_MAP_PATH,
    repo_dirs: Optional[Dict[str, Path]] = None,
) -> Tuple[str, int, Dict[str, int]]:
    forbidden_patterns = _load_forbidden_term_patterns(map_path)
    all_raw: List[str] = []
    per_repo_counts: Dict[str, int] = {}

    for label in UPSTREAM_REPOS:
        repo_path = (repo_dirs or {}).get(label, src_root / label)
        authors = read_git_authors(repo_path)
        repo_dedup = deduplicate_authors(authors, forbidden_patterns)
        per_repo_counts[label] = len(repo_dedup)
        all_raw.extend(authors)

    deduped = deduplicate_authors(all_raw, forbidden_patterns)

    lines: List[str] = [
        "# Claysong Attribution and Upstream Credits",
        "",
        "Claysong is an Android native recompilation launcher and runtime packaging for a",
        "time-travelling fantasy adventure with a magic clay flute. It is distributed under",
        "the GNU General Public License v3.0 or later (GPL-3.0-or-later).",
        "",
        "## Thank You to Upstream Projects",
        "",
        "Claysong builds directly on the remarkable engineering work of the upstream",
        "recompilation and open-source graphics communities, especially Hookshot, Longshot,",
        "HeyListen, ARM_Linux_Longshot, Mesa/Turnip, and their many contributors. Every",
        "SPDX header, copyright notice, and GPL-3.0 license obligation is preserved across",
        "our public release snapshots.",
        "",
        "## Upstream Repositories Indexed",
        "",
        "| Project | Unique Contributors Indexed |",
        "|---|---|",
    ]
    for label in UPSTREAM_REPOS:
        lines.append(f"| {label} | {per_repo_counts.get(label, 0)} |")

    lines.extend(
        [
            "",
            "## Third-Party Components and Notices",
            "",
            "| Component | License | Role |",
            "|---|---|---|",
        ]
    )
    for comp, lic, role in THIRD_PARTY_CREDITS:
        lines.append(f"| {comp} | {lic} | {role} |")

    lines.append("")
    lines.extend(LICENSE_NOTES)
    lines.extend(
        [
            f"## Upstream Contributors ({len(deduped)} deduplicated names/handles)",
            "",
            "Contributor display names and handles are collected from upstream git commit",
            "histories with all email addresses removed for privacy.",
            "",
        ]
    )
    for author in deduped:
        lines.append(f"- {author}")

    lines.append("")
    return "\n".join(lines), len(deduped), per_repo_counts


def parse_args(argv: Optional[Sequence[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Generate release/ATTRIBUTION.md from local upstream git repositories."
    )
    parser.add_argument(
        "--src-root",
        type=Path,
        required=True,
        help="Root directory containing upstream clones.",
    )
    parser.add_argument(
        "--repo",
        action="append",
        default=[],
        metavar="NAME=DIR",
        help="Clone folder of one upstream project (default <src root>/NAME).",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=DEFAULT_OUT_PATH,
        help="Output path for ATTRIBUTION.md.",
    )
    parser.add_argument(
        "--map",
        type=Path,
        default=DEFAULT_MAP_PATH,
        help="Path to scrub_map.json.",
    )
    return parser.parse_args(argv)


def main(argv: Optional[Sequence[str]] = None) -> int:
    args = parse_args(argv)
    content, total_authors, per_repo = generate_attribution_markdown(
        src_root=args.src_root,
        map_path=args.map,
        repo_dirs={k: Path(v) for k, v in (r.split("=", 1) for r in args.repo)},
    )
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(content, encoding="utf-8")
    print(f"Wrote {args.out} with {total_authors} deduplicated authors.")
    for label, count in per_repo.items():
        print(f"  - {label}: {count}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
