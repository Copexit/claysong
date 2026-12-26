# Contributing to Claysong

Thank you for helping improve Claysong. Because this project is a clean-room recompilation launcher and runtime wrapper, every contributor must follow strict legal, content, and code-quality rules before submitting an issue or pull request.

## 1. Strict Zero-Leak Rules

**No copyrighted game content may ever appear in commits, pull requests, issues, release notes, tests, or assets.** Specifically, never upload, paste, or reference:

- Game dumps (`.nup`, `.nsp`, `.xci`, extracted folders, keys, or certificates)
- Lifted or decompiled C/C++ game code, binary blobs, or copyrighted strings copied from game files
- Game shaders, textures, models, fonts, or audio files
- Game save files containing copyrighted data
- Screenshots or videos of copyrighted game art (keep benchmark reference shots in local, untracked directories only)

Every public export and release passes two independent automated leak checks (`leak_scan_a.py` and `leak_audit_b.py`) plus manual review. Pull requests containing any forbidden material will be closed and purged immediately.

## 2. Oblique Wording & Original Art Rules

- **Never spell out the game's title, franchise name, character names, or place names** in code, comments, commit messages, PR titles, issue text, documentation, UI strings, or artwork.
- Use the approved oblique description when describing what Claysong runs:
  > *"A high-performance Android port of a time-travelling fantasy adventure with a magic clay flute (Switch 2), recompiled to run natively."*
- Refer to game-specific addresses, offsets, and title/update IDs by numbers only (`0400486024DEC000`, `v131072`).
- Use generic labels for test locations (for example, `Village Spawn (Slot 0)` instead of in-game location names).
- All visual assets, icons, banners, and audio chimes must be 100% original and openly licensed. See [FONTS-AND-LICENSES.md](../art/FONTS-AND-LICENSES.md).

## 3. Where to Send Pull Requests

Claysong tracks upstream work cleanly across separate boundaries:

- **Engine / recompiler changes:** Submit small, focused PRs with game-free unit tests to the **Claysong** engine repository (following coding style and preserving upstream GPL-3.0 attribution). Keep engine changes independent of Android launcher UI.
- **Claysong Android app, updater, art, QA, and docs:** Submit PRs to the **Claysong** repository.
- **Recompia-facing changes:** Changes intended for Recompia (such as sibling cross-install hooks) go to Recompia as separate, minimal, human-titled PRs after maintainer coordination.

## 4. Style & Formatting Standards

- **No em dashes (`U+2014`):** Do not use em dashes in Markdown, HTML, CSS, XML, code, or comments. Use commas, colons, parentheses, or ASCII hyphens (`-`).
- **No AI attribution:** Do not include automated-assistant sign-offs, co-author trailers, or attribution comments anywhere in commits, docs, or code.
- **Touch controls terminology:** Claysong ships Eden-style on-screen gamepad touch controls (layout editor, size/opacity, per-screen cover/inner layouts, 5-note clay-flute overlay, gyro aiming) plus full USB/Bluetooth controller support.
- **Commit messages:** Write concise, imperative subjects describing the why and what. Avoid game or franchise keywords in commit history.

## 5. Coding & Testing Standards

- **Game-free unit tests:** Every new launcher, updater, or release-pipeline feature must include unit tests that run without any game dump present.
- **Accessibility & themes:** New UI screens must use the palette tokens defined in [palettes.json](../art/palettes.json), pass WCAG AA contrast checks, and include screen-reader content descriptions.
- **16 KB page-size readiness:** Native code changes must avoid hardcoded 4096-byte page assumptions (query `sysconf(_SC_PAGESIZE)`) and preserve 16 KB ELF segment alignment.
- **Performance claims:** Any PR claiming a frame-rate improvement must follow the picture-first rule in [DEVICE-TIERS.md](../qa/DEVICE-TIERS.md): pair every FPS number with a locally verified reference screenshot check (never commit the screenshot itself).

## 6. Licensing

By contributing to Claysong, you agree that your contributions are licensed under the project's applicable licenses:

- App, engine integration, and build scripts: **GPL-3.0**
- Original SVG/XML visual assets in `art/`: dual-licensed **CC-BY-SA-4.0 OR Apache-2.0**
- Original audio chimes in `art/audio/`: **CC0-1.0**
- Generator scripts in `art/`: **Apache-2.0**

Always preserve existing SPDX headers and third-party copyright notices.
