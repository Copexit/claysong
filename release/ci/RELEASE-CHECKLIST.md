# Claysong Release Checklist and Build Recipe

This checklist governs every public release of Claysong, the Android native
recompilation app for a time-travelling fantasy adventure with a magic clay
flute (Switch 2). No public push, tag, or binary upload may occur until every
gate below is green and the maintainer gives explicit sign-off. The steps
match the published CI workflow, `.github/workflows/android.yml`.

## 1. Pinned Toolchain

| Component | Pinned Version | Notes |
|---|---|---|
| JDK | Temurin 21 | `build.gradle.kts` targets JVM 21 |
| Gradle | 8.14.3 | No wrapper in the repository: use an installed Gradle of this version |
| Android Compile/Target SDK | API 35 (`build-tools;35.0.0`) | |
| Android NDK | `28.2.13676358` | Used for the native libraries tarball (built from the engine source) |
| Native libraries | one tarball per release | Fetched by URL and checked against its SHA-256 (`CLAYSONG_NATIVES_URL`, `CLAYSONG_NATIVES_SHA256`), see `licenses/PROVENANCE.md` |

Local build of the releasable APK (after unpacking the natives tarball's
`jniLibs/` into `launcher/claysong-android/src/main/jniLibs/`):

```bash
gradle -p launcher --no-daemon :launcher-core:test :claysong-android:testPublicDistDebugUnitTest
gradle -p launcher --no-daemon :claysong-android:assemblePublicDistRelease -PincludeShippedPipelineStates=false
```

The APK is written to `launcher/claysong-android/build/outputs/apk/publicDist/release/`.
Debug symbols (`*.so` unstripped) are archived privately for crash decoding and
never bundled into the distributed APK.

## 2. Squashed Public Snapshot

The public tree is a squashed snapshot of the private development tree, one
per release. The export renames the game and upstream terms, refreshes
`release/ATTRIBUTION.md` (`python3 release/generate_attribution.py --src-root <upstream clones>`), and runs
the leak gates below on the exported tree before anything is published.
Confirm the GPL-3.0 `LICENSE`, the SPDX headers, the copyright notices and
`ATTRIBUTION.md` are intact in the exported tree.

## 3. Dual Independent Leak Gates (Mandatory)

Run both scanners against the source tree AND against the final `dist/`
directory (the CI runs them on every push):

1. **Leak Gate A (fast deterministic scanner):**
   ```bash
   python3 release/leak_scan_a.py . --json-out build/reports/gate-a-source.json
   ```
   Verifies zero forbidden game file extensions (`.nup`, `.nsp`, `.xci`, `.nca`,
   `.sav`, `.szs`, `.bfres`, `.bntx`) and game-derived binaries, zero unknown
   binaries over 512 KB, zero personal paths, zero private keys/keystores, zero
   em dashes (U+2014), and zero AI tool names. The export also checks the banned
   game terms with a private list that is not published.

2. **Independent Audit B (archive, entropy, license, and attribution auditor):**
   ```bash
   python3 release/leak_audit_b.py . --require-attribution --spdx-exempt engine \
     --json-out build/reports/audit-b-source.json --md-out build/reports/audit-b-source.md
   ```
   Verifies zero nested leaks inside `.zip`/`.jar`/`.apk`/`.tar*`, zero
   forbidden game magic bytes or suspicious high-entropy blobs, valid GPL-3.0
   `LICENSE` and SPDX headers, and zero email addresses in `ATTRIBUTION.md`.

3. **Game-free host tests:**
   ```bash
   python3 -m unittest discover -s release/tests -v
   bash launcher/tests/run_tests.sh
   ```

## 4. Signing and Checksums

1. Sign the release APK with the permanent offline release keystore (zipalign,
   then `apksigner sign`; in CI the keystore comes from repository secrets and
   never enters the workspace). Never commit `.keystore` or `.jks` files.
2. Verify the signature with `apksigner verify --print-certs`.
3. Compute `SHA256SUMS.txt` over the release APKs.
4. Run Leak Gate A and Audit B on `dist/` (Audit B with
   `--skip-license-check --skip-spdx-check`).

## 5. Publication

- [ ] A version tag `vX.Y.Z` builds the APK and creates a draft GitHub release
      with the APK and `SHA256SUMS.txt`
- [ ] Release notes added and the leak reports checked before the draft is published by hand

## 6. Maintainer Sign-Off Gate

- [ ] Leak Gate A report reviewed (`finding_count == 0`)
- [ ] Independent Audit B Markdown report reviewed (`issue_count == 0`)
- [ ] `ATTRIBUTION.md` verified (zero emails, all upstream projects credited)
- [ ] Tier-1 device QA matrix passed with verified screenshots (kept local)
- [ ] Exact GPL-3.0 source tag matches the distributed APK
- [ ] Explicit maintainer approval recorded before any public push or release
