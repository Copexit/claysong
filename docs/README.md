<p align="center">
  <img src="../art/brand/claysong_logo.png" alt="Claysong" width="520">
</p>

<p align="center">
  <strong>A high-performance Android port of a time-travelling fantasy adventure with a magic clay flute (Switch 2), recompiled to run natively.</strong>
</p>

<p align="center">
  <a href="https://github.com/Copexit/claysong/releases/latest">Download</a> |
  <a href="../qa/DEVICE-TIERS.md">Phones</a> |
  <a href="SECURITY.md">Security</a> |
  <a href="PRIVACY.md">Privacy</a> |
  <a href="CONTRIBUTING.md">Contributing</a> |
  <a href="GPL-COMPLIANCE.md">GPL-3.0</a>
</p>

<p align="center"><em>Not affiliated with or endorsed by any console maker or game publisher.</em></p>

Claysong brings the Longshot recompiler, the continuation of Hookshot ([credits](../release/ATTRIBUTION.md)), to Android.
The game is rebuilt as a native ARM64 program **on your phone, from your own game file**, and drawn with Vulkan on a
bundled Turnip driver. No emulator, no PC, no terminal, and no internet after the build.

> **No game files included.** The APK holds no game code, art, audio, shaders or saves, and downloads none. You need your
> own copy: program `0400486024DEC000`, update `v131072`, as a `.nup`.

## What you get

- **High performance first.** About 5x less GPU work per frame than the next-best Android port on the same phone
  ([benchmarks](#benchmarks-claysong-vs-anka)), every shader prepared before you play, no stutter in the world.
- **The whole build on the phone.** One APK carries the builder and the compiler. The game build takes under an hour on
  our Snapdragon 8 Gen 3 test phone; build and shader prepare together about two hours, once.
- **Ready before play.** Every shader and pipeline is prepared before the first launch, with progress for each step,
  pause and resume, and slow-downs when the phone is hot or short on memory.
- **Smooth in the world.** On the test phone, a 21-zone tour with camera panning ran with 0 crashes, 0 memory kills and no
  visible frame over 500 ms in the checkpoint run.
- **Made for phones.** Touch gamepad with a layout editor, a 5-note flute overlay, USB and Bluetooth controllers with
  rumble, gyro aiming, separate layouts for the cover and inner screens of foldables, HDR, a performance overlay, and the
  SGSR upscaler.
- **`Optimized` preset by default.** Seven measured switches: about 11.4% less GPU and 4.5% less CPU work per frame, 8 to
  13% more fps where the GPU is the limit. Each one is also its own setting.

## Benchmarks: Claysong vs Anka

Same phone (Snapdragon 8 Gen 3, Adreno 750, 12 GB), same spot (the first village).

| | Anka Native 0.3.0 | Claysong 0.1.0 |
|---|---|---|
| Internal resolution | 683x384 (its lowest) | 972x835 (3.1x the pixels) |
| GPU work per frame | 70 to 82 million cycles | **16.5 million cycles (about 5x less)** |
| fps | 3.2 on a hot phone (GPU at 231 MHz) | **18.6** while walking and panning (GPU at 366 MHz) |
| fps, phone chilled to 10 C | 10.9 (GPU at 903 MHz) | not needed |
| Shaders | compiled while playing: 169 s of compiles and a white picture on the first visit | **all prepared before the first launch** |
| Memory | killed twice in the village unless RAM saver is on | **21 of 21 zones, 0 memory kills** |
| One-time preparation | about 3 hours, with heat pauses | about 2 hours (build and prepare) |


## Phones

Snapdragon 8 Gen 2, 8 Gen 3, 8 Elite or 8 Elite Gen 5, 12 GB of RAM or more, and 3.6 GB free storage (6 GB
recommended). Tested on a Snapdragon 8 Gen 3
phone. Details in [DEVICE-TIERS.md](../qa/DEVICE-TIERS.md).

## Quick start

1. Download the APK from [Releases](https://github.com/Copexit/claysong/releases/latest) and check it against `SHA256SUMS.txt`.
2. Put your `.nup` in `/sdcard/Switch2/` or any folder you can pick.
3. Open Claysong. It checks the phone, finds your file and verifies it.
4. Press Build and keep the phone charging. When the prepare finishes, press Play.

## Building from source

Plain Gradle project (AGP 8.11, Gradle 8.14.3, JDK 21, `arm64-v8a` only):

```bash
gradle -p launcher :claysong-android:assemblePublicDistRelease
```

- The native libraries (renderer, on-device builder, compiler, Turnip, adrenotools hooks) come from the engine source,
  built with NDK `28.2.13676358`, as one checksum-pinned tarball per release (`natives-v1`). Unpack its `jniLibs/` into
  `launcher/claysong-android/src/main/jniLibs/`. Without it the APK builds but cannot play.
- CI (`.github/workflows/android.yml`) runs the leak gates and tests, builds and signs the APK, and a `vX.Y.Z` tag makes a
  draft release.
- Never build or share the `localDev` flavor: it bundles a game-derived library.

<!-- support:begin -->
## Support the project

Claysong is free and open source, built in free time. If it made your day, a coffee keeps it going. A coffee of $3, $10 or $25 (or the same in EUR), any amount helps. Tips fund testing on real phones and new features; they are optional and unlock nothing.

- Lightning address: `copexit@coinos.io`
- [Tip page (Lightning, a message can be added)](https://v3.coinos.io/copexit/receive)

Thank you to everyone who tests, reports, contributes or tips.
<!-- support:end -->

## License and credits

GPL-3.0. Built on Hookshot, Longshot, HeyListen and ARM_Linux_Longshot; see [ATTRIBUTION.md](../release/ATTRIBUTION.md),
[THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md) and [CONTRIBUTORS.md](../CONTRIBUTORS.md).

Sibling project: **Recompia**, a cozy life-simulation and sandbox builder with fantastical creatures (Switch 2),
recompiled for Windows, Linux and macOS. Claysong can install it for you from its official releases.
