# Claysong Deplatform Drill Runbook and Key Custody Guide

This runbook verifies that Claysong releases, in-app updates, third-party update feeds, and announcements survive a sudden takedown of GitHub (or any single host) without requiring users to reinstall or lose trust.

## 1. Threat Model and Continuity Goals

- **Trust is anchored in the app, not the host.** Every release manifest is signed with pinned Ed25519 keys (`claysong-minisig-v1`). The APK itself is signed with the long-term Android release keystore.
- **No single point of failure.** Artifacts and manifests are mirrored across GitHub Releases, Codeberg or a self-hosted Forgejo instance, a project HTTPS CDN, an IPFS gateway (CID/IPNS), and optional BitTorrent webseeds.
- **Updatable mirror list.** Any verified manifest with a higher `mirror_list_version` replaces or extends the app's mirror list without an APK rebuild.
- **Third-party updater resilience.** F-Droid `index-v2.json` and Obtainium (`obtainium-claysong.json`) are generated directly from the verified manifest and point to non-GitHub mirrors as fallbacks or primaries.

## 2. Automated Local Deplatform Drill

Run the automated local drill before every release tag:

```bash
python3 -m unittest discover -s updater/tests -v
```

The automated test suite:
1. Generates an ephemeral Ed25519 keypair in a temporary directory outside the repository.
2. Starts Mock Server 1 on `127.0.0.1` returning HTTP 451 (Unavailable For Legal Reasons) and HTTP 404 to simulate a GitHub takedown.
3. Starts Mock Server 2 on `127.0.0.1` serving the signed manifest, `.minisig.json` envelope, and APK payload with HTTP `Range` resume support (simulating Forgejo/Codeberg).
4. Verifies failover from Mock 1 to Mock 2, partial download resume (`206 Partial Content`), Ed25519 signature verification, SHA-256 artifact verification, tampered manifest rejection, tampered artifact rejection, downgrade rejection, `pack_format_version` rebuild detection, F-Droid `index-v2.json` generation, and Obtainium config generation.

## 3. Full Operational Deplatform Drill (Pre-1.0 Checklist)

Perform this live dry-run in a staging environment before 1.0:

### Step A: Simulate GitHub Unavailable
1. Point the test manifest's first mirror (`github`) to a sinkhole URL returning HTTP 451 or HTTP 404.
2. Confirm that CI builds still trigger and complete on Forgejo Actions (or the self-hosted runner) from the mirrored git repository.
3. Confirm both leak audits (Gate A and Audit B) pass on the Forgejo CI artifact.

### Step B: Sign and Publish to Surviving Mirrors
1. Build the release APK and optional Turnip driver artifact using the reproducible build recipe.
2. Assemble `manifest.json` conforming to `schema/manifest.schema.json`:
   - Increment `version_code` strictly above the previous release.
   - Increment `mirror_list_version` if mirrors changed (e.g., removing a taken-down host or adding a new CDN/Forgejo mirror).
   - Set `pack_format_version` accurately so clients know whether a local pack rebuild is required.
   - Set `rollback_to_version` to the last known good release.
3. Sign `manifest.json` offline using the cold-storage Ed25519 release key:
   ```bash
   python3 updater/tools/claysong_sign.py sign \
     --manifest /path/to/staging/manifest.json \
     --key /mnt/offline-usb/claysong-release.key.pem \
     --out /path/to/staging/manifest.minisig.json
   ```
4. Verify the signed manifest and APK locally against the pinned public keys before upload:
   ```bash
   python3 updater/tools/claysong_verify.py \
     --manifest /path/to/staging/manifest.json \
     --sig /path/to/staging/manifest.minisig.json \
     --pinned-keys /path/to/pinned-keys.json \
     --installed-version-code 1 \
     --installed-app-version 0.1.0 \
     --installed-pack-format 1 \
     --artifact /path/to/staging/claysong-v0.1.1-arm64-v8a.apk
   ```
5. Generate F-Droid `index-v2.json` and Obtainium `obtainium-claysong.json`:
   ```bash
   python3 updater/tools/claysong_fdroid_gen.py \
     --manifest /path/to/staging/manifest.json \
     --fdroid-out /path/to/staging/fdroid/index-v2.json \
     --obtainium-out /path/to/staging/obtainium-claysong.json \
     --signer-sha256 <APK_SIGNING_CERT_SHA256>
   ```
6. Upload `manifest.json`, `manifest.minisig.json`, APK, optional delta patch, optional signed Turnip driver, and F-Droid index to:
   - Codeberg / self-hosted Forgejo Releases
   - Project HTTPS CDN
   - IPFS pinning service (record CID and update IPNS)

### Step C: Verify Client Update and Announcements
1. On a test device running version `N`, trigger an update check with GitHub blocked (HTTP 451 / DNS sinkhole).
2. Confirm the in-app updater fails over to Forgejo/CDN, verifies the Ed25519 signature and SHA-256, updates its stored mirror list, and stages the APK via `PackageInstaller`.
3. Confirm Obtainium and an F-Droid client pointed at the surviving mirror detect version `N+1`.
4. Publish the signed release notice (including manifest SHA-256 and surviving mirror URLs) to:
   - Nostr (`announcements.nostr_pubkey`)
   - Matrix room (`announcements.matrix_room`)
   - RSS/Atom feed (`announcements.rss_url`)

---

## 4. Offline Keystore Backup and Custody

Claysong uses two distinct key families. Neither private key may ever be committed to git or stored on a CI server.

1. **Ed25519 Release Manifest Signing Keys**
   - Generate offline with `claysong_sign.py keygen --out-dir /mnt/encrypted-usb/claysong-keys`.
   - Maintain at least two pinned public keys in the app (`primary` and `backup`/`rotation`) so a lost primary key can be replaced without breaking existing installs.
   - Store encrypted backups (e.g., age or GPG encrypted archives) on at least two physically separate offline media (hardware-encrypted USB drives or paper QR backups in a fireproof safe).

2. **Android APK Signing Keystore (JKS / PKCS12)**
   - Generate offline on an air-gapped machine:
     ```bash
     keytool -genkeypair -v \
       -keystore /mnt/offline-usb/claysong-upload-v1.p12 \
       -storetype PKCS12 \
       -alias claysong-v1 \
       -keyalg RSA -keysize 4096 \
       -validity 10000
     ```
   - Record the signing certificate SHA-256 fingerprint (`keytool -list -v`) for F-Droid `signer.sha256` and cross-install verification.
   - Store the keystore file and its passphrase separately across at least two offline backup locations. Test restoring from backup onto a clean machine once per year.

---

## 5. Android APK Signature Scheme v3 Key Rotation Guide

Android requires every update to an installed package to share the same signing certificate unless an **APK Signature Scheme v3 signing certificate lineage** proves authorization from the old key to the new key. Claysong targets `minSdk = 30` (Android 11+), which has full v3 lineage support.

### When to Rotate
- Scheduled key hygiene (e.g., every 3 to 5 years) or suspected exposure of the current signing key while the old key is still in your custody.

### Rotation Procedure
1. Generate the new PKCS12 keystore (`claysong-v2.p12`) offline on an air-gapped machine.
2. Create the v3 signing lineage file using Android SDK `apksigner`:
   ```bash
   apksigner rotate \
     --out /mnt/offline-usb/claysong-v1-to-v2.lineage \
     --old-signer --ks /mnt/offline-usb/claysong-upload-v1.p12 --ks-key-alias claysong-v1 \
     --new-signer --ks /mnt/offline-usb/claysong-v2.p12 --ks-key-alias claysong-v2
   ```
3. Sign all subsequent release APKs with both the lineage and the new key (keeping v1/v2 compatibility flags appropriate for `minSdk 30`):
   ```bash
   apksigner sign \
     --v1-signing-enabled false \
     --v2-signing-enabled true \
     --v3-signing-enabled true \
     --ks /mnt/offline-usb/claysong-upload-v1.p12 --ks-key-alias claysong-v1 \
     --next-signer \
     --ks /mnt/offline-usb/claysong-v2.p12 --ks-key-alias claysong-v2 \
     --lineage /mnt/offline-usb/claysong-v1-to-v2.lineage \
     --out claysong-signed.apk \
     claysong-aligned.apk
   ```
4. Verify the signed APK and lineage before publishing:
   ```bash
   apksigner verify --verbose --print-certs claysong-signed.apk
   ```
   Confirm `Verified using v3 scheme (APK Signature Scheme v3): true` and both `claysong-v1` (ancestor) and `claysong-v2` (current signer) appear in the lineage.
5. Keep `claysong-v1-to-v2.lineage` backed up alongside the keystores; every future release must carry the lineage so users upgrading from v1-signed builds succeed seamlessly.
