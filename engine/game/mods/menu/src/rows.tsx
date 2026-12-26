// A page's rows, each drawn as the game declares it (claysong/settings-host), from the store's rows
// (claysong/settings-host/store): a line reads its own row (useRow) and is drawn again only when that row changes.

import { Choice, Keybind, Slider, Text, TextInput, memo } from "claysong/ui";
import type { StyleRef, UiNode } from "claysong/ui";
import { Button, Checkbox, Column, Field, NavRow, Note, Progress, Row, Section, Toggle } from "claysong/ui/kit";
import * as host from "claysong/settings-host";
import type { SettingsHostDecl, SettingsHostRow } from "claysong/settings-host";
import { keptRow, useRow, useStatus, useStatusOf } from "claysong/settings-host/store";
import { t } from "claysong/i18n";
import { BIND, CHOICES, FIXED_RESOLUTION_DEFAULT, RECORDING_ROWS, UPSCALER, askingOf, bindValue, helpOf,
  isFullScaleUpscaler, micTexts, nativeUpscalerOf, pageLines, resolutionChoices, resolutionStopValues, rowState,
  shownOrder, snapRenderResolution, swapOf, upscalerEngine, upscalerEngines, valuesOf } from "./view.ts";
import { set, settle, st, textsOf, withNote } from "./shared.ts";
import type { Go } from "./shared.ts";

/** A binding's Toggle cell's help, by its key (English, the strings' keys): Sprint's says what its toggle does. */
const TOGGLE_HELP: Readonly<Record<string, string>> = {
  bind_sprint: "Toggle for Sprint: On, a press of its key or button starts Sprint and the next ends it; Off, Hero "
    + "sprints only while you hold it. A toggled sprint ends when Hero stops, attacks, targets with ZL, uses an item, "
    + "talks, swims or climbs; a roll keeps it, and opening Insert, pausing or losing focus does not end it. On by default.",
};

interface RowProps {
  readonly d: SettingsHostDecl;
  readonly s: SettingsHostRow;
  readonly go: Go;
  /** Its Field's style. */
  readonly style?: StyleRef;
  /** A binding's page: its keys' row (the Keyboard page) or its gamepad's (the Controller page). */
  readonly bind?: "keys" | "pad";
  /** Whether the Upscaler (`dlss`) row is declared on the menu, enabling upscaler-aware fixed Render resolution stops. */
  readonly hasDlss?: boolean;
}

/** A press of the row: asked first when it has a question. */
export function press(d: SettingsHostDecl, go: Go) {
  if (d.confirm)
    go({ kind: "ask", asking: askingOf(d, { kind: "press" }, t) });
  else
    settle(d.key, host.press(d.key));
}

function ResolutionRow({ d, s, style }: RowProps) {
  const dlssRow = useRow("dlss");
  if (!dlssRow)
    return <ChoiceRow d={d} s={s} style={style} go={() => {}} />;
  const upscaler = dlssRow.value;
  const fullScale = isFullScaleUpscaler(upscaler);
  const dlssLocked = dlssRow.fixed || dlssRow.locked !== "";
  const stops = fullScale && dlssLocked ? [] : resolutionStopValues(d, upscaler, s.value);
  const rawLabels = stops.length ? textsOf(d, stops) : [];
  const labels = fullScale ? rawLabels : rawLabels.map((text, i) => withNote(d, s, stops[i]!, text));
  const { choices, index } = resolutionChoices(d, upscaler, s.value, t, labels, !dlssLocked);
  const options = choices.map((c) => fullScale && c.resolution === null ? withNote(d, s, 1, c.label) : c.label);
  const help = helpOf(d, s);
  const disabled = s.fixed || s.locked !== "" || (fullScale && dlssLocked);
  const fixedReset = snapRenderResolution(upscaler, d.default !== 0 ? d.default : FIXED_RESOLUTION_DEFAULT);
  return (
    <Field label={d.label} style={style}>
      <Choice label={d.label} focusKey={d.key} help={help} disabled={disabled}
        options={options} value={index}
        onReset={() => {
          if (fullScale && dlssLocked)
            return;
          set(d, fixedReset);
          if (fullScale)
            settle("dlss", host.set("dlss", upscalerEngine(upscaler)));
        }}
        onChange={(i) => {
          const picked = choices[i];
          if (!picked)
            return;
          if (picked.resolution !== null)
            set(d, picked.resolution);
          if (picked.upscaler !== null && picked.upscaler !== upscaler && !dlssLocked)
            settle("dlss", host.set("dlss", picked.upscaler));
        }} />
    </Field>
  );
}

/** The Upscaler row: the engines alone (upscalerEngines), the engine shown while its native AA runs (DLAA shows NVIDIA
 *  DLSS: its 100% is on the Render resolution row). Choosing the engine that runs keeps its native AA; another engine
 *  is set as it is (its own, scaled from a smaller 3D), or its native AA where that alone runs here. */
function UpscalerRow({ d, s, style }: RowProps) {
  const values = upscalerEngines(d, s.value);
  const engine = upscalerEngine(s.value);
  const help = helpOf(d, s);
  const disabled = s.fixed || s.locked !== "";
  return (
    <Field label={d.label} style={style}>
      <Choice label={d.label} focusKey={d.key} help={help} disabled={disabled}
        options={textsOf(d, values)} value={Math.max(values.indexOf(engine), 0)} onReset={() => set(d, d.default)}
        onChange={(i) => {
          const v = values[i];
          if (v === undefined || v === engine)
            return;
          const native = nativeUpscalerOf(v);
          set(d, d.notPickable.includes(v) && native !== null && !d.notPickable.includes(native) ? native : v);
        }} />
    </Field>
  );
}

function ChoiceRow({ d, s, style }: RowProps) {
  const values = valuesOf(d, CHOICES, s.value);
  const help = helpOf(d, s);
  const disabled = s.fixed || s.locked !== "";
  if (!values) {
    // (more values than a Choice holds: a plain slider)
    return (
      <Field label={d.label} style={style}>
        <Slider label={d.label} focusKey={d.key} help={help} disabled={disabled} value={s.value} min={d.lo} max={d.hi}
          step={Math.max(d.step, 1)}
          onChange={(v) => set(d, Math.round(v))} />
      </Field>
    );
  }
  const shown = shownOrder(d, values);   // (its declaration's order; a limit's "no limit" first)
  const index = Math.max(shown.indexOf(s.value), 0);
  const texts = textsOf(d, values).map((text, i) => withNote(d, s, values[i]!, text));   // (Render resolution's sizes)
  return (
    <Field label={d.label} style={style}>
      <Choice label={d.label} focusKey={d.key} help={help} disabled={disabled}
        options={shownOrder(d, values, texts)} value={index} onReset={() => set(d, d.default)}
        onChange={(i) => { const v = shown[i]; if (v !== undefined) set(d, v); }} />
    </Field>
  );
}

/** A binding's row on the Keyboard or the Controller page (`bind`): its name, then in the one control width its two
 *  keys (Keybinds: a press listens for the next key or mouse button, Delete there clears it; Delete on a key not
 *  listening puts its default back) or its gamepad's two inputs (choices
 *  of the renderer's inputs), and Reset (its defaults back, asked first), off while they are its defaults; a binding
 *  with a toggle has it as a checkbox row under it. An input another control uses is asked first (Rebind or Cancel). */
function BindingRow({ d, s, go, bind }: RowProps) {
  const b = host.binding(d.key);
  if (!b)
    return null;
  const disabled = s.fixed || s.locked !== "";
  const set = (slot: number, input: number | string | null) => {
    const question = host.bindQuestion(d.key, slot, input);
    if (question) {
      go({ kind: "ask", asking: swapOf(d, question, slot, input, t) });
    } else
      settle(d.key, host.bind(d.key, slot, input, false));
  };
  const onText = b.toggle === null ? "" : host.texts(d.key, [bindValue(BIND.toggle, 1)])[0] ?? "";
  const names = b.inputs.map((x) => x.name);
  const reset = () => press(d, go);
  const inputs = bind === "pad"
    ? (b.pad ? BIND.pad.map((slot, k) => (
      <Choice key={`pad${slot}`} style={st.bindInput} label={d.label} focusKey={`${d.key}:pad${slot}`}
        disabled={disabled} options={names} value={Math.max(names.indexOf(b.pad?.[k] ?? ""), 0)} onReset={reset}
        onChange={(i) => { const x = b.inputs[i]; if (x) set(slot, x.code); }} />
    )) : null)
    : BIND.keys.map((slot, k) => (
      <Keybind key={`key${slot}`} style={st.bindInput} label={d.label} focusKey={`${d.key}:key${slot}`}
        disabled={disabled} value={b.keys[k] ?? ""} onReset={reset}
        onChange={(name) => set(slot, name === "" ? null : name)} />
    ));
  if (!inputs)
    return null;
  return (
    <>
      <Field label={d.label}>
        <Row gap="$space.2">
          {inputs}
          {/* (beside the keys, Reset; beside the gamepad's choices none: their Left and Right change them, so a button
              there is reached by the pointer alone. Delete on an input resets the control, as the page's hint says) */}
          {bind === "pad" ? null : (
            <Button label={d.label} focusKey={`${d.key}:reset`} disabled={b.isDefault} onPress={reset}>
              {d.verb || t("Reset")}
            </Button>
          )}
        </Row>
      </Field>
      {b.toggle !== null ? (
        // (its box alone the control, under the inputs' end: Up from it reaches the gamepad's second input, which
        //  Left and Right cannot (they change it); a click on the label still checks it, the engine's label click)
        <Field label={`${d.label}: ${t("Toggle")}`} compact>
          <Checkbox label={`${d.label}: ${t("Toggle")}`} labelled={false} focusKey={`${d.key}:toggle`} disabled={disabled}
            value={b.toggle === onText} help={TOGGLE_HELP[d.key] ? t(TOGGLE_HELP[d.key]) : undefined}
            onChange={(on) => set(BIND.toggle, on ? 1 : 0)} />
        </Field>
      ) : null}
    </>
  );
}

function SettingLineOf(props: RowProps): UiNode {
  const { d, s, go } = props;
  const help = helpOf(d, s);
  const disabled = s.fixed || s.locked !== "";
  switch (d.kind) {
    case "toggle":
      return <Toggle label={d.label} focusKey={d.key} help={help} disabled={disabled} value={s.value !== 0}
        onReset={() => set(d, d.default)}
        onChange={(on) => {
          if (on && d.confirm)
            go({ kind: "ask", asking: askingOf(d, { kind: "set", value: 1 }, t) });
          else
            set(d, on ? 1 : 0);
        }} />;
    case "choice": {
      const RowComp = props.hasDlss && d.key === "resolution" && d.lo === 0 && d.hi === 9 ? ResolutionRow
        : d.key === "dlss" && d.lo === 0 && d.hi === 8 ? UpscalerRow : ChoiceRow;
      if (d.verb) {
        // (a choice a press acts on: its verb a row of its own under it)
        return (
          <>
            <RowComp {...props} />
            {/* (its verb a row of its own: Up and Down reach it, as every row; beside the Choice, Left and Right change the value) */}
            <NavRow label={d.verb} focusKey={`${d.key}:press`} onPress={() => press(d, go)} />
          </>
        );
      }
      return <RowComp {...props} />;
    }
    case "slider": {
      const unit = d.unit;   // (the renderer's: its values' texts the number and it, or null: texts of their own)
      // (texts of its own (Native, Auto): a Slider showing them, when it has few enough values; else its numbers)
      const values = unit === null ? valuesOf(d, CHOICES) : null;
      if (unit === null && !values)
        return <ChoiceRow {...props} />;
      return (
        <Field label={d.label}>
          <Slider label={d.label} focusKey={d.key} help={help} disabled={disabled} value={s.value}
            min={d.lo} max={d.hi} step={Math.max(d.step, 1)} unit={unit ? unit : undefined}
            displayScale={d.displayScale ?? undefined} options={values ? textsOf(d, values) : undefined}
            commitOnRelease={d.flags.commitOnRelease || undefined}
            onReset={() => set(d, d.default)}
            onChange={(v) => set(d, Math.round(v))} />
        </Field>
      );
    }
    case "url":
      return (
        <NavRow label={d.label} focusKey={d.key} help={help || undefined} disabled={s.locked !== ""}
          onPress={() => go({ kind: "open", id: d.opens, label: d.label })} />
      );
    case "button":
      // (a button with its action's word (Test microphone: Start test): a row as every other, its name the label, the
      //  button in the controls' place; one with none, across the row as a url is)
      if (s.text || d.verb) {
        return (
          <Field label={d.label}>
            <Button variant="secondary" label={d.label} focusKey={d.key} help={help || undefined}
              disabled={s.locked !== ""} onPress={() => press(d, go)}>
              {s.text || d.verb}
            </Button>
          </Field>
        );
      }
      return (
        <Field>
          <Button variant="secondary" label={d.label} focusKey={d.key} help={help || undefined}
            disabled={s.locked !== ""} onPress={() => press(d, go)}>
            <Text>{d.label}</Text>
          </Button>
        </Field>
      );
    case "text":
      return (
        <Field label={d.label}>
          <TextInput label={d.label} focusKey={d.key} help={help} disabled={disabled} value={s.text} placeholder={t("None")}
            onSubmit={(t) => settle(d.key, host.putText(d.key, t))} />
        </Field>
      );
    case "keybind":
      // (a key the engine reads (the Compact menu key): a press listens for the next key or mouse button, Delete
      //  there clears it; Delete on it not listening puts its default back)
      return (
        <Field label={d.label}>
          <Keybind label={d.label} focusKey={d.key} help={help} disabled={disabled} value={s.text}
            onReset={() => set(d, d.default)}
            onChange={(name) => settle(d.key, host.putText(d.key, name))} />
        </Field>
      );
    case "line":   // (a line with a range is a meter: its text, then its level as the kit's bar, lo to hi; the Microphone level's)
      return d.hi > d.lo ? (
        <Column gap="$space.1" style={st.line}>
          <Text>{s.text || d.label}</Text>
          <Progress value={Math.max(0, s.value - d.lo)} max={d.hi - d.lo} style={st.meter} />
        </Column>
      ) : <Note>{d.label}</Note>;
    case "binding":
      return <BindingRow {...props} />;
    default:
      return null;
  }
}

/** The rows the banner's power menu presses, in its order (Restart, Quit): on no page. */
export const POWER_KEYS: readonly string[] = ["restart", "quit"];

/** The Controls page's Reset to defaults (every binding's): on the Keyboard and Controller pages, at their end. */
const BINDINGS_RESET = "bindings_reset";

/** A row's look, drawn again only when its declaration or its state changed (memo). */
const SettingLine = memo(SettingLineOf);

/** The Microphone level line: the test's levels and what it hears, in the menu's words, and the adjusted level's bar. */
function MicLine({ d }: { d: SettingsHostDecl }) {
  const status = useStatus();
  const m = micTexts(status.mic.state, status.mic.levels);
  const said = (x: { key: string; vars: readonly (number | string)[] }) => t(x.key, [...x.vars]);
  const what = m.status.map(said).join("");
  return (
    <Column gap="$space.1" style={st.line}>
      <Text>{`${d.label}: ${said(m.label)}`}</Text>
      <Progress value={Math.min(Math.max(status.mic.levels[1], 0), 1000)} max={1000} style={st.meter} />
      {what ? <Text style={st.muted}>{what}</Text> : null}
    </Column>
  );
}

/** The empty Play recording page's line: none yet, and a press records one (Record input's press). */
function NoRecordings({ d }: { d: SettingsHostDecl }) {
  return (
    <Button variant="secondary" label={d.label} focusKey={d.key} help={d.help || undefined}
      onPress={() => settle("record_input", host.press("record_input"))}>
      <Text>{d.label}</Text>
      <Text style={st.muted}>{t("Record one")}</Text>
    </Button>
  );
}

/** A row's line: its row (useRow), drawn again only when that row changed or its declaration did. */
function RowLineOf({ d, go, bind, hasDlss }: { d: SettingsHostDecl; go: Go; bind?: "keys" | "pad"; hasDlss?: boolean }): UiNode {
  const s = rowState(d, useRow(d.key));
  return s ? <SettingLine d={d} s={s} go={go} bind={bind} hasDlss={hasDlss} /> : null;
}
const RowLine = memo(RowLineOf);

/** A page's rows, its headings made sections; a section with no row shown is left out. Laid out again only when
 *  `layout` (what of the rows is shown: the menu's useRows) or the microphone test changed; each line reads its own
 *  row. */
function PageRowsOf({ decls, page, go, bind }: { decls: readonly SettingsHostDecl[]; layout: string; page: string; go: Go;
  bind?: "keys" | "pad" }) {
  const out: UiNode[] = [];
  let section: UiNode[] | null = null;
  let title = "";
  const flush = () => {
    if (section?.length)
      out.push(<Section key={`@section:${title}`} id={`${page}:${title}`} title={title}>{section}</Section>);
    section = null;
  };
  // (the Play recording page's empty line: only while nothing else on it is shown; its rows are that page's, read with it)
  const recordings = () => RECORDING_ROWS.some((k) => keptRow(k)?.shown);
  const testing = useStatusOf((s) => (s.mic.state & 1) !== 0);
  const hasDlss = decls.some((d) => d.key === "dlss");
  for (const l of pageLines(decls, page, keptRow)) {
    if ("heading" in l) {
      if (bind)
        continue;   // (the bindings' pages: their rows alone, under the page's title)
      flush();
      section = [];
      title = l.heading.label;
      continue;
    }
    const key = l.row.key;
    if ((key === "no_recordings" && recordings()) || (key === "microphone_level" && !testing))
      continue;   // (the meter only while the test runs)
    // (the bindings and their Reset to defaults on the Keyboard and Controller pages alone; those pages show nothing else)
    if (POWER_KEYS.includes(key))
      continue;   // (Restart and Quit: the banner's power menu's, main.tsx)
    const binds = l.row.kind === "binding" || key === BINDINGS_RESET;
    if (binds !== (bind !== undefined))
      continue;
    const line = key === "microphone_level" ? <MicLine key={key} d={l.row} />
      : key === "no_recordings" ? <NoRecordings key={key} d={l.row} />
      : <RowLine key={key} d={l.row} go={go} bind={bind} hasDlss={hasDlss} />;
    (section ?? out).push(line);
  }
  flush();
  return <>{out}</>;
}
export const PageRows = memo(PageRowsOf);
