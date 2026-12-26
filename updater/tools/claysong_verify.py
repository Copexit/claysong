#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify signed Claysong release manifests and artifacts.

Checks:
- Ed25519 detached signature against a pinned multi-key list (threshold/rotation-ready)
- Monotonic version_code downgrade protection
- min_app_version compatibility
- pack_format_version mismatch detection (rebuild_pack_required)
- Artifact SHA-256 and exact byte size verification
"""

from __future__ import annotations

import argparse
import base64
import dataclasses
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

try:
    from claysong_sign import canonicalize_manifest, compute_key_id, raw_ed25519_pubkey_to_pem
except ImportError:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from claysong_sign import canonicalize_manifest, compute_key_id, raw_ed25519_pubkey_to_pem

OPENSSL_BIN = "/usr/bin/openssl" if os.path.exists("/usr/bin/openssl") else (shutil.which("openssl") or "openssl")
SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$")


@dataclasses.dataclass(frozen=True)
class PinnedKey:
    key_id: str
    public_key_b64: str
    role: str = "release"
    revoked: bool = False


@dataclasses.dataclass
class VerificationReport:
    ok: bool
    reason: str
    verified_key_ids: list[str]
    rebuild_pack_required: bool
    mirror_list_updated: bool
    manifest_sha256: str


def parse_semver(version: str) -> tuple[int, int, int]:
    match = SEMVER_RE.match(version.strip())
    if not match:
        raise ValueError(f"Invalid semantic version: {version!r}")
    return int(match.group(1)), int(match.group(2)), int(match.group(3))


def _verify_ed25519_raw(canonical_bytes: bytes, signature_bytes: bytes, pub_b64: str) -> bool:
    raw_pub = base64.b64decode(pub_b64)
    pub_pem = raw_ed25519_pubkey_to_pem(raw_pub)
    with tempfile.TemporaryDirectory(prefix="claysong-verify-") as tmp:
        tmp_path = Path(tmp)
        pub_file = tmp_path / "pub.pem"
        msg_file = tmp_path / "msg.bin"
        sig_file = tmp_path / "sig.bin"
        pub_file.write_text(pub_pem, encoding="utf-8")
        msg_file.write_bytes(canonical_bytes)
        sig_file.write_bytes(signature_bytes)

        proc = subprocess.run(
            [
                OPENSSL_BIN,
                "pkeyutl",
                "-verify",
                "-pubin",
                "-inkey",
                str(pub_file),
                "-rawin",
                "-in",
                str(msg_file),
                "-sigfile",
                str(sig_file),
            ],
            capture_output=True,
        )
        return proc.returncode == 0


def verify_manifest(
    manifest: dict[str, Any],
    envelope: dict[str, Any],
    pinned_keys: list[PinnedKey],
    installed_version_code: int = 0,
    installed_app_version: str = "0.1.0",
    installed_pack_format_version: int = 1,
    current_mirror_list_version: int = 0,
    threshold: int = 1,
    allow_same_version: bool = False,
) -> VerificationReport:
    """Verify manifest authenticity, anti-downgrade, compatibility, and pack-format match."""
    canonical_bytes = canonicalize_manifest(manifest)
    manifest_sha256 = hashlib.sha256(canonical_bytes).hexdigest()

    if envelope.get("format") != "claysong-minisig-v1":
        return VerificationReport(
            ok=False,
            reason=f"Unsupported signature envelope format: {envelope.get('format')}",
            verified_key_ids=[],
            rebuild_pack_required=False,
            mirror_list_updated=False,
            manifest_sha256=manifest_sha256,
        )

    if envelope.get("manifest_sha256") != manifest_sha256:
        return VerificationReport(
            ok=False,
            reason="Manifest SHA-256 mismatch (manifest was modified after signing)",
            verified_key_ids=[],
            rebuild_pack_required=False,
            mirror_list_updated=False,
            manifest_sha256=manifest_sha256,
        )

    active_keys: dict[str, PinnedKey] = {}
    for pk in pinned_keys:
        if pk.revoked:
            continue
        derived_id = compute_key_id(base64.b64decode(pk.public_key_b64))
        if derived_id != pk.key_id:
            continue
        active_keys[pk.key_id] = pk

    sig_entries = envelope.get("signatures")
    if not sig_entries:
        sig_entries = [
            {
                "key_id": envelope.get("key_id"),
                "algorithm": envelope.get("algorithm"),
                "signature_b64": envelope.get("signature_b64"),
            }
        ]

    verified_ids: list[str] = []
    for entry in sig_entries:
        key_id = entry.get("key_id", "")
        algo = entry.get("algorithm", "")
        sig_b64 = entry.get("signature_b64", "")
        if algo != "Ed25519" or key_id not in active_keys or key_id in verified_ids:
            continue
        try:
            sig_bytes = base64.b64decode(sig_b64)
        except Exception:
            continue
        if _verify_ed25519_raw(canonical_bytes, sig_bytes, active_keys[key_id].public_key_b64):
            verified_ids.append(key_id)

    if len(verified_ids) < threshold:
        return VerificationReport(
            ok=False,
            reason=f"Signature verification failed: {len(verified_ids)}/{threshold} valid pinned keys",
            verified_key_ids=verified_ids,
            rebuild_pack_required=False,
            mirror_list_updated=False,
            manifest_sha256=manifest_sha256,
        )

    # Downgrade protection: version_code must be strictly monotonic (or equal if explicitly allowed).
    version_code = manifest.get("version_code")
    if not isinstance(version_code, int) or version_code < 1:
        return VerificationReport(
            ok=False,
            reason="Invalid manifest version_code",
            verified_key_ids=verified_ids,
            rebuild_pack_required=False,
            mirror_list_updated=False,
            manifest_sha256=manifest_sha256,
        )

    if version_code < installed_version_code or (version_code == installed_version_code and not allow_same_version):
        return VerificationReport(
            ok=False,
            reason=(
                f"Downgrade rejected: manifest version_code {version_code} "
                f"is not newer than installed {installed_version_code}"
            ),
            verified_key_ids=verified_ids,
            rebuild_pack_required=False,
            mirror_list_updated=False,
            manifest_sha256=manifest_sha256,
        )

    # Minimum app version check.
    min_app_version = manifest.get("min_app_version", "0.0.0")
    try:
        if parse_semver(installed_app_version) < parse_semver(min_app_version):
            return VerificationReport(
                ok=False,
                reason=(
                    f"Installed app version {installed_app_version} is below "
                    f"required min_app_version {min_app_version}"
                ),
                verified_key_ids=verified_ids,
                rebuild_pack_required=False,
                mirror_list_updated=False,
                manifest_sha256=manifest_sha256,
            )
    except ValueError as exc:
        return VerificationReport(
            ok=False,
            reason=str(exc),
            verified_key_ids=verified_ids,
            rebuild_pack_required=False,
            mirror_list_updated=False,
            manifest_sha256=manifest_sha256,
        )

    pack_format_version = manifest.get("pack_format_version", installed_pack_format_version)
    rebuild_pack_required = pack_format_version != installed_pack_format_version

    mirror_list_version = manifest.get("mirror_list_version", 0)
    mirror_list_updated = isinstance(mirror_list_version, int) and mirror_list_version > current_mirror_list_version

    return VerificationReport(
        ok=True,
        reason="Verified",
        verified_key_ids=verified_ids,
        rebuild_pack_required=rebuild_pack_required,
        mirror_list_updated=mirror_list_updated,
        manifest_sha256=manifest_sha256,
    )


def verify_artifact_bytes(data: bytes, expected_sha256: str, expected_size: int) -> tuple[bool, str]:
    """Verify exact size and SHA-256 digest of a downloaded artifact buffer."""
    if len(data) != expected_size:
        return False, f"Artifact size mismatch: got {len(data)} bytes, expected {expected_size}"
    actual_sha256 = hashlib.sha256(data).hexdigest()
    if actual_sha256 != expected_sha256.lower():
        return False, f"Artifact SHA-256 mismatch: got {actual_sha256}, expected {expected_sha256.lower()}"
    return True, "Artifact verified"


def verify_artifact_file(path: Path, expected_sha256: str, expected_size: int) -> tuple[bool, str]:
    """Verify exact size and SHA-256 digest of a downloaded artifact file on disk."""
    actual_size = path.stat().st_size
    if actual_size != expected_size:
        return False, f"Artifact size mismatch: got {actual_size} bytes, expected {expected_size}"
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    actual_sha256 = h.hexdigest()
    if actual_sha256 != expected_sha256.lower():
        return False, f"Artifact SHA-256 mismatch: got {actual_sha256}, expected {expected_sha256.lower()}"
    return True, "Artifact verified"


def load_pinned_keys(path: Path) -> list[PinnedKey]:
    raw = json.loads(path.read_text(encoding="utf-8"))
    items = raw.get("keys", raw) if isinstance(raw, dict) else raw
    return [
        PinnedKey(
            key_id=item["key_id"],
            public_key_b64=item["public_key_b64"],
            role=item.get("role", "release"),
            revoked=bool(item.get("revoked", False)),
        )
        for item in items
    ]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Verify a Claysong signed release manifest")
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--sig", type=Path, required=True)
    parser.add_argument("--pinned-keys", type=Path, required=True)
    parser.add_argument("--installed-version-code", type=int, default=0)
    parser.add_argument("--installed-app-version", default="0.1.0")
    parser.add_argument("--installed-pack-format", type=int, default=1)
    parser.add_argument("--threshold", type=int, default=1)
    parser.add_argument("--allow-same-version", action="store_true")
    parser.add_argument("--artifact", type=Path, default=None, help="Optional APK file to verify against manifest")

    args = parser.parse_args(argv)
    manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
    envelope = json.loads(args.sig.read_text(encoding="utf-8"))
    pinned = load_pinned_keys(args.pinned_keys)

    report = verify_manifest(
        manifest=manifest,
        envelope=envelope,
        pinned_keys=pinned,
        installed_version_code=args.installed_version_code,
        installed_app_version=args.installed_app_version,
        installed_pack_format_version=args.installed_pack_format,
        threshold=args.threshold,
        allow_same_version=args.allow_same_version,
    )
    output: dict[str, Any] = dataclasses.asdict(report)

    if report.ok and args.artifact is not None:
        apk_info = manifest["artifacts"]["apk"]
        art_ok, art_msg = verify_artifact_file(args.artifact, apk_info["sha256"], apk_info["size"])
        output["artifact_ok"] = art_ok
        output["artifact_reason"] = art_msg
        if not art_ok:
            output["ok"] = False

    print(json.dumps(output, indent=2))
    return 0 if output["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
