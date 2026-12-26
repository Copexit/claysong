# Claysong and Recompia: Family Storage Conventions

This document defines the storage boundary between **Claysong** ("A high-performance Android port of a time-travelling fantasy adventure with a magic clay flute (Switch 2), recompiled to run natively.") and **Recompia** ("A cozy life-simulation and sandbox builder with fantastical creatures (Switch 2), recompiled to run natively on Windows, Linux, macOS and Android.").

## 1. Shared Read-Only Dump Discovery Directory

Both apps support player-provided game dumps stored in a common user-facing directory on shared storage:

- Default discovery root: `/sdcard/Switch2/` (also accessible via Android Storage Access Framework (SAF) user-picked folders).
- Each app scans `/sdcard/Switch2/` strictly **read-only** during onboarding or when the player chooses "Pick Dump".
- Neither app ever downloads game data, modifies files inside `/sdcard/Switch2/`, or writes derived assets back into `/sdcard/Switch2/`.
- Each app verifies only its own expected title ID, update version, and file integrity before running its local Prepare step. Unrelated dumps belonging to the other app are ignored cleanly.

## 2. Strict App-Private Isolation

All generated packs, caches, shaders, logs, settings, and player saves live exclusively inside each app's own private storage sandbox.

| Data Category | Claysong (`io.github.claysong.android`) | Recompia (`org.recompia.pkp`) | Cross-App Access |
|---|---|---|---|
| Prepared game pack | App-private external/internal storage (`Android/data/io.github.claysong.android/files/packs/`) | App-private external/internal storage (`Android/data/org.recompia.pkp/files/packs/`) | Forbidden |
| Shader & pipeline caches | `Android/data/io.github.claysong.android/cache/pipelines/` | `Android/data/org.recompia.pkp/cache/pipelines/` | Forbidden |
| Player saves & backups | `Android/data/io.github.claysong.android/files/saves/` | `Android/data/org.recompia.pkp/files/saves/` | Forbidden |
| Preferences & updater state | Internal `SharedPreferences` (`io.github.claysong.android`) | Internal `SharedPreferences` (`org.recompia.pkp`) | Forbidden |
| Staged cross-install APK | Temporary cache (`cacheDir/family_cross_install/`), deleted immediately after commit or failure | Temporary cache (`cacheDir/family_cross_install/`), deleted immediately after commit or failure | Forbidden |

## 3. Independence Guarantees

1. **No cross-reading or cross-writing of private data:** Claysong never reads or writes Recompia's packs, caches, saves, or preferences, and Recompia never reads or writes Claysong's.
2. **No shared Android `sharedUserId`:** Both apps keep distinct Linux UIDs and independent Android signing keys.
3. **Independent update hosting:** Claysong's updater never depends on Recompia's release infrastructure, and Recompia's updater never depends on Claysong's release infrastructure.
4. **Full standalone operation:** Uninstalling or opting out of cross-install in either app has zero impact on the other app's ability to prepare, play, save, or update.
