# Settings page

A settings page built from the same parts as the Insert menu ([Mods' UI](../../ui.md#a-settings-page)), hosted
where the Insert menu hosts a mod's page.

What it shows:

- the kit's `Page` and `PageBody` (the rows scroll, the focus kept in view with a row to spare), `Section` headings,
  `Field` rows (every control one width), `Checkbox` and `NavRow` (a page of its own, with a `NavRow back`);
- the engine's `Tabs` (each title as wide as its label) and `Choice` (a dropdown under the pointer, arrows with the
  keys and the pad);
- [test/page.test.ts](test/page.test.ts): every control reached, the one width, the dropdown and the URL, on the
  fake game.
