# Claysong phones (v0.1.1)

| Status | Hardware | Notes |
|---|---|---|
| **Tested** | Snapdragon 8 Gen 3 (Adreno 750), 12 GB | Full build, prepare and a 21-zone tour on the phone. |
| **Allowed, not yet tested** | Snapdragon 8 Gen 2 (Adreno 740), 8 Elite (Adreno 830), 8 Elite Gen 5 (Adreno 840), 12 GB or more | Same driver and engine; reports welcome. |
| **Refused** | Mali (including Google Tensor), Samsung Exynos (Xclipse), other Adreno, any phone under 12 GB | The compatibility check says so before the build. |

- **Memory:** 12 GB is the minimum. On Samsung phones the game must stay under the 6 GiB per-app limit; the checkpoint
  tour peaked at 5.2 GB.
- **Storage:** at least 3.6 GB free to build (6 GB recommended); the check refuses less.
- **Driver:** the bundled, pinned Turnip.
- **Default preset:** `Optimized` (the game's anti-aliasing off, grass casts no shadow, one sun cascade, small far objects
  culled, the reflection probe redrawn less often). `Full` keeps the original picture. A saved choice is kept.
- **Frame cap:** exact divisors of the screen refresh (120 Hz: 40 / 30 / 24 / 20 fps; 60 Hz: 30 / 20 fps).

## Reporting a result

Give the date, the Claysong version, the phone (chip, GPU, RAM), the cooling, the preset, the internal resolution, the
frame cap, the mean fps, the 1% low and the place in the game. Keep screenshots local: never post game frames in this
repository.
