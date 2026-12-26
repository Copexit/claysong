#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Deplatform drill integration tests for Claysong updater tools.

Starts two local HTTP servers on 127.0.0.1 with ephemeral ports:
- Mock Server 1 (simulated GitHub): returns HTTP 451 / 404
- Mock Server 2 (simulated Codeberg/Forgejo): serves signed manifest,
  .minisig.json envelope, and dummy APK payload with HTTP Range resume support.

All Ed25519 keys are generated ephemerally inside tempfile.TemporaryDirectory()
and never written inside the repository.
"""

from __future__ import annotations

import hashlib
import http.server
import json
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent.parent / "tools"
SCHEMA_PATH = Path(__file__).resolve().parent.parent / "schema" / "manifest.schema.json"
sys.path.insert(0, str(TOOLS_DIR))

import claysong_delta
import claysong_fdroid_gen
import claysong_sign
import claysong_verify


def _make_takedown_handler(status_map: dict[str, int]):
    class TakedownHandler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            code = status_map.get(self.path, 451)
            body = b"Unavailable For Legal Reasons" if code == 451 else b"Not Found"
            self.send_response(code)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
            pass

    return TakedownHandler


def _make_mirror_handler(files: dict[str, bytes]):
    class MirrorHandler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            payload = files.get(self.path)
            if payload is None:
                self.send_response(404)
                self.end_headers()
                return

            range_header = self.headers.get("Range")
            if range_header and range_header.startswith("bytes="):
                spec = range_header[len("bytes="):]
                start_str, _, end_str = spec.partition("-")
                start = int(start_str) if start_str else 0
                end = int(end_str) if end_str else len(payload) - 1
                if start >= len(payload) or end < start:
                    self.send_response(416)
                    self.send_header("Content-Range", f"bytes */{len(payload)}")
                    self.end_headers()
                    return
                end = min(end, len(payload) - 1)
                chunk = payload[start:end + 1]
                self.send_response(206)
                self.send_header("Accept-Ranges", "bytes")
                self.send_header("Content-Range", f"bytes {start}-{end}/{len(payload)}")
                self.send_header("Content-Length", str(len(chunk)))
                self.end_headers()
                self.wfile.write(chunk)
                return

            self.send_response(200)
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
            pass

    return MirrorHandler


def _fetch_with_failover(mirrors: list[dict[str, Any]], rel_path: str) -> tuple[dict[str, Any], bytes, list[int]]:
    errors: list[int] = []
    for mirror in mirrors:
        if not mirror.get("enabled", True):
            continue
        url = mirror["base_url"].rstrip("/") + "/" + rel_path.lstrip("/")
        try:
            with urllib.request.urlopen(url, timeout=5) as resp:
                return mirror, resp.read(), errors
        except urllib.error.HTTPError as exc:
            errors.append(exc.code)
            exc.close()
    raise RuntimeError(f"All mirrors failed for {rel_path}: {errors}")


def _download_resumable_with_failover(
    mirrors: list[dict[str, Any]],
    rel_path: str,
    dest: Path,
    expected_size: int,
) -> tuple[dict[str, Any], int, list[int]]:
    errors: list[int] = []
    for mirror in mirrors:
        if not mirror.get("enabled", True):
            continue
        url = mirror["base_url"].rstrip("/") + "/" + rel_path.lstrip("/")
        offset = dest.stat().st_size if dest.exists() else 0
        req = urllib.request.Request(url)
        if 0 < offset < expected_size:
            req.add_header("Range", f"bytes={offset}-")
        try:
            with urllib.request.urlopen(req, timeout=5) as resp:
                status = resp.status
                data = resp.read()
                if status == 206 and offset > 0:
                    with dest.open("ab") as f:
                        f.write(data)
                    return mirror, offset, errors
                dest.write_bytes(data)
                return mirror, 0, errors
        except urllib.error.HTTPError as exc:
            errors.append(exc.code)
            exc.close()
    raise RuntimeError(f"All mirrors failed for {rel_path}: {errors}")


class TestDeplatformDrill(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory(prefix="claysong-drill-")
        self.tmp_dir = Path(self._tmp.name)

        # Generate two ephemeral Ed25519 keypairs outside the repository.
        self.key1 = claysong_sign.generate_keypair(self.tmp_dir / "keys", "ephemeral-primary")
        self.key2 = claysong_sign.generate_keypair(self.tmp_dir / "keys", "ephemeral-backup")
        self.pinned_keys = [
            claysong_verify.PinnedKey(
                key_id=self.key1["key_id"],
                public_key_b64=self.key1["public_key_b64"],
                role="primary",
            ),
            claysong_verify.PinnedKey(
                key_id=self.key2["key_id"],
                public_key_b64=self.key2["public_key_b64"],
                role="backup",
            ),
        ]

        # Deterministic dummy APK payload (16 KiB).
        self.apk_bytes = b"PK\x03\x04CLAYSONG_DUMMY_APK_PAYLOAD_" * 512
        self.apk_sha256 = hashlib.sha256(self.apk_bytes).hexdigest()
        self.apk_size = len(self.apk_bytes)
        self.apk_rel_path = "releases/v0.2.0/claysong-v0.2.0-arm64-v8a.apk"

        # Start Mock Server 1 (GitHub taken down: 451 on manifest, 404 on APK).
        self.server1 = http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0),
            _make_takedown_handler({
                "/manifest.json": 451,
                "/manifest.minisig.json": 451,
                f"/{self.apk_rel_path}": 404,
            }),
        )
        self.port1 = self.server1.server_address[1]
        self.t1 = threading.Thread(target=self.server1.serve_forever, daemon=True)
        self.t1.start()

        # Prepare manifest referencing Mock Server 1 first, Mock Server 2 second.
        self.server2_files: dict[str, bytes] = {}
        self.server2 = http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0),
            _make_mirror_handler(self.server2_files),
        )
        self.port2 = self.server2.server_address[1]
        self.t2 = threading.Thread(target=self.server2.serve_forever, daemon=True)
        self.t2.start()

        self.manifest = self._build_manifest(
            release_version="0.2.0",
            version_code=20,
            pack_format_version=1,
            min_app_version="0.1.0",
            mirror_list_version=2,
        )
        self.envelope = claysong_sign.sign_manifest(
            manifest=self.manifest,
            private_key_pem=Path(self.key1["private_key_pem_path"]),
            public_key_pem=Path(self.key1["public_key_pem_path"]),
        )

        self.server2_files["/manifest.json"] = json.dumps(self.manifest, indent=2).encode("utf-8")
        self.server2_files["/manifest.minisig.json"] = json.dumps(self.envelope, indent=2).encode("utf-8")
        self.server2_files[f"/{self.apk_rel_path}"] = self.apk_bytes

    def tearDown(self) -> None:
        self.server1.shutdown()
        self.server1.server_close()
        self.server2.shutdown()
        self.server2.server_close()
        self._tmp.cleanup()

    def _build_manifest(
        self,
        release_version: str,
        version_code: int,
        pack_format_version: int,
        min_app_version: str,
        mirror_list_version: int,
    ) -> dict[str, Any]:
        return {
            "schema_version": 1,
            "release_version": release_version,
            "version_code": version_code,
            "engine_abi_version": 1,
            "pack_format_version": pack_format_version,
            "min_app_version": min_app_version,
            "published_at": "2026-12-04T08:00:00Z",
            "artifacts": {
                "apk": {
                    "sha256": self.apk_sha256,
                    "size": self.apk_size,
                    "url_path": self.apk_rel_path,
                    "filename": "claysong-v0.2.0-arm64-v8a.apk",
                    "abi": "arm64-v8a",
                },
                "delta_patch": None,
                "turnip_driver": None,
            },
            "mirrors": [
                {
                    "type": "github",
                    "name": "mock-github-takedown",
                    "base_url": f"http://127.0.0.1:{self.port1}",
                    "enabled": True,
                },
                {
                    "type": "forgejo",
                    "name": "mock-forgejo-surviving",
                    "base_url": f"http://127.0.0.1:{self.port2}",
                    "enabled": True,
                },
            ],
            "mirror_list_version": mirror_list_version,
            "announcements": {
                "nostr_pubkey": "0" * 64,
                "matrix_room": "#claysong-releases:example.org",
                "rss_url": f"http://127.0.0.1:{self.port2}/releases.xml",
            },
            "rollout_pct": 100,
            "rollback_to_version": "0.1.0",
            "changelog_md": "## v0.2.0\n- Mirror failover and resumable downloads.\n",
        }

    def test_01_schema_is_valid_json_with_required_fields(self) -> None:
        schema = json.loads(SCHEMA_PATH.read_text(encoding="utf-8"))
        required = set(schema["required"])
        expected = {
            "schema_version",
            "release_version",
            "version_code",
            "engine_abi_version",
            "pack_format_version",
            "min_app_version",
            "published_at",
            "artifacts",
            "mirrors",
            "mirror_list_version",
            "announcements",
            "rollout_pct",
            "rollback_to_version",
            "changelog_md",
        }
        self.assertTrue(expected.issubset(required))

    def test_02_failover_and_resumable_range_download_and_verify(self) -> None:
        mirrors = self.manifest["mirrors"]

        # 1. Manifest fetch fails over from Mock 1 (HTTP 451) to Mock 2 (HTTP 200).
        used_mirror, raw_manifest, errs_m = _fetch_with_failover(mirrors, "manifest.json")
        self.assertEqual(errs_m, [451])
        self.assertEqual(used_mirror["type"], "forgejo")

        _, raw_sig, errs_s = _fetch_with_failover(mirrors, "manifest.minisig.json")
        self.assertEqual(errs_s, [451])

        fetched_manifest = json.loads(raw_manifest.decode("utf-8"))
        fetched_envelope = json.loads(raw_sig.decode("utf-8"))

        # 2. Ed25519 signature verification passes.
        report = claysong_verify.verify_manifest(
            manifest=fetched_manifest,
            envelope=fetched_envelope,
            pinned_keys=self.pinned_keys,
            installed_version_code=10,
            installed_app_version="0.1.0",
            installed_pack_format_version=1,
            current_mirror_list_version=1,
        )
        self.assertTrue(report.ok, report.reason)
        self.assertEqual(report.verified_key_ids, [self.key1["key_id"]])
        self.assertFalse(report.rebuild_pack_required)
        self.assertTrue(report.mirror_list_updated)

        # 3. Seed partial download (first 4096 bytes) and resume via HTTP Range from Mock 2.
        dest_apk = self.tmp_dir / "downloaded.apk"
        partial_len = 4096
        dest_apk.write_bytes(self.apk_bytes[:partial_len])

        apk_mirror, resumed_from, errs_apk = _download_resumable_with_failover(
            mirrors=fetched_manifest["mirrors"],
            rel_path=fetched_manifest["artifacts"]["apk"]["url_path"],
            dest=dest_apk,
            expected_size=fetched_manifest["artifacts"]["apk"]["size"],
        )
        self.assertEqual(errs_apk, [404])
        self.assertEqual(apk_mirror["type"], "forgejo")
        self.assertEqual(resumed_from, partial_len)

        # 4. Verify downloaded APK SHA-256 and size.
        ok, msg = claysong_verify.verify_artifact_file(
            dest_apk,
            fetched_manifest["artifacts"]["apk"]["sha256"],
            fetched_manifest["artifacts"]["apk"]["size"],
        )
        self.assertTrue(ok, msg)

    def test_03_tampered_manifest_rejected(self) -> None:
        tampered = json.loads(json.dumps(self.manifest))
        tampered["changelog_md"] = "Injected changelog"
        report = claysong_verify.verify_manifest(
            manifest=tampered,
            envelope=self.envelope,
            pinned_keys=self.pinned_keys,
            installed_version_code=10,
            installed_app_version="0.1.0",
            installed_pack_format_version=1,
        )
        self.assertFalse(report.ok)
        self.assertIn("SHA-256 mismatch", report.reason)

        # Also test tampering where attacker updates manifest_sha256 in envelope without valid Ed25519 sig.
        forged_envelope = dict(self.envelope)
        forged_envelope["manifest_sha256"] = hashlib.sha256(
            claysong_sign.canonicalize_manifest(tampered)
        ).hexdigest()
        report2 = claysong_verify.verify_manifest(
            manifest=tampered,
            envelope=forged_envelope,
            pinned_keys=self.pinned_keys,
            installed_version_code=10,
            installed_app_version="0.1.0",
            installed_pack_format_version=1,
        )
        self.assertFalse(report2.ok)
        self.assertIn("Signature verification failed", report2.reason)

    def test_04_tampered_artifact_rejected(self) -> None:
        corrupted = bytearray(self.apk_bytes)
        corrupted[-1] ^= 0xFF
        ok, msg = claysong_verify.verify_artifact_bytes(bytes(corrupted), self.apk_sha256, self.apk_size)
        self.assertFalse(ok)
        self.assertIn("SHA-256 mismatch", msg)

    def test_05_downgrade_manifest_rejected(self) -> None:
        older_manifest = self._build_manifest(
            release_version="0.1.5",
            version_code=15,
            pack_format_version=1,
            min_app_version="0.1.0",
            mirror_list_version=2,
        )
        older_env = claysong_sign.sign_manifest(
            manifest=older_manifest,
            private_key_pem=Path(self.key1["private_key_pem_path"]),
        )
        report = claysong_verify.verify_manifest(
            manifest=older_manifest,
            envelope=older_env,
            pinned_keys=self.pinned_keys,
            installed_version_code=20,
            installed_app_version="0.2.0",
            installed_pack_format_version=1,
        )
        self.assertFalse(report.ok)
        self.assertIn("Downgrade rejected", report.reason)

    def test_06_min_app_version_gate(self) -> None:
        manifest_req = self._build_manifest(
            release_version="0.3.0",
            version_code=30,
            pack_format_version=1,
            min_app_version="0.2.0",
            mirror_list_version=3,
        )
        env_req = claysong_sign.sign_manifest(
            manifest=manifest_req,
            private_key_pem=Path(self.key1["private_key_pem_path"]),
        )
        report = claysong_verify.verify_manifest(
            manifest=manifest_req,
            envelope=env_req,
            pinned_keys=self.pinned_keys,
            installed_version_code=10,
            installed_app_version="0.1.0",
            installed_pack_format_version=1,
        )
        self.assertFalse(report.ok)
        self.assertIn("min_app_version", report.reason)

    def test_07_pack_format_bump_triggers_rebuild_pack_required(self) -> None:
        bumped = self._build_manifest(
            release_version="0.3.0",
            version_code=30,
            pack_format_version=2,
            min_app_version="0.1.0",
            mirror_list_version=3,
        )
        env_bumped = claysong_sign.sign_manifest(
            manifest=bumped,
            private_key_pem=Path(self.key1["private_key_pem_path"]),
        )
        report = claysong_verify.verify_manifest(
            manifest=bumped,
            envelope=env_bumped,
            pinned_keys=self.pinned_keys,
            installed_version_code=20,
            installed_app_version="0.2.0",
            installed_pack_format_version=1,
        )
        self.assertTrue(report.ok, report.reason)
        self.assertTrue(report.rebuild_pack_required)

    def test_08_multikey_threshold_and_rotation(self) -> None:
        env_both = claysong_sign.sign_manifest(
            manifest=self.manifest,
            private_key_pem=Path(self.key2["private_key_pem_path"]),
            existing_envelope=self.envelope,
        )
        report = claysong_verify.verify_manifest(
            manifest=self.manifest,
            envelope=env_both,
            pinned_keys=self.pinned_keys,
            installed_version_code=10,
            installed_app_version="0.1.0",
            installed_pack_format_version=1,
            threshold=2,
        )
        self.assertTrue(report.ok, report.reason)
        self.assertEqual(set(report.verified_key_ids), {self.key1["key_id"], self.key2["key_id"]})

    def test_09_fdroid_and_obtainium_generation(self) -> None:
        fdroid = claysong_fdroid_gen.generate_fdroid_index_v2(
            manifest=self.manifest,
            signer_sha256="a" * 64,
        )
        self.assertIn("repo", fdroid)
        self.assertIn("packages", fdroid)
        pkg = fdroid["packages"]["io.github.claysong.android"]
        self.assertEqual(pkg["metadata"]["license"], "GPL-3.0-only")
        self.assertIn(self.apk_sha256, pkg["versions"])
        ver = pkg["versions"][self.apk_sha256]
        self.assertEqual(ver["manifest"]["versionCode"], 20)
        self.assertEqual(ver["manifest"]["versionName"], "0.2.0")
        self.assertEqual(ver["file"]["size"], self.apk_size)
        self.assertEqual(ver["manifest"]["signer"]["sha256"], ["a" * 64])

        obtainium = claysong_fdroid_gen.generate_obtainium_config(manifest=self.manifest)
        self.assertEqual(obtainium["id"], "io.github.claysong.android")
        self.assertEqual(obtainium["overrideSource"], "Codeberg")
        self.assertEqual(obtainium["url"], f"http://127.0.0.1:{self.port2}")
        settings = json.loads(obtainium["additionalSettings"])
        self.assertEqual(settings["claysongExpectedSha256"], self.apk_sha256)
        self.assertEqual(len(settings["claysongFallbackArtifactUrls"]), 2)

    def test_10_delta_descriptor_and_verification(self) -> None:
        base_apk = self.tmp_dir / "base.apk"
        target_apk = self.tmp_dir / "target.apk"
        patch_file = self.tmp_dir / "v10_to_v20.zstd"
        base_apk.write_bytes(b"BASE_APK_V10" * 100)
        target_apk.write_bytes(self.apk_bytes)
        patch_file.write_bytes(b"ZSTD_DELTA_PAYLOAD_BYTES")

        desc = claysong_delta.build_delta_descriptor(
            base_apk=base_apk,
            target_apk=target_apk,
            patch_file=patch_file,
            base_version_code=10,
            url_path="releases/v0.2.0/claysong-10-to-20.zstd",
            patch_format="zstd",
        )
        ok_res = claysong_delta.verify_delta_transition(base_apk, patch_file, target_apk, desc)
        self.assertTrue(ok_res.ok, ok_res.reason)

        bad_target = self.tmp_dir / "bad_target.apk"
        bad_target.write_bytes(b"CORRUPTED_TARGET")
        bad_res = claysong_delta.verify_delta_transition(base_apk, patch_file, bad_target, desc)
        self.assertFalse(bad_res.ok)
        self.assertEqual(bad_res.stage, "post_target")


if __name__ == "__main__":
    unittest.main()
