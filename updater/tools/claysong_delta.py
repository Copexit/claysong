#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Delta patch metadata builder and SHA-256 pre/post verification helper for Claysong.

Supports zstd and bsdiff patch descriptors matching schema/manifest.schema.json.
Uses only the Python 3 standard library.
"""

from __future__ import annotations

import argparse
import dataclasses
import hashlib
import json
import sys
from pathlib import Path
from typing import Any

SUPPORTED_PATCH_FORMATS = ("zstd", "bsdiff")


@dataclasses.dataclass(frozen=True)
class DeltaVerificationResult:
    ok: bool
    stage: str
    reason: str
    actual_sha256: str = ""


def sha256_file(path: Path) -> tuple[str, int]:
    """Return (sha256_hex, size_bytes) for a file on disk."""
    h = hashlib.sha256()
    size = 0
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
            size += len(chunk)
    return h.hexdigest(), size


def build_delta_descriptor(
    base_apk: Path,
    target_apk: Path,
    patch_file: Path,
    base_version_code: int,
    url_path: str,
    patch_format: str = "zstd",
) -> dict[str, Any]:
    """Build a manifest-compliant delta_patch artifact descriptor."""
    if patch_format not in SUPPORTED_PATCH_FORMATS:
        raise ValueError(f"Unsupported patch_format {patch_format!r}; expected one of {SUPPORTED_PATCH_FORMATS}")
    if base_version_code < 1:
        raise ValueError("base_version_code must be >= 1")

    base_sha256, _ = sha256_file(base_apk)
    target_sha256, _ = sha256_file(target_apk)
    patch_sha256, patch_size = sha256_file(patch_file)

    return {
        "patch_format": patch_format,
        "base_version_code": base_version_code,
        "base_sha256": base_sha256,
        "target_sha256": target_sha256,
        "sha256": patch_sha256,
        "size": patch_size,
        "url_path": url_path,
    }


def verify_base_apk(base_apk: Path, descriptor: dict[str, Any]) -> DeltaVerificationResult:
    """Verify the installed base APK matches the descriptor before applying a delta patch."""
    actual_sha, _ = sha256_file(base_apk)
    expected = descriptor["base_sha256"].lower()
    if actual_sha != expected:
        return DeltaVerificationResult(
            ok=False,
            stage="pre_base",
            reason=f"Base APK SHA-256 mismatch: got {actual_sha}, expected {expected}",
            actual_sha256=actual_sha,
        )
    return DeltaVerificationResult(ok=True, stage="pre_base", reason="Base APK verified", actual_sha256=actual_sha)


def verify_patch_file(patch_file: Path, descriptor: dict[str, Any]) -> DeltaVerificationResult:
    """Verify the downloaded delta patch matches the signed descriptor SHA-256 and size."""
    fmt = descriptor.get("patch_format")
    if fmt not in SUPPORTED_PATCH_FORMATS:
        return DeltaVerificationResult(
            ok=False,
            stage="patch",
            reason=f"Unsupported patch format: {fmt}",
        )
    actual_sha, actual_size = sha256_file(patch_file)
    expected_size = descriptor["size"]
    if actual_size != expected_size:
        return DeltaVerificationResult(
            ok=False,
            stage="patch",
            reason=f"Patch size mismatch: got {actual_size}, expected {expected_size}",
            actual_sha256=actual_sha,
        )
    expected_sha = descriptor["sha256"].lower()
    if actual_sha != expected_sha:
        return DeltaVerificationResult(
            ok=False,
            stage="patch",
            reason=f"Patch SHA-256 mismatch: got {actual_sha}, expected {expected_sha}",
            actual_sha256=actual_sha,
        )
    return DeltaVerificationResult(ok=True, stage="patch", reason="Patch verified", actual_sha256=actual_sha)


def verify_patched_apk(patched_apk: Path, descriptor: dict[str, Any]) -> DeltaVerificationResult:
    """Verify the reconstructed target APK matches target_sha256 after patching."""
    actual_sha, _ = sha256_file(patched_apk)
    expected = descriptor["target_sha256"].lower()
    if actual_sha != expected:
        return DeltaVerificationResult(
            ok=False,
            stage="post_target",
            reason=f"Patched APK SHA-256 mismatch: got {actual_sha}, expected {expected}",
            actual_sha256=actual_sha,
        )
    return DeltaVerificationResult(
        ok=True,
        stage="post_target",
        reason="Patched target APK verified",
        actual_sha256=actual_sha,
    )


def verify_delta_transition(
    base_apk: Path,
    patch_file: Path,
    patched_apk: Path,
    descriptor: dict[str, Any],
) -> DeltaVerificationResult:
    """Run pre-patch base check, patch check, and post-patch target check in sequence."""
    for check in (
        verify_base_apk(base_apk, descriptor),
        verify_patch_file(patch_file, descriptor),
        verify_patched_apk(patched_apk, descriptor),
    ):
        if not check.ok:
            return check
    return DeltaVerificationResult(
        ok=True,
        stage="complete",
        reason="Delta pre/patch/post verification succeeded",
        actual_sha256=descriptor["target_sha256"].lower(),
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Claysong delta patch descriptor & verifier")
    sub = parser.add_subparsers(dest="command", required=True)

    p_build = sub.add_parser("build", help="Build a delta_patch JSON descriptor")
    p_build.add_argument("--base-apk", type=Path, required=True)
    p_build.add_argument("--target-apk", type=Path, required=True)
    p_build.add_argument("--patch", type=Path, required=True)
    p_build.add_argument("--base-version-code", type=int, required=True)
    p_build.add_argument("--url-path", required=True)
    p_build.add_argument("--format", dest="patch_format", choices=SUPPORTED_PATCH_FORMATS, default="zstd")
    p_build.add_argument("--out", type=Path, default=None)

    p_verify = sub.add_parser("verify", help="Verify base APK, patch, and reconstructed APK")
    p_verify.add_argument("--descriptor", type=Path, required=True)
    p_verify.add_argument("--base-apk", type=Path, required=True)
    p_verify.add_argument("--patch", type=Path, required=True)
    p_verify.add_argument("--patched-apk", type=Path, required=True)

    args = parser.parse_args(argv)

    if args.command == "build":
        desc = build_delta_descriptor(
            base_apk=args.base_apk,
            target_apk=args.target_apk,
            patch_file=args.patch,
            base_version_code=args.base_version_code,
            url_path=args.url_path,
            patch_format=args.patch_format,
        )
        encoded = json.dumps(desc, indent=2, sort_keys=True) + "\n"
        if args.out:
            args.out.write_text(encoded, encoding="utf-8")
        else:
            print(encoded, end="")
        return 0

    if args.command == "verify":
        desc = json.loads(args.descriptor.read_text(encoding="utf-8"))
        res = verify_delta_transition(args.base_apk, args.patch, args.patched_apk, desc)
        print(json.dumps(dataclasses.asdict(res), indent=2))
        return 0 if res.ok else 1

    return 1


if __name__ == "__main__":
    sys.exit(main())
