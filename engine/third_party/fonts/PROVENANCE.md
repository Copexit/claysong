The Insert menu's body font (game/crates/ui's `Fonts`, tried first): Atkinson Hyperlegible Next (Braille Institute; the
Longshot Launcher's body font), under the SIL Open Font License 1.1 (atkinson-hyperlegible-next/OFL.txt). Unmodified and not
renamed; game/crates/ui/src/text.rs compiles the two files in with include_bytes. A letter it lacks falls back to Libertinus
Sans, then the system's CJK, Arabic and Hebrew fonts.

The font the overlays (the Insert menu, the FPS counter, the start-up screen) fall back to when the player's game files do
not have the game's own menu font: Libertinus, under the SIL Open Font License 1.1 (libertinus/OFL.txt). Unmodified and not
renamed; longshot-builder (build-compile's generated/mod.rs, `fonts_cpp`) compiles the files' bytes into the Vulkan back end as they are.

- libertinus/: Libertinus 7.051, from https://github.com/alerque/libertinus (release v7.051, Libertinus-7.051.zip, sha256
  4d9be29b5cb380c35af8ba967abcc752ad1e07be1f738a9789c33e0dd7478c92): static/TTF/LibertinusSans-{Regular,Bold}.ttf,
  static/TTF/LibertinusSerif-Semibold.ttf, and OFL.txt.
- atkinson-hyperlegible-next/: from https://github.com/googlefonts/atkinson-hyperlegible-next at commit
  7925f50f649b3813257faf2f4c0b381011f434f1, fonts/ttf/AtkinsonHyperlegibleNext-{Regular,Bold}.ttf, and its OFL.txt (as the
  Longshot Launcher's assets/fonts carries them).

sha256 of the files:
994414047df66bb4998d01c1cb1eeb4a2ddc4622d1aa56bbb8adbeca7645b041  atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Bold.ttf
88ed5c31a71584c7772963b02d04bef1eb7e3d2e9c8b9cb204339b1f82cf432c  atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Regular.ttf
9ebce4e4463c806336ee7ab353c06fe40a6ee8691b5187f32118458726e3ed82  libertinus/LibertinusSans-Bold.ttf
a488d956f64d88b14df8a01708c5b480815107695e711d45e13561038004f0af  libertinus/LibertinusSans-Regular.ttf
a51b4c1c5664750f4e5a758b33735863c33b6db577fa68cc236b05002f11f077  libertinus/LibertinusSerif-Semibold.ttf

tree-sha256: 4682ecc9b975282234230308fa6da4e12bd262f24abedd8995f9e46aaeca3d93
