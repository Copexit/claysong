# Claysong Security Policy

Claysong is built to deliver verified updates safely even if primary hosting platforms become unavailable. Trust is anchored in cryptographic keys pinned inside the app, never in the hosting provider.

## 1. Ed25519 Manifest Key Pinning

- Every Claysong release is described by a JSON manifest conforming to [manifest.schema.json](../updater/schema/manifest.schema.json).
- Each manifest is signed offline with an **Ed25519** release signing key (`claysong_sign.py`) and verified by the in-app updater (`updater-core`) and standalone CLI tool (`claysong_verify.py`) against pinned public keys.
- **Downgrade protection:** The updater enforces strictly monotonic `version_code` and `mirror_list_version` checks. A manifest signed with a valid key that attempts to roll back `version_code` below the installed version is rejected unless the user explicitly invokes manual rollback to a signed `rollback_to_version`.
- **Mirror list updates:** Mirrors can be added or rotated through any validly signed manifest with a higher `mirror_list_version`, allowing uninterrupted updates after a host takedown.
- **Artifact integrity:** Every downloaded APK, delta patch, and bundled Turnip driver is checked against its manifest SHA-256 hash and exact byte size before installation or extraction.

## 2. APK Signing Certificate Verification

- All official Claysong APKs are signed with the same offline-backed release keystore (Android APK Signature Scheme v2/v3).
- Android's `PackageInstaller` enforces signature continuity on upgrade; in addition, the in-app updater verifies the downloaded APK's signing certificate digest against the pinned Claysong certificate before handing it to `PackageInstaller`.
- **Key rotation readiness:** If the APK signing key ever needs rotation, rotation will follow Android APK Signature Scheme v3 signing lineage with a signed notice published across all announcement channels.
- **Sibling cross-install ("Install Recompia"):** When installing or updating Recompia from Claysong, the installer fetches directly from Recompia's official release channel and verifies the APK against Recompia's known official signing certificate. Claysong never distributes or installs a re-signed copy.

## 3. GPU Driver Verification Policy

Custom Vulkan drivers (such as Mesa Turnip) run native code inside the app process and are treated as security-sensitive binaries:

- **Bundled / updater-delivered drivers:** Downloaded and loaded only when listed in a validly signed Claysong release manifest with a matching SHA-256 checksum and byte size.
- **User-picked driver archives (`.zip`):** Allowed only via explicit user selection in Settings, accompanied by a clear warning that Claysong cannot verify the origin or integrity of third-party driver packages.
- **No silent code downloads:** Claysong never downloads unverified native libraries, scripts, or executables in the background.

## 4. Verifying Releases Manually

Users and mirrors can verify any release manifest and APK offline using the bundled verification tool:

```bash
python3 updater/tools/claysong_verify.py \
  --manifest manifest.json \
  --signature manifest.json.sig \
  --pubkey <pinned-ed25519-pubkey> \
  --apk Claysong-v0.1.1-arm64-v8a.apk
```

Verify the APK signing certificate fingerprint using `apksigner`:

```bash
apksigner verify --print-certs Claysong-v0.1.1-arm64-v8a.apk
```

Compare the printed SHA-256 certificate digest against the pinned fingerprint published in the release post and signed Atom/Nostr announcements.

## 5. Responsible Vulnerability Disclosure

If you discover a security vulnerability in Claysong (such as signature verification bypass, path traversal during pack preparation or diagnostics export, privilege escalation, or supply-chain compromise):

1. **Do not** open a public issue or post exploit details in public chat rooms.
2. Contact the maintainers privately via the security contact channel listed in the repository's mirror profile or encrypted Matrix direct message (see [site/index.html](site/index.html)).
3. Include a clear description of the issue, affected version/tag, reproduction steps (without any game files), and any suggested mitigation.
4. We aim to acknowledge reports within 72 hours and coordinate a fix and signed release before public disclosure.

### Out of Scope
- Issues requiring a malicious or modified game dump when the user explicitly bypassed dump verification warnings.
- Vulnerabilities in third-party user-selected GPU driver zips.
- Missing game files or hardware below Tier 1 specifications.
