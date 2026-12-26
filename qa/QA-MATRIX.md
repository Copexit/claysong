# Claysong Per-Release QA Matrix

This checklist defines the required verification gates for every Claysong release candidate.

## Mandatory Picture-First Rule

1. **No FPS number counts without a verified screenshot** captured at the same in-game timestamp (same number of seconds after Load, with no camera movement during static spawn checks).
2. Every candidate screenshot must pass `python3 qa/check_reference_shot.py <candidate.png> --reference <ref.png>` **and** a human visual check confirming complete rendering: foliage, tall grass, flowers, NPCs, shadows, atmospheric fog, and HUD elements.
3. An unwarmed or white-world frame (pipelines still compiling) or a frame missing geometry/effects is a **failed run**, regardless of frame rate.
4. Time of day progresses while running: only compare daytime shots against daytime references and night shots against night references at matching timestamps.

---

## 1. Host-Only Automated Smoke Gate (Pre-Device)

Run locally before any device testing:

```bash
./qa/run_host_smoke.sh
```

| # | Check | Expected Result | Status |
|---|---|---|---|
| 1.1 | Chime determinism (`art/generate_chimes.py --check`) | Exit 0, zero drift | [ ] |
| 1.2 | Launcher unit tests (`launcher/tests/run_tests.sh`) | Exit 0 | [ ] |
| 1.3 | Updater, cross-install, release, and QA unit tests | Exit 0 across all suites | [ ] |
| 1.4 | Leak Gate A + Audit B (`release/`) | Zero prohibited strings, binary blobs, or metadata leaks | [ ] |

---

## 2. Boot, Onboarding Wizard, and Prepare

| # | Check | Expected Result | Status |
|---|---|---|---|
| 2.1 | Clean install & cold boot | App launches cleanly without terminal or ADB; shows welcome screen. | [ ] |
| 2.2 | Device readiness check | Accurately reads GPU, driver, RAM, free storage, Android version, and thermal headroom; warns clearly on out-of-scope hardware. | [ ] |
| 2.3 | Storage permission flow | Handles All-Files / SAF permission grant and denial cleanly with retry guidance. | [ ] |
| 2.4 | Dump picker & verification | Accepts valid dump (`.nup` or folder); rejects wrong, partial, or corrupted dumps with clear error messages (title ID, update version, file count/hash). | [ ] |
| 2.5 | Prepare flow | Displays storage estimate before starting, progress %, ETA, pause/resume, and thermal/charging awareness; finishes cleanly on device. | [ ] |
| 2.6 | PC-prepared pack import | Importing a pack prepared on PC validates cleanly and boots straight to Play. | [ ] |
| 2.7 | First-boot pipeline precompile & cache reload | First boot shows pipeline precompile progress; second boot loads persisted pipeline cache (`RX_VK_PCACHE_LOAD`) without white-world frames. | [ ] |

---

## 3. Reference Spots: Visual Completeness and Performance

Run on each Tier 1 target device under both **passive** and **actively cooled** conditions. Capture a verified screenshot at each spot.

| Spot ID | Oblique Area Label | What to Verify | Reference Check | Status |
|---|---|---|---|---|
| Spot 0 | **Village Spawn (Slot 0)** (no input, fixed seconds after Load) | Stone steps on left, low brick pillar, red-tiled roof house with ivy and wooden fence, tall wooden building with hanging cloth and lanterns on right, guard NPC and walking villager, round stone watchtower behind, tall grass and purple flowers in foreground, glowing companion, distant cliff trees, full HUD. | `check_reference_shot.py` PASS + visual check | [ ] |
| Spot 1 | **Open Field Panorama** (wide draw-distance exterior) | Horizon fog, terrain LOD transitions, skybox, distant landmarks, stable frame pacing. | `check_reference_shot.py` PASS + visual check | [ ] |
| Spot 2 | **Dense Woodland / Foliage Stress** | Alpha-tested leaves, canopy shadows, point-mesh foliage intact, no z-fighting or pop-in. | `check_reference_shot.py` PASS + visual check | [ ] |
| Spot 3 | **Interior Temple / Dungeon Lighting** | Dynamic point lights, shadow maps, transparent effects, no missing walls or black geometry. | `check_reference_shot.py` PASS + visual check | [ ] |
| Spot 4 | **Waterfront / Town Square** | Water surface reflections/refraction, multiple NPCs, particle effects, HUD readability. | `check_reference_shot.py` PASS + visual check | [ ] |

---

## 4. Foldable and Display Continuity

| # | Check | Expected Result | Status |
|---|---|---|---|
| 4.1 | Foldable cover -> inner unfold (in-game) | Seamless swapchain resize, aspect ratio preserved, per-screen resolution preset and touch layout applied, no crash or black frame. | [ ] |
| 4.2 | Foldable inner -> cover fold (in-game) | Seamless return to cover display without losing game state or audio. | [ ] |
| 4.3 | Display options | HDR Auto/On/Off, frame-rate vote to panel, exact refresh-divisor frame cap, and perf HUD (off / compact / full) all behave as configured. | [ ] |
| 4.4 | Dual-screen handheld companion (where applicable) | Secondary display companion opens cleanly with original UI (no copyrighted assets) and stays synced. | [ ] |

---

## 5. Lifecycle: Suspend / Resume x10

| # | Check | Expected Result | Status |
|---|---|---|---|
| 5.1 | Home button -> return x5 | Audio pauses cleanly in background and resumes without crackle; graphics surface recreates cleanly. | [ ] |
| 5.2 | Screen lock -> unlock x5 | No Vulkan device-lost crash, no frozen input, frame pacing recovers within 2 seconds. | [ ] |
| 5.3 | Resume after OS process kill | App restarts cleanly, restores last settings and save slot without corruption. | [ ] |

---

## 6. Save / Load Integrity and PC Save Import

| # | Check | Expected Result | Status |
|---|---|---|---|
| 6.1 | In-game save & reload | Transactional save succeeds; force-closing mid-session does not corrupt the last committed save. | [ ] |
| 6.2 | Automatic pre-operation backup | Backup is created automatically before update, restore, or pack rebuild. | [ ] |
| 6.3 | PC save folder import | Importing a compatible PC save folder loads cleanly at the exact saved state (including Village Spawn Slot 0). | [ ] |
| 6.4 | Save export & restore | Exported save archive re-imports cleanly on a fresh install. | [ ] |

---

## 7. Input, Controllers, Rumble, and Gyro

| # | Check | Expected Result | Status |
|---|---|---|---|
| 7.1 | USB gamepad hot-plug & unplug | Connecting and disconnecting mid-game requires no restart; on-screen touch overlay hides/shows appropriately. | [ ] |
| 7.2 | Bluetooth gamepad hot-plug & reconnect | Pairing/reconnecting mid-game restores full input; Home/guide button (or L3+R3 fallback) opens the in-game panel. | [ ] |
| 7.3 | Glyph sets & remapping | Xbox / PlayStation / Switch-style glyph labels match selection; custom bindings persist across restarts. | [ ] |
| 7.4 | Rumble | Both gamepad rumble and phone vibration feedback trigger on in-game rumble events and respect intensity/off settings. | [ ] |
| 7.5 | Gyro aiming | Device gyro and supported controller gyro (DualSense / DualShock) track smoothly in aiming/first-person views with configurable sensitivity and invert options. | [ ] |
| 7.6 | Touch controls & 5-note clay-flute overlay | Layout editor saves per-screen layouts; 5-note song overlay registers notes reliably; pad controls always win over menu taps. | [ ] |

---

## 8. 60-Minute Soak Test

| # | Check | Expected Result | Status |
|---|---|---|---|
| 8.1 | Memory stability (12 GB device) | PSS/RSS plateaus within budget; zero `lmkd` kills across 60 continuous minutes of gameplay + area transitions. | [ ] |
| 8.2 | Thermal behavior | Sustained thermal headroom stays safe; frame pacing degrades gracefully under passive throttling without hard stutters or crashes. | [ ] |
| 8.3 | Audio & clock drift | No audio desync, buffer underrun buildup, or stuck rumble after 60 minutes. | [ ] |
| 8.4 | Diagnostics bundle | Exporting a shareable log bundle succeeds and scrubs personal paths/identifiers. | [ ] |

---

## 9. In-App Updater and Rollback (Deplatform Resilience)

| # | Check | Expected Result | Status |
|---|---|---|---|
| 9.1 | Update vN -> vN+1 from non-GitHub mirror | Simulate GitHub unreachable; updater falls back to secondary mirror (Codeberg / Forgejo / CDN / IPFS), verifies Ed25519 manifest signature and APK hash, shows changelog, and installs via `PackageInstaller`. | [ ] |
| 9.2 | Tampered / unsigned artifact rejection | Updater rejects a modified manifest, invalid signature, or mismatched SHA-256 without prompting install. | [ ] |
| 9.3 | Downgrade-attack protection | Updater rejects an older manifest version unless the user explicitly invokes rollback. | [ ] |
| 9.4 | Rollback vN+1 -> vN | Rolling back to the previous signed release preserves user saves (with pre-rollback backup) and prompts pack rebuild if the pack format version changed. | [ ] |

---

## Release Candidate Sign-Off Record

| Field | Value |
|---|---|
| Release Version / Tag | `v0.1.0-rc1` |
| Commit / Export Hash | `TBD` |
| Devices Tested | `TBD` |
| Host Smoke Result | `PASS / FAIL` |
| Verified Shots Checked | `0 / 5` |
| Blocking Issues | `None` |
| QA Sign-Off | `Name / Date` |
