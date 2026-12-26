# GPL-3.0 Compliance & Third-Party Licenses

Claysong's native recompiler engine builds upon upstream **GPL-3.0** projects (including Longshot and related open-source components). Claysong strictly honors all GPL-3.0 source availability, attribution, and license preservation obligations.

## 1. Exact Tag-to-APK Correspondence

Every distributed Claysong APK corresponds 1-to-1 with a public source tag:

- **Release tag format:** `vX.Y.Z` (for example, `v0.1.0`).
- **Exact source archive:** Each release publishes the complete, clean-room public source tree corresponding to that exact APK, exported from the development tree as a squashed snapshot and verified to compile and pass all game-free unit tests.
- **No hidden binary blobs:** Every native library and prebuilt archive in the APK is listed in [licenses/PROVENANCE.md](../licenses/PROVENANCE.md) with its origin, license and build recipe. The engine libraries (`libclaysong_vk.so`, `libclaysong_builder.so`), the game shim and the runtime archives inside `assets/claysong-toolchain.zip` are built from the published source. The others are built from pinned upstream source (Mesa Turnip with its patch, libadrenotools, LLVM 19.1.7 for `libllvm_exec.so`) or copied unchanged from Android NDK r28c (`libc++_shared.so` and the toolchain's sysroot), each with its SHA-256.
- **Source availability:** The tagged public source repository is published next to every APK on GitHub.

## 2. Reproducible Build Recipe

Claysong releases are built using pinned toolchains so third parties can reproduce and audit distributed APKs:

- **Pinned components:** Android NDK version, Gradle/JDK versions, and pinned Turnip driver version are recorded in the release tag's CI workflow and manifest metadata.
- **CI definition:** The release workflow is `.github/workflows/android.yml` (GitHub Actions).
- **Native libraries:** The natives tarball the workflow unpacks into the APK is built by [release/natives/build_natives.sh](../release/natives/build_natives.sh), and the on-device toolchain by the scripts in [release/natives/toolchain/scripts/](../release/natives/toolchain/scripts/) (derived from Recompia's GPL-3.0-or-later recipe, see [release/natives/toolchain/NOTICE](../release/natives/toolchain/NOTICE)). Every path is set by environment variables; [release/natives/README.md](../release/natives/README.md) gives the order.
- **Release verification checklist:** Every release follows `release/ci/RELEASE-CHECKLIST.md`, which mandates:
  1. Reproducible APK build and SHA-256 checksum generation
  2. Game-free unit test suite pass
  3. Dual independent leak audits (`release/leak_scan_a.py` and `release/leak_audit_b.py`)
  4. License and SPDX header verification
  5. APK signing, `SHA256SUMS.txt`, and a draft GitHub release published by hand

## 3. Third-Party & Asset License Preservation

All upstream SPDX headers, copyright notices, and `LICENSE` files are preserved verbatim in the public source tree and surfaced in the app's **About > Open-Source Licenses** screen.

| Component / Scope | License | Reference |
|---|---|---|
| Claysong Android launcher, engine integration, and build/release scripts | `GPL-3.0-only` / `GPL-3.0-or-later` (matching upstream headers) | Root `LICENSE` |
| Upstream contributors & libraries (Hookshot, Longshot, HeyListen, ARM_Linux_Longshot, suyu, eden, sirit, FidelityFX, etc.) | Upstream respective open-source licenses | [ATTRIBUTION.md](../release/ATTRIBUTION.md) |
| Typography: Noto Sans, Noto Serif, JetBrains Mono | SIL Open Font License 1.1 (`OFL-1.1`) | [FONTS-AND-LICENSES.md](../art/FONTS-AND-LICENSES.md) |
| Visual assets: `art/brand/`, the app's launcher and logo images, `art/palettes.json` | Dual-licensed `CC-BY-SA-4.0` OR `Apache-2.0` | [FONTS-AND-LICENSES.md](../art/FONTS-AND-LICENSES.md) |
| UI audio chimes: `art/audio/*.wav` | Public Domain Dedication (`CC0-1.0`) | [FONTS-AND-LICENSES.md](../art/FONTS-AND-LICENSES.md) |
| Audio generator script (`art/generate_chimes.py`) | `Apache-2.0` | [FONTS-AND-LICENSES.md](../art/FONTS-AND-LICENSES.md) |

## 4. Upstream Attribution

Claysong's [ATTRIBUTION.md](../release/ATTRIBUTION.md) is automatically generated from upstream git histories (`release/generate_attribution.py`) with author names and handles preserved (personal email addresses omitted for privacy) alongside all third-party library credits maintained upstream.

## 5. Compliance Questions

If you believe a source archive, tag, copyright notice, or license file is missing or inaccurate for any Claysong release, please open a compliance issue or contact the maintainers via the channels listed on [site/index.html](site/index.html) so we can resolve it promptly.
