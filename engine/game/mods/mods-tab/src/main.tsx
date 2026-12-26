// The Mods tab, a system mod (system/mods-tab): the loader's list of mods, each mod's page, the lines across mods, the
// cheats folders bring and the permission prompt (claysong/mods-host), drawn with claysong/ui in the menu's Mods tab (it
// fills the slot "mods" of system/menu, which the menu hosts as its body). A mod's own page (its "settings" root) is
// drawn on its page here through a ModPage. The tab is read with useHost: again when the game says it changed, what did
// not change keeping its objects, so a mod's line (ModLine, memo's) is drawn again only when its own row changed.
// Its texts are the old drawing's (gpu/vk/vk_menu.cpp draw_mods) and the loader's (src/view.ts).
//
// Pages: the list (Reload the map, Restart now, Keybinds, the player's mods, then Claysong's own in a Built-in section
// shut by default, each a connection to its page with its state as its value; a mod
// picked up to move shows Move up, Move down and Put down; the cheats of no mod's; Across mods: Commands, HUD
// layout; in a safe start, "Started without mods (safe start)" last, nothing to press); a mod's page (its switch, its code's warning and Accept, Permissions, its
// settings as inputs, its cheats, About, Start again, Move in the list); Permissions; Keybinds (a mod's keybind setting
// rebound in place); Commands (a command with arguments opens its page of them, then Run); HUD layout; and the permission
// prompt over all of them while one waits. Each page but the list has a Back button (focusKey "@back"; the focus starts at the first row);
// Back up a page focuses the line that opened it. Read-only (a Safe start): the tab says why and changes nothing.
// TSX, compiled by the game as it loads it.

import { Box, Choice, Keybind, ModPage, Slider, Text, TextInput, memo, mount, styles, useHost, useRef, useState } from "claysong/ui";
import type { UiNode } from "claysong/ui";
import { Button, Checkbox, Column, Fact, Field, NavRow, Note, Pages, Row, Section, SubPage, Toggle } from "claysong/ui/kit";
import * as host from "claysong/mods-host";
import type { ModsHostArg, ModsHostMod, ModsHostPermission, ModsHostSetting, ModsHostTab } from "claysong/mods-host";
import log from "claysong/log";
import { lang as langNow, t } from "claysong/i18n";
import { LIST, about, join, listStatus, modHelp, modName, nameOf, placeLabel, reloadLine, restartLine, riskMark, riskWords, rowIdOf,
  safeLine, statusText, up } from "./view.ts";
import type { Page } from "./view.ts";

/** The slot of the menu's tree the tab is drawn in (its Mods tab's body), and its owner. */
const SLOT = { mod: "system/menu", name: "mods" } as const;
/** An Off asked once (the mod is needed by running mods) turns it off when asked again within this. */
const OFF_ASKED_MS = 5000;
/** The most options a Choice takes (the UI channel's cap). */
const CHOICES = 64;

const look = styles({
  grow: { flexGrow: 1 },
  /** A keybind row's label beside its two key boxes: its whole text first (up to half the row), the boxes the rest. */
  keyLabel: { flexGrow: 1, flexShrink: 0, maxSize: { width: "50%" } },
  /** A keybind row's key box: gives way to its label. */
  keyBox: { flexShrink: 1, minSize: { width: 0 } },
  muted: { color: "$muted" },
  danger: { color: "$danger" },
  attention: { color: "$warn" },
  /** A permission's risk, beside what it lets the mod do. */
  risk: { color: "$warn", fontSize: "$text.small", padding: { left: 14, right: 14 } },
  /** A row of a page's own, from where the rows' labels start to where their controls end. */
  line: { padding: { left: 14, right: 14 } },
  /** A permission's names, under it. */
  names: { flexDirection: "column", padding: { left: "$space.5" } },
  page: { flexDirection: "column", size: { width: "100%" } },
  tab: { flexDirection: "column", gap: "$space.3", size: { width: "100%" }, padding: "$space.4" },
});

/** Where a screen effect runs, as its line says it. */
const EFFECT_POINT = { beforeUpscale: "before upscaling", afterUpscale: "after upscaling", beforeHud: "before the HUD" } as const;

const told = new Set<string>();
function settle(what: string, p: Promise<boolean>) {
  p.catch((e: unknown) => {
    const why = e instanceof Error ? e.message : String(e);
    if (!told.has(what)) {
      told.add(what);
      log.warn(`${what}: ${why}`);
    }
  });
}

const edit = (op: string, args: Record<string, unknown>) =>
  settle(`edit ${op}`, host.edit(op, args as Parameters<typeof host.edit>[1]));

/** What the tab keeps between frames. */
interface State {
  readonly page: Page;
  /** A mod picked up to move in the list. */
  readonly grab: string | null;
  /** A mod whose Off was asked once, and when. */
  readonly offAsked: { readonly id: string; readonly at: number } | null;
  /** The line focused first on the page shown: a mod picked up, its Move up; put down, its name. (The line a Back comes
   *  up to has the focus again by its page's place.) */
  readonly focus: string | null;
}

const START: State = { page: LIST, grab: null, offAsked: null, focus: null };

/** A page's name: what its place (its scroll, its focus) is kept by. */
const keyOf = (p: Page): string => "id" in p ? `${p.kind}:${p.id}` : p.kind === "command" ? `command:${p.index}` : p.kind;

interface Cx {
  readonly tab: ModsHostTab;
  readonly st: State;
  readonly set: (next: State) => void;
  readonly writable: boolean;
  /** The menu's language (claysong/i18n lang). */
  readonly lang: string;
}

/** An input's props shared by all: its focus key (focused first when it is the line Back came up to), its help. */
const focusOf = (cx: Cx, key: string, help?: string) =>
  ({ focusKey: key, autoFocus: cx.st.focus === key || undefined, help: help || undefined });

/** The tab's state and its setter as last drawn: what a memo'd line's handlers read when pressed (not its props, so that
 *  a line is drawn again only when its own row changed). */
const cur: { st: State; set: (next: State) => void } = { st: START, set: () => undefined };

function open(_cx: Cx | null, page: Page) {
  cur.set({ ...cur.st, page, focus: null });
}

/** A line of the list's own: its name, a value button (or its value, nothing to press), its help. */
function ActionLine({ cx, focus, name, value, help, onPress }: { cx: Cx; focus: string; name: string; value: string;
  help: string; onPress: (() => void) | null }) {
  return (
    <Row align="center" style={look.line}>
      <Text style={look.grow}>{name}</Text>
      {onPress ? <Button {...focusOf(cx, focus, help)} onPress={onPress}><Text>{value}</Text></Button>
        : <Text style={look.muted}>{value}</Text>}
    </Row>
  );
}

function OpenLine({ cx, focus, name, value, page }: { cx: Cx; focus: string; name: string; value: string; page: Page }) {
  return (
    <NavRow {...focusOf(cx, focus)} label={name} value={value} onPress={() => open(cx, page)} />
  );
}

function switchMod(r: ModsHostMod, on: boolean) {
  if (on && !r.enabled) {
    settle(`switch ${r.id}`, host.setMods([{ id: r.id, on: true }]));
  } else if (!on && r.enabled && !r.required) {
    // (Off for a mod that running mods need: asked once, its help names them; Off again within 5 s turns it off)
    const st = cur.st;
    const asked = st.offAsked?.id === r.id && Date.now() - st.offAsked.at < OFF_ASKED_MS;
    if (r.dependents.length > 0 && r.live && !asked) {
      cur.set({ ...st, offAsked: { id: r.id, at: Date.now() } });
    } else {
      cur.set({ ...st, offAsked: null });
      settle(`switch ${r.id}`, host.setMods([{ id: r.id, on: false }]));
    }
  }
}

/** The cheats a folder brings (`folder` "": the ones no mod's), as lines: a heading's text, a data cheat's Toggle. */
function CheatLines({ cx, folder }: { cx: Cx; folder: string }) {
  const lines = cx.tab.cheats.filter((c) => c.folder === folder);
  return (
    <>
      {lines.map((c) => c.kind === "data"
        ? <Toggle key={`cheat${c.index}`} label={c.name} {...focusOf(cx, `@cheat:${c.index}`, c.note)} value={c.on}
            disabled={!cx.writable} onChange={(on) => edit("cheat", { index: c.index, on })} />
        : <Note key={`cheat${c.index}`} tone={c.kind === "heading" ? "plain" : "muted"}>
            {c.kind === "heading" ? c.name : `${c.name}${c.note ? `: ${c.note}` : ""}`}
          </Note>)}
    </>
  );
}

/** What the player is told a permission lets a mod do (the schema's `told`, a key of strings/), in the menu's language;
 *  its name when it has none. */
function toldOf(p: { readonly told: string; readonly name: string }): string {
  return p.told ? t(p.told) : p.name;
}

/** A permission's names (settings.read's other mods' settings), one a line under it. */
function Names({ names }: { names: readonly string[] }) {
  if (!names.length)
    return null;
  return <Column gap={0} style={look.names}>{names.map((n) => <Note key={n} tone="muted" small>{n}</Note>)}</Column>;
}

interface ModLineProps {
  readonly r: ModsHostMod;
  /** The profile's list is bad (its help says so, unless the loader's note does). */
  readonly listBad: boolean;
  /** Picked up to move. */
  readonly grabbed: boolean;
  /** Right under a system mod (or first): Move up is off. Last: Move down is off. */
  readonly aboveSystem: boolean;
  readonly last: boolean;
  /** The focus key focused first, when it is one of this line's (else null: another line's is no change of this one). */
  readonly focus: string | null;
  /** The menu's language: its words drawn again in another. */
  readonly lang: string;
}

/** One mod's line: a connection to its page (off, it says so); picked up, its moves. */
function ModLineOf({ r, listBad, grabbed, aboveSystem, last, focus }: ModLineProps) {
  const fk = (key: string, h?: string) => ({ focusKey: key, autoFocus: focus === key || undefined, help: h || undefined });
  if (grabbed) {
    // (picked up: Up and Down buttons move it, Put down ends (Back too); never above a system mod)
    return (
      <Row align="center" style={look.line}>
        <Text style={look.grow}>{modName(r)}</Text>
        <Button {...fk(`${r.id}:up`)} disabled={aboveSystem}
          onPress={() => edit("move", { id: r.id, up: true })}><Text>{t("Move up")}</Text></Button>
        <Button {...fk(`${r.id}:down`)} disabled={last}
          onPress={() => edit("move", { id: r.id, up: false })}><Text>{t("Move down")}</Text></Button>
        <Button focusKey="@back" autoFocus help={t("Its place applies at the next start.")}
          onPress={() => cur.set({ ...cur.st, grab: null, focus: r.id })}><Text>{t("Put down")}</Text></Button>
      </Row>
    );
  }
  const state = listStatus(r);
  return (
    <NavRow {...fk(r.id, modHelp(listBad, r, null, false))} label={modName(r)}
      onPress={() => open(null, { kind: "mod", id: r.id })}>
      <Text style={state.act ? look.attention : look.muted}>{state.text}</Text>
    </NavRow>
  );
}
/** A mod's line, drawn again only when its props changed (useHost keeps an unchanged row's object). */
const ModLine = memo(ModLineOf);

/** The list: Keybinds, the mods, the loose cheats, the other lines across mods and the safe start. */
function List({ cx }: { cx: Cx }) {
  const { tab, st: s } = cx;
  const reload = reloadLine(tab);
  const restart = tab.changed !== 0 ? restartLine(tab) : null;
  const folders = new Set(tab.mods.map((m) => m.cheatsFolder).filter((f) => f !== ""));
  const loose = [...new Set(tab.cheats.map((c) => c.folder))].filter((f) => !folders.has(f));
  const safe = safeLine(tab.safeStart);
  const across = tab.commands.length > 0 || tab.hud.length > 0;
  const clashes = tab.keybinds.filter((k) => k.clashes.length > 0).length;
  const line = (r: ModsHostMod) => {
    const i = tab.mods.indexOf(r);
    return (
      <ModLine key={r.id} r={r} listBad={tab.listBad} grabbed={s.grab === r.id}
        aboveSystem={i === 0 || tab.mods[i - 1]?.system === true} last={i + 1 === tab.mods.length} lang={cx.lang}
        focus={s.focus !== null && s.focus.startsWith(r.id) ? s.focus : null} />
    );
  };
  const mine = tab.mods.filter((r) => !r.system), builtIn = tab.mods.filter((r) => r.system);
  const waiting = builtIn.filter((r) => listStatus(r).act).length;
  return (
    <Column>
      {/* (the sandbox off or partial, in the host's words: turned off, not confined and why, files left unprotected) */}
      {tab.sandbox ? <Note tone="danger">{tab.sandbox}</Note> : null}
      {reload ? <ActionLine cx={cx} focus="@reload" name={t("Reload the map to see the change")} value={reload.value}
        help={reload.help} onPress={reload.offered && cx.writable ? () => edit("reloadMap", {}) : null} /> : null}
      {restart ? <ActionLine cx={cx} focus="@restart" name={t("Restart now")} value={restart.value} help={restart.help}
        onPress={() => settle("restart", host.restartToApply())} /> : null}
      {tab.keybinds.length ? <OpenLine cx={cx} focus="@keybinds" name={t("Keybinds")} page={{ kind: "keybinds" }}
        value={clashes > 0 ? t("{n} share a key", { n: clashes }) : t("{n} keys", { n: tab.keybinds.length })} /> : null}
      {/* (the player's own mods, then Claysong's own in a section shut until the player opens it; what one of those
          needs is said on its title) */}
      {mine.length ? mine.map(line) : <Note tone="muted">{t("No mods of your own yet.")}</Note>}
      {builtIn.length ? (
        <Section id="@builtin" title={t("Built-in")} shut value={waiting > 0 ? t("{n} need you", { n: waiting }) : undefined}
          valueStyle={look.attention}>
          {builtIn.map(line)}
        </Section>
      ) : null}
      {loose.map((f) => (
        <Section key={`cheats:${f}`} title={t("Cheats: {folder}", { folder: f })}><CheatLines cx={cx} folder={f} /></Section>
      ))}
      {across ? (
        <Section title={t("Across mods")}>
          {tab.commands.length ? <OpenLine cx={cx} focus="@commands" name={t("Commands")} page={{ kind: "commands" }}
            value={tab.commands.length === 1 ? t("1 command") : t("{n} commands", { n: tab.commands.length })} /> : null}
          {tab.hud.length ? <OpenLine cx={cx} focus="@hud" name={t("HUD layout")} page={{ kind: "hud" }}
            value={tab.hud.length === 1 ? t("1 root") : t("{n} roots", { n: tab.hud.length })} /> : null}
        </Section>
      ) : null}
      {tab.safeStart !== 0 ? (
        // (a safe start is the builder's (CLAYSONG_SAFE_START) or the game's: nothing to press, a line for its help)
        <Row align="center" style={look.line}>
          <Text style={look.grow}>{safe.label}</Text>
          <Button focusKey="@safe" help={safe.help} disabled><Text style={look.muted}>{safe.value}</Text></Button>
        </Row>
      ) : null}
    </Column>
  );
}

/** A page's header (its Back button, its title) and its first rows. */
function Head({ cx, title, children }: { cx: Cx; title: string; children?: UiNode }) {
  const back = () => {
    const u = up(cx.st.page);
    if (u)
      cx.set({ ...cx.st, page: u, focus: null });
  };
  return (
    <SubPage back={t("Back")} title={title} onBack={back}>{children}</SubPage>
  );
}

/** A mod's setting as its input: a toggle, a choice, a slider, a number or a text (a color's too), a keybind. */
function SettingInput({ cx, modId, s }: { cx: Cx; modId: string; s: ModsHostSetting }) {
  const set = (value: unknown) => edit("setting", { id: modId, key: s.id, value });
  // (Delete on it: its default)
  const props = { label: s.label, ...focusOf(cx, `@setting:${s.id}`, s.help ?? ""), disabled: !s.editable || !cx.writable,
    onReset: () => set(null) };
  switch (s.type) {
    case "toggle":
      return <Toggle {...props} value={s.value === true} onChange={set} />;
    case "choice":
      return (
        <Field label={s.label}>
          <Choice {...props} options={s.options.slice(0, CHOICES)} value={typeof s.value === "number" ? s.value : 0}
            onChange={set} />
        </Field>
      );
    case "slider":
      return (
        <Field label={s.label}>
          <Slider {...props} value={typeof s.value === "number" ? s.value : s.min ?? 0} min={s.min ?? 0}
            max={s.max ?? 1} step={s.step ?? 1} unit={s.unit ?? undefined} onChange={set} />
        </Field>
      );
    case "number":
      return (
        <Field label={s.label}>
          <TextInput {...props} value={s.value === null ? "" : String(s.value)}
            onSubmit={(t) => { const n = Number(t.trim()); if (t.trim() !== "" && Number.isFinite(n)) set(n); }} />
        </Field>
      );
    case "color":
    case "text":
      return (
        <Field label={s.label}>
          <TextInput {...props} value={s.secret ? "" : typeof s.value === "string" ? s.value : ""}
            maxLength={s.maxLength === null ? undefined : Math.min(Math.max(s.maxLength, 1), 4096)} onSubmit={set} />
        </Field>
      );
    case "keybind": {
      const v = s.value as { key?: string | null; pad?: string | null } | null;
      // (its key, and its gamepad button: a pad Keybind takes the next button pressed)
      return (
        <Row style={look.line}>
          <Text style={look.keyLabel}>{s.label}</Text>
          <Keybind {...props} style={look.keyBox} value={v?.key ?? ""} onChange={(key) => set({ key: key === "" ? null : key, pad: v?.pad ?? null })} />
          <Keybind label={s.label} focusKey={`@setting:${s.id}:pad`} style={look.keyBox} pad disabled={props.disabled} value={v?.pad ?? ""}
            onChange={(pad) => set({ key: v?.key ?? null, pad: pad === "" ? null : pad })} />
        </Row>
      );
    }
    default:
      return null;
  }
}

function ModView({ cx, r }: { cx: Cx; r: ModsHostMod }) {
  const p = r.page;
  const offAsked = cx.st.offAsked && Date.now() - cx.st.offAsked.at < OFF_ASKED_MS ? cx.st.offAsked.id : null;
  const help = modHelp(cx.tab.listBad, r, offAsked, true);
  const granted = p ? p.permissions.filter((q) => q.granted).length : 0;
  const optional = p ? p.permissions.filter((q) => q.optional).length : 0;
  const settings = p ? [...p.settings, ...(p.debugKey ? [p.debugKey] : [])] : [];
  return (
    <Column>
      <Head cx={cx} title={modName(r)}>
        <Toggle label={statusText(r)} {...focusOf(cx, "@switch", help)} value={r.enabled}
          disabled={(r.required && r.enabled) || !cx.writable} onChange={(on) => switchMod(r, on)} />
        {r.asks && r.warning ? <Note tone="danger">{r.warning}</Note> : null}
        {r.asks && r.warning && !r.acceptElsewhere ? (
          <Button {...focusOf(cx, "@accept", r.warning)} disabled={!cx.writable}
            onPress={() => edit("accept", { id: r.id })}><Text>{t("Accept")}</Text></Button>
        ) : null}
        {p && p.permissions.length ? (
          <NavRow {...focusOf(cx, "@permissions", join(t("What {name} may do: what it needs, granted when it was turned "
            + "on, and what it may ask for while it runs ({n} optional).", { name: modName(r), n: optional }),
            t("Enter shows them, with their risks; the optional ones are switched there.")))}
            label={t("Permissions")} value={t("{n} of {all} granted", { n: granted, all: p.permissions.length })}
            onPress={() => open(cx, { kind: "permissions", id: r.id })} />
        ) : null}
      </Head>
      {settings.length ? (
        <Section title={t("Settings")}>
          {settings.map((s) => <SettingInput key={s.id} cx={cx} modId={r.id} s={s} />)}
        </Section>
      ) : null}
      {p && p.permissions.some((q) => q.name === "ui.settings" && q.granted) ? (
        // (the page the mod draws itself, if it mounted one: its own nodes and events)
        <Section title={t("Its page")}><ModPage of={p.id} /></Section>
      ) : null}
      {p && p.live && p.permissions.some((q) => q.name === "ui.settings" && q.granted) ? (
        // (its debug page, if it mounted one: the menu closes and the page opens in play, as its key opens it)
        <Button {...focusOf(cx, "@debug-page", t("Enter closes the menu and opens {name}'s debug page in play, if it has "
          + "one. Its key (above) opens and closes it too; Esc closes it.", { name: modName(r) }))}
          onPress={() => edit("debug", { id: p.id })}>
          <Text>{t("Open debug page")}</Text>
        </Button>
      ) : null}
      {p && p.effects.length ? (
        <Section title={t("Screen effects")}>
          {p.effects.map((f) => (
            <Toggle key={`fx${f.index}`} label={t("Effect {n} ({where})", { n: f.index + 1, where: t(EFFECT_POINT[f.point]) })}
              {...focusOf(cx, `@effect:${f.index}`, join(f.why, f.gpuMs > 0 ? t("{ms} ms of the GPU a frame.", { ms: f.gpuMs.toFixed(2) }) : "",
                f.on ? "" : t("The mod has it off.")))}
              value={f.playerOn} disabled={!cx.writable}
              onChange={(on) => edit("effect", { id: p.id, index: f.index, on })} />
          ))}
        </Section>
      ) : null}
      {r.cheatsFolder && cx.tab.cheats.some((c) => c.folder === r.cheatsFolder)
        ? <Section title={t("Cheats")}><CheatLines cx={cx} folder={r.cheatsFolder} /></Section> : null}
      <Section title={t("About")}>
        {about(r).map(([label, text]) => (
          <Fact key={label} label={label} value={text} />
        ))}
      </Section>
      {p && p.canRestart ? (
        <Button {...focusOf(cx, "@restart-mod", join(p.state,
          t("Enter starts it again at the next frame, its script afresh. Its storage and settings are kept.")))}
          disabled={!cx.writable} onPress={() => edit("restart", { id: r.id })}>
          <Text>{t("Start {name} again", { name: modName(r) })}</Text>
        </Button>
      ) : null}
      {!r.system ? (
        <Button {...focusOf(cx, "@move", join(t("Its place in the load order: a mod lower in the list wins a file two mods have."),
          t("Enter takes you to the list with it picked up: Move up or Move down moves it, Put down ends. Its place "
          + "applies at the next start.")))} disabled={!cx.writable}
          onPress={() => cx.set({ ...cx.st, page: LIST, grab: r.id, focus: `${r.id}:up` })}>
          <Text>{t("Move in the list")}</Text>
        </Button>
      ) : null}
    </Column>
  );
}

/** A mod's permissions: what each lets it do, in plain words, a checkbox each (granted or not; one the player cannot
 *  switch is shown, not changed), the risky ones marked under it; the needed ones, then those it may ask for. The help
 *  card says the rest: the risk, whether it can be changed and how, its name for mods. */
function PermissionsPage({ cx, r }: { cx: Cx; r: ModsHostMod }) {
  const all = r.page?.permissions ?? [];
  const one = (p: ModsHostPermission) => {
    const k = all.indexOf(p);
    const mark = riskMark(p.risk);
    const how = p.switchable ? (cx.writable ? t("Enter grants it or takes it back.") : "")
      : p.optional ? t("The mod asks for it while it runs.") : t("The mod needs it: it is granted as the mod is turned on.");
    const help = join(toldOf(p), mark ? `${mark}${riskWords(p.risk)}.` : "", how, t("Its name for mods: {id}", { id: p.name }));
    return (
      <Column key={p.name} gap={0}>
        <Checkbox label={toldOf(p)} {...focusOf(cx, `@perm:${k}`, help)} value={p.granted}
          disabled={!p.switchable || !cx.writable}
          onChange={(on) => edit("permission", { id: r.id, name: p.name, on })} />
        {mark ? <Text style={look.risk}>{mark}</Text> : null}
        <Names names={p.names} />
      </Column>
    );
  };
  const needed = all.filter((p) => !p.optional), asked = all.filter((p) => p.optional);
  return (
    <Column>
      <Head cx={cx} title={t("{name}: Permissions", { name: modName(r) })}>
        {needed.length ? <Section title={t("Needs")} collapsible={false}>{needed.map(one)}</Section> : null}
        {asked.length ? <Section title={t("May ask for")} collapsible={false}>{asked.map(one)}</Section> : null}
      </Head>
    </Column>
  );
}

function KeybindsPage({ cx }: { cx: Cx }) {
  const { tab } = cx;
  return (
    <Column>
      <Head cx={cx} title={t("Keybinds")}>
        {tab.keybinds.map((k, i) => {
          const label = `${nameOf(tab, k.modId)}: ${k.label}`;
          const color = k.clashes.length ? look.danger : look.muted;
          if (k.setting) {
            // (a mod's keybind setting: rebound here, its key and its gamepad button)
            return (
              <Row key={`${k.modId}:${k.action}`} style={look.line}>
                <Text style={k.clashes.length ? [look.keyLabel, look.danger] : look.keyLabel}>{label}</Text>
                <Keybind label={label} style={look.keyBox} {...focusOf(cx, `@keybind:${i}`, k.clashes.length ? t("It shares a key.") : "")}
                  value={k.key ?? ""} disabled={!cx.writable}
                  onChange={(key) => edit("setting", { id: rowIdOf(tab, k.modId), key: k.action,
                    value: { key: key === "" ? null : key, pad: k.pad } })} />
                <Keybind label={label} focusKey={`@keybind:${i}:pad`} style={look.keyBox} pad value={k.pad ?? ""} disabled={!cx.writable}
                  onChange={(pad) => edit("setting", { id: rowIdOf(tab, k.modId), key: k.action,
                    value: { key: k.key, pad: pad === "" ? null : pad } })} />
              </Row>
            );
          }
          const keys = [k.key, k.pad].filter((x): x is string => !!x).join(", ");
          return <Row key={`${k.modId}:${k.action}`} style={look.line}><Text style={look.grow}>{label}</Text><Text style={color}>{keys || t("None")}</Text></Row>;
        })}
      </Head>
    </Column>
  );
}

function CommandsPage({ cx }: { cx: Cx }) {
  return (
    <Column>
      <Head cx={cx} title={t("Commands")}>
        {cx.tab.commands.map((c, k) => c.args.length ? (
          // (a command with arguments opens their page: a connection; one with none runs: a button)
          <NavRow key={`${c.modId}:${c.id}`} {...focusOf(cx, `@command:${k}`, c.help)} disabled={!cx.writable}
            label={c.label} onPress={() => open(cx, { kind: "command", index: k })} />
        ) : (
          <Button key={`${c.modId}:${c.id}`} {...focusOf(cx, `@command:${k}`, c.help)} disabled={!cx.writable}
            onPress={() => edit("command", { id: c.modId, command: c.id, args: null })}><Text>{c.label}</Text></Button>
        ))}
      </Head>
    </Column>
  );
}

/** An argument's input, its value the page's own until Run. */
function ArgInput({ a, value, set }: { a: ModsHostArg; value: unknown; set: (v: unknown) => void }) {
  const props = { label: a.label, focusKey: `@arg:${a.name}` };
  switch (a.kind) {
    case "toggle":
      return <Toggle {...props} value={value === true} onChange={set} />;
    case "choice": {
      const i = Math.max(a.options.indexOf(String(value)), 0);
      return (
        <Field label={a.label}>
          <Choice {...props} options={a.options.slice(0, CHOICES)} value={i} onChange={(k) => set(a.options[k])} />
        </Field>
      );
    }
    case "number":
      return (
        <Field label={a.label}>
          {a.min !== null && a.max !== null
            ? <Slider {...props} value={typeof value === "number" ? value : a.min} min={a.min} max={a.max}
                step={a.step || 1} onChange={set} />
            : <TextInput {...props} value={String(value ?? "")}
                onSubmit={(t) => { const n = Number(t); if (Number.isFinite(n)) set(n); }} />}
        </Field>
      );
    default:
      return <Field label={a.label}><TextInput {...props} value={String(value ?? "")} onSubmit={set} /></Field>;
  }
}

function CommandPage({ cx, index }: { cx: Cx; index: number }) {
  const c = cx.tab.commands[index];
  const [args, setArgs] = useState<Record<string, unknown>>(() =>
    Object.fromEntries((c?.args ?? []).map((a) => [a.name, a.default])));
  if (!c)
    return <List cx={cx} />;
  return (
    <Column>
      <Head cx={cx} title={c.label}>
        {c.help ? <Note tone="muted">{c.help}</Note> : null}
        {c.args.map((a) => <ArgInput key={a.name} a={a} value={args[a.name]}
          set={(v) => setArgs({ ...args, [a.name]: v })} />)}
        <Button focusKey="@run" disabled={!cx.writable}
          onPress={() => edit("command", { id: c.modId, command: c.id, args })}><Text>{t("Run")}</Text></Button>
      </Head>
    </Column>
  );
}

function HudPage({ cx }: { cx: Cx }) {
  const options = cx.tab.hudPlaces.map(placeLabel);
  return (
    <Column>
      <Head cx={cx} title={t("HUD layout")}>
        {cx.tab.hud.map((h, k) => (
          <Field key={`${h.modId}:${h.key}`} label={`${h.modId}: ${h.label}`}>
            <Choice label={`${h.modId}: ${h.label}`} {...focusOf(cx, `@hud:${k}`)} options={options}
              value={Math.max(cx.tab.hudPlaces.indexOf(h.place), 0)} disabled={!cx.writable}
              onChange={(i) => edit("hud", { id: h.modId, key: h.key, place: cx.tab.hudPlaces[i] ?? "own" })} />
          </Field>
        ))}
      </Head>
    </Column>
  );
}

/** The permission prompt waiting, over every page: what the mod asks for, Allow or Deny (Back denies). */
function Prompt({ tab }: { tab: ModsHostTab }) {
  const p = tab.prompt;
  if (!p)
    return null;
  const says = p.kind === "request" ? "{name} asks for:" : p.kind === "update" ? "{name} now needs:" : "{name} needs:";
  return (
    <Column>
      {/* (its id beside its name: a name is the mod's own to choose, and may be another's, "Claysong" even) */}
      <Section title={`${p.modName} ${p.version}`}>
        <Note>{t(says, { name: `${p.modName} (${p.modId})` })}</Note>
        {p.asked.map((a) => (
          <Column key={a.name} gap="$space.1">
            <Row style={look.line}><Text style={look.grow}>{toldOf(a)}</Text><Text style={a.risk === "low" ? look.muted : look.danger}>
              {t(a.risk)}</Text></Row>
            <Names names={a.names} />
          </Column>
        ))}
        <Row style={look.line}>
          <Button focusKey="@yes" onPress={() => edit("answer", { serial: p.serial, allow: true })}><Text>{t("Allow")}</Text></Button>
          <Button focusKey="@no" autoFocus onPress={() => edit("answer", { serial: p.serial, allow: false })}>
            <Text>{t("Deny")}</Text>
          </Button>
        </Row>
      </Section>
    </Column>
  );
}

/** A page's body. */
function Body({ cx, p }: { cx: Cx; p: Page }) {
  const r = "id" in p ? cx.tab.mods.find((m) => m.id === p.id) : undefined;
  switch (p.kind) {
    case "mod": return r ? <ModView cx={cx} r={r} /> : <List cx={cx} />;
    case "permissions": return r ? <PermissionsPage cx={cx} r={r} /> : <List cx={cx} />;
    case "keybinds": return <KeybindsPage cx={cx} />;
    case "commands": return <CommandsPage cx={cx} />;
    case "command": return <CommandPage cx={cx} index={p.index} />;
    case "hud": return <HudPage cx={cx} />;
    default: return <List cx={cx} />;
  }
}

function ModsTab() {
  const [st, set] = useState<State>(START);
  const pages = useRef(new Map<string, Page>());
  const tab = useHost(host.tab, [host.stateChanged, host.profileChanged]);
  const state = useHost(host.state, [host.stateChanged, host.profileChanged]);
  cur.st = st;
  cur.set = set;
  const cx: Cx = { tab, st, set, writable: state.channel, lang: langNow() };
  if (tab.prompt)
    return <Prompt tab={tab} />;
  const at = keyOf(st.page);
  pages.current.set(at, st.page);
  // (the menu's Mods tab chosen again (its slot's epoch moved on): back to the list, as a tab chosen again does)
  return (
    <Box style={look.tab} onOpen={() => set({ ...START })}>
      {!state.channel && state.why && tab.safeStart === 0 ? <Note tone="muted">{state.why}</Note> : null}
      <Pages at={at} keep={[LIST.kind]} page={(key, _, end) => (
        <Box page={key} style={look.page}><Body cx={cx} p={pages.current.get(key) ?? LIST} />{end}</Box>
      )} />
    </Box>
  );
}

// (the strings files read at the start, under its longer budget, not in the menu's first open)
t("Keybinds");
mount(<ModsTab />, { surface: "slot", mod: SLOT.mod, name: SLOT.name });
