# Claysong Fonts and Asset Licenses

This manifest documents every typography family, visual asset, audio chime, and generator script in `art/`, along with its license and permitted usage.

---

## 1. Typography (Open-License Fonts)

All UI text, display wordmarks, banners, and diagnostics use open-license typefaces only. No closed-license, commercial, or franchise-derived fonts are bundled or referenced.

| Font Family | Role in Claysong | License | Upstream Source |
|---|---|---|---|
| **Noto Sans** | Primary UI body text, buttons, settings, onboarding copy | SIL Open Font License 1.1 (`OFL-1.1`) | https://github.com/notofonts/latin-greek-cyrillic |
| **Noto Serif** | Editorial headings, brand wordmark (`CLAYSONG`), release cards | SIL Open Font License 1.1 (`OFL-1.1`) | https://github.com/notofonts/latin-greek-cyrillic |
| **JetBrains Mono** | Checksums, Ed25519 fingerprints, version tags, log viewer | SIL Open Font License 1.1 (`OFL-1.1`) | https://github.com/JetBrains/JetBrainsMono |

### Font Bundling Notes
- When bundling `.ttf` or `.woff2` subsets into `claysong-android` or the update site, include the corresponding `OFL.txt` license notice in the app's About / Open-Source Licenses screen.

---

## 2. Visual Assets (logo, icon, launcher resources, palette)

- **Scope:** `art/brand/` (logo, icon, backdrop), the app's launcher and logo images (`mipmap-*/ic_launcher*.png`, `drawable-nodpi/claysong_*.png`, `drawable-nodpi/ic_launcher_claysong_*.png`) and `art/palettes.json`.
- **License:** Dual-licensed under **Creative Commons Attribution-ShareAlike 4.0 International (`CC-BY-SA-4.0`)** OR **Apache License 2.0 (`Apache-2.0`)**, at the user's or distributor's option.
  - `CC-BY-SA-4.0`: https://creativecommons.org/licenses/by-sa/4.0/
  - `Apache-2.0`: https://www.apache.org/licenses/LICENSE-2.0
- **Origin:** original Claysong artwork. No game screenshots, textures, characters or logos.

---

## 3. UI Audio Chimes (WAV)

- **Scope:** All files in `art/audio/` (`ui_confirm.wav`, `ui_ready.wav`, `ui_error.wav`).
- **Format:** 16-bit signed PCM, mono, 44.1 kHz, duration under 0.60 s each.
- **License:** **CC0 1.0 Universal (`CC0-1.0`)** Public Domain Dedication.
  - `CC0-1.0`: https://creativecommons.org/publicdomain/zero/1.0/
- **Origin:** 100% original procedural Helmholtz-style clay vessel flute synthesis generated deterministically by `art/generate_chimes.py`.

---

## 4. Generator Scripts and Documentation

- **Scope:** `art/generate_chimes.py`, `art/FONTS-AND-LICENSES.md`.
- **License:** **Apache License 2.0 (`Apache-2.0`)**.
- **Dependencies:** Pure Python 3 standard library only (zero third-party packages required to regenerate or verify all assets).
