#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Ed25519 keygen and canonical JSON manifest signing for Claysong releases.

Uses only the Python 3 standard library and /usr/bin/openssl (Ed25519).
Produces a minisign-compatible detached JSON signature envelope (.minisig.json).
"""

from __future__ import annotations

import argparse
import base64
import datetime
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

ED25519_SPKI_PREFIX = bytes.fromhex("302a300506032b6570032100")
OPENSSL_BIN = "/usr/bin/openssl" if os.path.exists("/usr/bin/openssl") else (shutil.which("openssl") or "openssl")


def canonicalize_manifest(manifest: dict[str, Any]) -> bytes:
    """Return deterministic UTF-8 canonical JSON bytes for signing and verification."""
    return json.dumps(
        manifest,
        sort_keys=True,
        separators=(",", ":"),
        ensure_ascii=False,
    ).encode("utf-8")


def extract_raw_ed25519_pubkey(pub_pem_path: Path) -> bytes:
    """Extract the raw 32-byte Ed25519 public key from a PEM public key file."""
    proc = subprocess.run(
        [OPENSSL_BIN, "pkey", "-pubin", "-in", str(pub_pem_path), "-outform", "DER"],
        check=True,
        capture_output=True,
    )
    der = proc.stdout
    if len(der) != 44 or not der.startswith(ED25519_SPKI_PREFIX):
        raise ValueError(f"Unexpected Ed25519 SPKI DER format (len={len(der)})")
    return der[len(ED25519_SPKI_PREFIX):]


def raw_ed25519_pubkey_to_pem(raw_pub: bytes) -> str:
    """Convert a raw 32-byte Ed25519 public key into PEM SPKI text."""
    if len(raw_pub) != 32:
        raise ValueError(f"Expected 32-byte raw Ed25519 public key, got {len(raw_pub)}")
    der = ED25519_SPKI_PREFIX + raw_pub
    b64 = base64.b64encode(der).decode("ascii")
    lines = [b64[i:i + 64] for i in range(0, len(b64), 64)]
    return "-----BEGIN PUBLIC KEY-----\n" + "\n".join(lines) + "\n-----END PUBLIC KEY-----\n"


def compute_key_id(raw_pub: bytes) -> str:
    """Compute a deterministic 16-hex-char key ID from the raw 32-byte Ed25519 public key."""
    return hashlib.sha256(raw_pub).hexdigest()[:16]


def generate_keypair(out_dir: Path, key_name: str = "claysong-release") -> dict[str, str]:
    """Generate an Ed25519 keypair in an external or temporary directory."""
    out_dir.mkdir(parents=True, exist_ok=True)
    priv_path = out_dir / f"{key_name}.key.pem"
    pub_path = out_dir / f"{key_name}.pub.pem"

    subprocess.run(
        [OPENSSL_BIN, "genpkey", "-algorithm", "ED25519", "-out", str(priv_path)],
        check=True,
        capture_output=True,
    )
    os.chmod(priv_path, 0o600)

    subprocess.run(
        [OPENSSL_BIN, "pkey", "-in", str(priv_path), "-pubout", "-out", str(pub_path)],
        check=True,
        capture_output=True,
    )

    raw_pub = extract_raw_ed25519_pubkey(pub_path)
    key_id = compute_key_id(raw_pub)
    pub_b64 = base64.b64encode(raw_pub).decode("ascii")

    meta = {
        "key_id": key_id,
        "algorithm": "Ed25519",
        "public_key_b64": pub_b64,
        "public_key_pem_path": str(pub_path),
        "private_key_pem_path": str(priv_path),
    }
    return meta


def sign_manifest(
    manifest: dict[str, Any],
    private_key_pem: Path,
    public_key_pem: Path | None = None,
    manifest_filename: str = "manifest.json",
    existing_envelope: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Sign a manifest dict using Ed25519 and return a minisign-compatible envelope."""
    canonical_bytes = canonicalize_manifest(manifest)
    manifest_sha256 = hashlib.sha256(canonical_bytes).hexdigest()
    now_utc = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

    with tempfile.TemporaryDirectory(prefix="claysong-sign-") as tmp:
        tmp_path = Path(tmp)
        msg_file = tmp_path / "canonical.json"
        sig_file = tmp_path / "sig.bin"
        derived_pub = tmp_path / "pub.pem"

        msg_file.write_bytes(canonical_bytes)

        if public_key_pem is None:
            subprocess.run(
                [OPENSSL_BIN, "pkey", "-in", str(private_key_pem), "-pubout", "-out", str(derived_pub)],
                check=True,
                capture_output=True,
            )
            pub_to_read = derived_pub
        else:
            pub_to_read = public_key_pem

        raw_pub = extract_raw_ed25519_pubkey(pub_to_read)
        key_id = compute_key_id(raw_pub)

        subprocess.run(
            [
                OPENSSL_BIN,
                "pkeyutl",
                "-sign",
                "-inkey",
                str(private_key_pem),
                "-rawin",
                "-in",
                str(msg_file),
                "-out",
                str(sig_file),
            ],
            check=True,
            capture_output=True,
        )
        sig_b64 = base64.b64encode(sig_file.read_bytes()).decode("ascii")

    sig_entry = {
        "key_id": key_id,
        "algorithm": "Ed25519",
        "timestamp": now_utc,
        "signature_b64": sig_b64,
    }

    if existing_envelope is not None:
        if existing_envelope.get("manifest_sha256") != manifest_sha256:
            raise ValueError("Existing signature envelope does not match manifest_sha256")
        signatures = [s for s in existing_envelope.get("signatures", []) if s.get("key_id") != key_id]
        signatures.append(sig_entry)
        envelope = dict(existing_envelope)
        envelope["signatures"] = signatures
        return envelope

    return {
        "format": "claysong-minisig-v1",
        "algorithm": "Ed25519",
        "key_id": key_id,
        "timestamp": now_utc,
        "manifest_sha256": manifest_sha256,
        "signature_b64": sig_b64,
        "trusted_comment": f"timestamp:{now_utc}\tfile:{manifest_filename}",
        "signatures": [sig_entry],
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Claysong Ed25519 release signing tool")
    sub = parser.add_subparsers(dest="command", required=True)

    p_gen = sub.add_parser("keygen", help="Generate an Ed25519 keypair in an external/temp directory")
    p_gen.add_argument("--out-dir", type=Path, required=True, help="Output directory outside the repository")
    p_gen.add_argument("--name", default="claysong-release", help="Key filename prefix")

    p_sign = sub.add_parser("sign", help="Sign a release manifest JSON file")
    p_sign.add_argument("--manifest", type=Path, required=True, help="Path to manifest.json")
    p_sign.add_argument("--key", type=Path, required=True, help="Path to Ed25519 private key PEM")
    p_sign.add_argument("--pub", type=Path, default=None, help="Optional path to Ed25519 public key PEM")
    p_sign.add_argument("--out", type=Path, default=None, help="Output .minisig.json path")
    p_sign.add_argument("--append", action="store_true", help="Append signature to existing envelope for multi-key threshold")

    args = parser.parse_args(argv)

    if args.command == "keygen":
        meta = generate_keypair(args.out_dir, args.name)
        print(json.dumps(meta, indent=2))
        return 0

    if args.command == "sign":
        manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
        out_path = args.out or args.manifest.with_suffix(".minisig.json")
        existing = None
        if args.append and out_path.exists():
            existing = json.loads(out_path.read_text(encoding="utf-8"))
        envelope = sign_manifest(
            manifest=manifest,
            private_key_pem=args.key,
            public_key_pem=args.pub,
            manifest_filename=args.manifest.name,
            existing_envelope=existing,
        )
        out_path.write_text(json.dumps(envelope, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        print(f"Signed {args.manifest} -> {out_path} (key_id={envelope['key_id']})")
        return 0

    return 1


if __name__ == "__main__":
    sys.exit(main())
