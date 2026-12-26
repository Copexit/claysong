# Claysong vX.Y.Z Release

**A high-performance Android port of a time-travelling fantasy adventure with a magic clay flute (Switch 2), recompiled to run natively.**

> **Bring your own dump / No game files included:** Claysong ships zero copyrighted game assets. Provide your own verified dump (Title ID `0400486024DEC000`, update `v131072`) on-device to prepare and play offline.

---

## Release Metadata

- **Version:** `vX.Y.Z` (`versionCode: <VERSION_CODE>`)
- **Published (UTC):** `YYYY-MM-DDTHH:MM:SSZ`
- **Engine ABI Version:** `<ENGINE_ABI_VERSION>`
- **Pack Format Version:** `<PACK_FORMAT_VERSION>` (Note: if incremented from the previous release, Claysong will prompt you to rebuild your local pack from your dump)
- **GPL-3.0 Exact Source Tag:** `https://forgejo.claysong.example/claysong/claysong/src/tag/vX.Y.Z` (and mirror tags on GitHub)
- **Rollback Target:** `vX.Y.(Z-1)` (or `none` for initial release)

---

## Checksums & Verification

| Artifact | Size (bytes) | SHA-256 |
|---|---|---|
| `Claysong-vX.Y.Z-arm64-v8a.apk` | `<SIZE_BYTES>` | `<APK_SHA256_HEX>` |
| `manifest.json` | `<MANIFEST_SIZE>` | `<MANIFEST_SHA256_HEX>` |
| `manifest.json.sig` (Ed25519) | `<SIG_SIZE>` | `<SIG_SHA256_HEX>` |
| `Claysong-vX.Y.Z-source.tar.gz` | `<SRC_SIZE>` | `<SRC_SHA256_HEX>` |

**Pinned APK Signing Certificate SHA-256:**
```text
<PINNED_APK_CERT_SHA256>
```

**Verify offline before installing:**
```bash
python3 updater/tools/claysong_verify.py \
  --manifest manifest.json \
  --signature manifest.json.sig \
  --pubkey <PINNED_ED25519_PUBKEY> \
  --apk Claysong-vX.Y.Z-arm64-v8a.apk
```

---

## Download Mirrors & Updaters

All mirrors serve the exact same signed APK and Ed25519 manifest:

- **GitHub Releases:** `https://github.com/Copexit/claysong/releases/tag/vX.Y.Z`
- **Codeberg / Forgejo Mirror:** `https://forgejo.claysong.example/claysong/claysong/releases/tag/vX.Y.Z`
- **Direct HTTPS CDN:** `https://releases.claysong.example/vX.Y.Z/Claysong-vX.Y.Z-arm64-v8a.apk`
- **IPFS Gateway / CID:** `ipfs://<CID>/Claysong-vX.Y.Z-arm64-v8a.apk`
- **BitTorrent Web Seed / Magnet:** `magnet:?xt=urn:btih:<INFOHASH>&dn=Claysong-vX.Y.Z-arm64-v8a.apk`
- **F-Droid Repository:** `https://releases.claysong.example/fdroid/repo`
- **Obtainium:** Import the official Claysong release URL or signed manifest feed
- **Atom Feed:** `https://claysong.example/feed.xml`
- **Nostr Announcement Pubkey:** `<NPUB_OR_HEX>`

---

## Changelog

### Added
- List new user-facing features here.

### Changed
- List improvements, preset updates, or driver version bumps here.

### Fixed
- List bug fixes and stability improvements here.

### Known Issues
- List known issues or Tier 2 / Out-of-Scope caveats here.

---

## QA & Compliance Sign-Off

- [x] Tier 1 reference scenes passed `qa/check_reference_shot.py` + visual inspection
- [x] Leak Scan A (`release/leak_scan_a.py`) passed
- [x] Leak Audit B (`release/leak_audit_b.py`) passed
- [x] GPL-3.0 tag, reproducible build recipe, and `ATTRIBUTION.md` verified
