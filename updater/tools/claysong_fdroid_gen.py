#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Generate F-Droid index-v2.json and Obtainium app config from a verified Claysong manifest.

Uses only the Python 3 standard library. Oblique descriptions only.
"""

from __future__ import annotations

import argparse
import datetime
import json
import sys
from pathlib import Path
from typing import Any
from urllib.parse import urljoin

DEFAULT_PACKAGE_ID = "io.github.claysong.android"
DEFAULT_APP_NAME = "Claysong"
DEFAULT_SUMMARY = "A high-performance Android port of a time-travelling fantasy adventure with a magic clay flute."
DEFAULT_DESCRIPTION = (
    "Claysong runs a time-travelling fantasy adventure with a magic clay flute natively on Android. "
    "Players supply their own legally dumped game files and build packs locally on-device."
)


def _iso_to_epoch_ms(iso_ts: str) -> int:
    ts = iso_ts.replace("Z", "+00:00")
    dt = datetime.datetime.fromisoformat(ts)
    if dt.tzinfo is None:
        dt = dt.replace(tzinfo=datetime.timezone.utc)
    return int(dt.timestamp() * 1000)


def _select_primary_mirror(manifest: dict[str, Any], preferred_types: tuple[str, ...]) -> dict[str, Any]:
    mirrors = [m for m in manifest.get("mirrors", []) if m.get("enabled", True)]
    if not mirrors:
        raise ValueError("Manifest contains no enabled mirrors")
    for mtype in preferred_types:
        for m in mirrors:
            if m.get("type") == mtype:
                return m
    return mirrors[0]


def generate_fdroid_index_v2(
    manifest: dict[str, Any],
    package_id: str = DEFAULT_PACKAGE_ID,
    signer_sha256: str = "",
    min_sdk: int = 30,
    target_sdk: int = 35,
) -> dict[str, Any]:
    """Generate an F-Droid index-v2.json document from a verified release manifest."""
    apk = manifest["artifacts"]["apk"]
    mirrors = [m for m in manifest.get("mirrors", []) if m.get("enabled", True)]
    primary = _select_primary_mirror(manifest, ("https_cdn", "forgejo", "github"))
    published_ms = _iso_to_epoch_ms(manifest["published_at"])

    apk_filename = apk.get("filename") or Path(apk["url_path"]).name
    apk_rel_name = "/" + apk["url_path"].lstrip("/")
    abi = apk.get("abi", "arm64-v8a")

    version_entry: dict[str, Any] = {
        "added": published_ms,
        "file": {
            "name": apk_rel_name,
            "sha256": apk["sha256"],
            "size": apk["size"],
        },
        "manifest": {
            "versionName": manifest["release_version"],
            "versionCode": manifest["version_code"],
            "usesSdk": {
                "minSdkVersion": min_sdk,
                "targetSdkVersion": target_sdk,
            },
            "nativecode": [abi],
        },
        "whatsNew": {
            "en-US": manifest.get("changelog_md", ""),
        },
    }
    if signer_sha256:
        version_entry["manifest"]["signer"] = {"sha256": [signer_sha256.lower()]}

    repo_mirrors = [
        {"url": m["base_url"].rstrip("/")}
        for m in mirrors
        if m.get("type") in ("https_cdn", "forgejo", "github", "ipfs_gateway")
    ]

    return {
        "repo": {
            "name": {"en-US": "Claysong Official Release Repository"},
            "description": {"en-US": DEFAULT_DESCRIPTION},
            "address": primary["base_url"].rstrip("/"),
            "timestamp": published_ms,
            "mirrors": repo_mirrors,
        },
        "packages": {
            package_id: {
                "metadata": {
                    "added": published_ms,
                    "lastUpdated": published_ms,
                    "categories": ["Games"],
                    "license": "GPL-3.0-only",
                    "name": {"en-US": DEFAULT_APP_NAME},
                    "summary": {"en-US": DEFAULT_SUMMARY},
                    "description": {"en-US": DEFAULT_DESCRIPTION},
                    "preferredSigner": signer_sha256.lower() if signer_sha256 else None,
                    "webSite": primary["base_url"].rstrip("/"),
                },
                "versions": {
                    apk["sha256"]: version_entry,
                },
            }
        },
    }


def generate_obtainium_config(
    manifest: dict[str, Any],
    package_id: str = DEFAULT_PACKAGE_ID,
) -> dict[str, Any]:
    """Generate an Obtainium-compatible app configuration JSON from a verified manifest."""
    apk = manifest["artifacts"]["apk"]
    primary = _select_primary_mirror(manifest, ("forgejo", "github", "https_cdn"))
    mirror_type = primary.get("type", "https_cdn")
    base_url = primary["base_url"].rstrip("/")

    source_map = {
        "github": "GitHub",
        "forgejo": "Codeberg",
        "https_cdn": "HTML",
        "ipfs_gateway": "HTML",
        "bt_webseed": "HTML",
    }
    override_source = source_map.get(mirror_type, "HTML")

    apk_filename = apk.get("filename") or Path(apk["url_path"]).name
    fallback_urls = [
        urljoin(m["base_url"].rstrip("/") + "/", apk["url_path"].lstrip("/"))
        for m in manifest.get("mirrors", [])
        if m.get("enabled", True)
    ]

    additional_settings = {
        "includePrereleases": False,
        "fallbackToOlderReleases": True,
        "filterReleaseTitlesByRegEx": "",
        "apkFilterRegEx": f".*claysong.*\\.apk$",
        "invertAPKFilter": False,
        "autoApkFilterByArch": True,
        "appName": DEFAULT_APP_NAME,
        "shizukuPretendToBeGooglePlay": False,
        "allowInsecure": False,
        "exemptFromBackgroundUpdates": False,
        "skipUpdateNotifications": False,
        "about": DEFAULT_SUMMARY,
        "verifyLatestTag": True,
        "claysongMirrorListVersion": manifest.get("mirror_list_version", 1),
        "claysongFallbackArtifactUrls": fallback_urls,
        "claysongExpectedSha256": apk["sha256"],
        "claysongReleaseFilename": apk_filename,
    }

    return {
        "id": package_id,
        "url": base_url,
        "author": "Claysong Contributors",
        "name": DEFAULT_APP_NAME,
        "preferredApkIndex": 0,
        "additionalSettings": json.dumps(additional_settings, sort_keys=True),
        "overrideSource": override_source,
        "allowIdChange": False,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Generate F-Droid index-v2.json and Obtainium config from a Claysong manifest"
    )
    parser.add_argument("--manifest", type=Path, required=True, help="Path to verified manifest.json")
    parser.add_argument("--fdroid-out", type=Path, required=True, help="Output path for index-v2.json")
    parser.add_argument("--obtainium-out", type=Path, required=True, help="Output path for obtainium-claysong.json")
    parser.add_argument("--package-id", default=DEFAULT_PACKAGE_ID)
    parser.add_argument("--signer-sha256", default="", help="APK signing certificate SHA-256 hex")

    args = parser.parse_args(argv)
    manifest = json.loads(args.manifest.read_text(encoding="utf-8"))

    fdroid = generate_fdroid_index_v2(
        manifest=manifest,
        package_id=args.package_id,
        signer_sha256=args.signer_sha256,
    )
    obtainium = generate_obtainium_config(
        manifest=manifest,
        package_id=args.package_id,
    )

    args.fdroid_out.parent.mkdir(parents=True, exist_ok=True)
    args.obtainium_out.parent.mkdir(parents=True, exist_ok=True)
    args.fdroid_out.write_text(json.dumps(fdroid, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    args.obtainium_out.write_text(json.dumps(obtainium, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(f"Wrote {args.fdroid_out} and {args.obtainium_out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
