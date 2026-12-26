// The Insert menu's layout, the menu mod's own: its tabs, the pages their links open, and on each its headings in
// order, its links to pages and its own lines. No row is named here: each goes where its setting's declaration's
// `place` says (game/mods/<area>/mod.toml for Claysong's own rows, any mod's the same way), laid out by view.ts
// laidOut. A url or line here is placed as a row is: in the section of the heading before it (the page's top before
// the first), after or before a row or url of its page, by its order. Two lines are the menu's own: the Microphone
// level meter (the renderer's status) and the empty Play recording page's line.
// Pure data: view.ts reads it, the tests check it.

/** Where a url or one of the menu's own lines goes, as a row's place says it: after or before a row or url of its
 *  page, else at its section's end; several at one anchor or section end by their order (lower first, 0 not given). */
interface Placed {
  readonly after?: string;
  readonly before?: string;
  readonly order?: number;
}

/** One line of a page the menu makes itself: a heading (a section starts), a url to a page, or one of its own lines. */
export type Entry =
  | { readonly heading: string; readonly label: string }
  | Placed & { readonly url: string; readonly opens: string; readonly label: string; readonly help?: string;
      /** A row's key: the url shows only while that row is shown and on (DLSS 5 settings, while DLSS 5 is). */
      readonly shownWith?: string }
  | Placed & { readonly own: "microphone_level" | "no_recordings" };

/** A tab of the strip, or a page a url opens: its id, its title (a key in English), its own lines. */
export interface Panel {
  readonly key: string;
  readonly label: string;
  readonly entries: readonly Entry[];
}

/** The tabs, in the strip's order (the Mods tab's body is system/mods-tab's slot). */
export const TABS: readonly Panel[] = [
  { key: "graphics", label: "Graphics", entries: [
    { heading: "resolution", label: "Resolution and upscaling" },
    { url: "dlss5_settings", opens: "dlss5_settings", label: "DLSS 5 settings", shownWith: "dlss5", after: "dlss5",
      help: "[EXPERIMENTAL] Opens the DLSS 5 page: the DLSS 5 preset, model resolution, detail and colour strength, style, the model's strengths, the skin mask, the highlight guard and, on an RTX 50 card with both files, the DLSS 5 model." },
    { heading: "framegen", label: "Frame generation and latency" },
    { heading: "screen", label: "Screen" },
    { heading: "hdr", label: "HDR" },
    { heading: "accessibility", label: "Accessibility" },
    { heading: "post_processing", label: "Post-processing" },
    { heading: "detail", label: "Detail" },
    { url: "sim_turf_settings", opens: "sim_turf_settings", label: "Simulated turf", order: 1000,
      help: "Opens the Simulated turf page: the grass drawn around Hero, its renderer, preset, density, reach and where it fades." },
    { heading: "gpu", label: "GPU and memory" },
  ] },
  { key: "audio", label: "Audio", entries: [
    { url: "controller_speaker", opens: "controller_speaker", label: "Controller speaker", after: "audio_output",
      help: "Plays GuideWisp and other game sounds on a DualSense's own speaker, or on headphones in its jack: which sounds, and how loud. The controller must be on a USB cable. Wireless: works with a Pico 2 W dongle running DS5Dongle (awalol)." },
    { own: "microphone_level", after: "test_microphone" },
  ] },
  { key: "gameplay", label: "Gameplay", entries: [
    { url: "discord_settings", opens: "discord_settings", label: "Discord status", after: "menu_language",
      help: "Opens the Discord status page: the status's text, its picture and the picture's text, the Discord application it shows as, and whether other mods may set it. The Discord status mod's switch is its line on the Mods tab." },
  ] },
  // (a section for each input a row changes: General what every way of playing shares, its first line the page of
  //  every binding; the keyboard's and the mouse's rows are one section, the menu's keys with them)
  { key: "controls", label: "Controls", entries: [
    { heading: "general", label: "General" },
    { url: "controls_page", opens: "controls_page", label: "Controls",
      help: "The layout preset, the button prompts, and which gamepad button and which keys press each of the Switch's buttons." },
    { heading: "controller", label: "Controller" },
    { url: "motion", opens: "motion", label: "Motion", order: 100,
      help: "Motion controls: aiming with the controller's gyroscope, its sensitivity and its inverts." },
    { heading: "keyboard_mouse", label: "Keyboard + Mouse" },
  ] },
  { key: "nfc", label: "NFC", entries: [] },
  { key: "mods", label: "Mods", entries: [] },
  { key: "debug", label: "Debug", entries: [
    // (the cheats on a page of their own, Debug's first line)
    { url: "cheats", opens: "cheats", label: "Cheats" },
    // (the FPS counter's rows after it (their mod's place), then its details' page)
    { url: "fps_details", opens: "fps_details", label: "FPS counter details", after: "fps_counter_size",
      help: "Which lines the FPS counter's Dev level shows, and whether the version and hardware show at every level." },
    { heading: "developer", label: "Developer" },
    { heading: "input_recording", label: "Input recording" },
    { url: "play_recording", opens: "recordings", label: "Play recording", after: "record_input" },
  ] },
];

/** The pages the links open. */
export const PAGES: readonly Panel[] = [
  { key: "motion", label: "Motion", entries: [] },
  { key: "controller_speaker", label: "Controller speaker", entries: [] },
  { key: "fps_details", label: "FPS counter details", entries: [] },
  { key: "dlss5_settings", label: "DLSS 5 settings", entries: [] },
  { key: "recordings", label: "Play recording", entries: [
    { own: "no_recordings", after: "last_recording" },
  ] },
  { key: "sim_turf_settings", label: "Simulated turf", entries: [] },
  { key: "discord_settings", label: "Discord status", entries: [] },
  // (the bindings on two pages of their own, the keyboard's and the controller's (the grid of every input on one line
  //  did not fit); the Controls page keeps the general rows, and Reset to defaults and the toggles at its end)
  { key: "controls_page", label: "Controls", entries: [
    { url: "controls_keys", opens: "controls_keys", label: "Keyboard", after: "button_prompts",
      help: "Which two keys press each of the Switch's buttons, and each control's Toggle." },
    { url: "controls_pad", opens: "controls_pad", label: "Controller", after: "controls_keys",
      help: "Which two gamepad buttons press each of the Switch's buttons, and each control's Toggle." },
    { heading: "bindings", label: "Controls" },
  ] },
  { key: "cheats", label: "Cheats", entries: [] },
  { key: "controls_keys", label: "Keyboard", entries: [] },
  { key: "controls_pad", label: "Controller", entries: [] },
];

/** The menu's own lines' labels and help (keys in English). */
export const OWN = {
  microphone_level: { label: "Microphone level", help: "Shows microphone signal strength, not note recognition.\n\n"
    + "- First percentage: incoming peak before gain.\n"
    + "- Second percentage: peak after Microphone gain, also shown by the bar.\n\n"
    + "At 100% gain they match. Increasing gain also raises noise and can clip the signal." },
  no_recordings: {
    label: "No recordings yet",
    help: "Record input, on the Debug tab, records what you do from Hero's next update until you press it again (here too: "
      + "A or Enter starts one). The recordings are listed here, newest first, and kept in your folder, recordings.",
  },
} as const;
