# Menu (`system/menu`)

Claysong's Insert menu as a system mod: its tabs, pages, headings and links its own (`src/layout.ts`), each row where
its setting's `place` says, as the game's settings declare it (`claysong/settings-host`), drawn with the mods' UI (`claysong/ui` and its kit). The Insert menu hosts its settings page
as its body; the renderer draws no row of its own (docs/dev/reference/settings-declarations.md, Hosting: the menu's frame).

- `src/layout.ts`: the menu's layout (pure data); `src/main.tsx`: the menu (its view, its page from the settings store's
  hooks, `claysong/settings-host/store`); `src/rows.tsx`: a page's rows, each line drawn from its own row (`useRow`);
  `src/questions.tsx`: the game's questions and the menu's asking; `src/about.tsx`: the
  About page; `src/shared.ts`: their styles and helpers; `src/view.ts`: the rules it draws by
  (pure: the layout made from the declarations, the questions, the microphone meter's texts); `src/host.ts`: `claysong/settings-host` with
  its texts in the menu's language: each comes as a key and its values, shown through `claysong/i18n`'s
  `t(key, vars)` from `strings/<lang>.json` (keyed by the English, printf formats included); `src/credits.ts`: the
  About page's credits.
- `test/`: its tests, `Longshot.exe mod test game/mods/menu` (also run by `cargo test -p modtool`), on
  the system mods' declarations as the fake game reads them from their manifests.
- `types/`: the API's types, written by `Longshot.exe mod types` (not committed).
