// UI cases: a test mod for claysong/ui's reconciler, never to be published. Each case is a small tree, chosen by the
// setting "case" (a test sets it before the mod starts), that its tests in test/ drive through the fake game: keys,
// effects, a component that throws, hooks out of order, useFrame, useGame and its equality, settings and their rows, slots,
// a refused batch. Most cases are a Window; the settings cases are the mod's settings page.
// TSX, compiled by the game as it loads it.

import { Canvas, Icon, Image, List, Slot, Text, TextInput, Window, memo, mount, project, styles, useEffect, useFrame,
  useGame, useRef, useSetting, useState } from "claysong/ui";
import type { Component, Projected as ProjectedPoint, UiNode } from "claysong/ui";
import { Badge, Button, Column, Row, SettingRow, Toggle } from "claysong/ui/kit";
import player from "claysong/player";
import log from "claysong/log";

const s = styles({
  list: { size: { width: 300, height: 200 } },
  canvas: { size: { width: 100, height: 60 } },
  small: { size: { width: 10, height: 10 } },
  picture: { size: { width: 64, height: 64 } },
});

// keys: each Counter keeps its count when the list is reversed (moved, not made again)
function Counter({ name }: { name: string }) {
  const [n, setN] = useState(0);
  return <Row><Text>{name + " " + n}</Text><Button onPress={() => setN(n + 1)}>{"+" + name}</Button></Row>;
}

function Keys() {
  const [names, setNames] = useState(["a", "b", "c"]);
  return (
    <Window title="keys">
      <Column>{names.map((name) => <Counter key={name} name={name} />)}</Column>
      <Button onPress={() => setNames(names.slice().reverse())}>Reverse</Button>
      <Button onPress={() => setNames(names.slice(1))}>Drop first</Button>
    </Window>
  );
}

function Idle() {
  return <Window title="idle"><Text>still</Text></Window>;
}

function Child() {
  useEffect(() => {
    log.info("child mounted");
    return () => log.info("child gone");
  }, []);
  return <Text>child</Text>;
}

function Effects() {
  const [show, setShow] = useState(true);
  return (
    <Window title="effects">
      {show ? <Child /> : null}
      <Button onPress={() => setShow(!show)}>Toggle child</Button>
    </Window>
  );
}

function Bomb(): UiNode {
  throw new RangeError("boom");
}

function Throws() {
  const [armed, setArmed] = useState(false);
  return (
    <Window title="throws">
      {armed ? <Bomb /> : <Text>safe</Text>}
      <Button onPress={() => setArmed(true)}>Arm</Button>
    </Window>
  );
}

// a render cut short (here a loop the game's time limit stops, once; an out-of-memory does the same): no catch and no
// finally run, and the UI must not be dead after it
let hangOnce = true;
function Hanger() {
  if (hangOnce) {
    hangOnce = false;
    for (;;) {
      // (until the time limit: on purpose)
    }
  }
  return <Text>came back</Text>;
}

function Hang() {
  const [on, setOn] = useState(false);
  return (
    <Window title="hang">
      {on ? <Hanger /> : <Text>waiting</Text>}
      <Button onPress={() => setOn(true)}>Hang</Button>
    </Window>
  );
}

function Order() {
  const [flip, setFlip] = useState(false);
  if (flip)
    useRef(0);   // (wrong on purpose: a hook in an if; no type can say so)
  useState(1);
  return <Window title="order"><Button onPress={() => setFlip(true)}>Flip</Button></Window>;
}

function Ticker() {
  const [n, setN] = useState(0);
  useFrame(() => setN((x) => x + 1));
  return <Window title="frame"><Text>{"ticks " + n}</Text></Window>;
}

function Rupees() {
  const renders = useRef(0);
  renders.current++;
  const rupees = useGame(() => player.state()?.rupees ?? null);
  return <Window title="game"><Text>{"rupees " + rupees}</Text><Text>{"renders " + renders.current}</Text></Window>;
}

// the settings page's cases (mounted on "settings"): a Toggle bound by useSetting
function Settings() {
  const [loud, setLoud] = useSetting("loud");
  return <Column><Toggle label="Loud" value={loud} onChange={setLoud} /></Column>;
}

// the declared settings as their standard rows: <SettingRow>, bound as useSetting binds them
function SettingRows() {
  return <Column><SettingRow id="loud" /><SettingRow id="case" /></Column>;
}

// a slot of the mod's own, filled by a mount on it, after the window's own children
function Slots() {
  useEffect(() => {
    const fill = mount(<Badge>filled</Badge>, { surface: "slot", mod: "local/ui-cases", name: "extra" });
    return () => fill.unmount();
  }, []);
  return <Window title="slots"><Text>host</Text><Text>own</Text><Slot name="extra" /></Window>;
}

function Chat() {
  const [draft, setDraft] = useState("");
  const [sent, setSent] = useState<string[]>([]);
  return (
    <Window title="chat">
      <TextInput label="Message" value={draft} placeholder="Message" onChange={setDraft}
        onSubmit={(text) => { setSent([...sent, text]); setDraft(""); }} />
      <List items={sent} itemSize={40} keyOf={(_, i) => i} render={(line) => <Text>{line}</Text>} style={s.list}
        onPress={(line, i) => log.info("picked " + i + " " + line)} />
    </Window>
  );
}

// refused: an opacity of 2 has a number's shape (the runtime's check) but not its range (the host's), so the host
// refuses the batch
function Refused() {
  const [bad, setBad] = useState(false);
  return (
    <Window title="refused">
      <Text style={bad ? { opacity: 2 } : undefined}>x</Text>
      <Button onPress={() => setBad(true)}>Break</Button>
    </Window>
  );
}

// useGame's equality: a new { life, rupees } each update is the same value when its parts are (shallow, the default);
// isEqual decides instead when given (here: rupees by the ten)
function Purse() {
  const renders = useRef(0);
  renders.current++;
  const hero = useGame(() => ({ life: player.state()?.life ?? 0, rupees: player.state()?.rupees ?? 0 }));
  const tens = useGame(() => player.state()?.rupees ?? 0, (a, b) => Math.floor(a / 10) === Math.floor(b / 10));
  return (
    <Window title="purse">
      <Text>{"life " + hero.life + " tens " + Math.floor(tens / 10)}</Text>
      <Text>{"renders " + renders.current}</Text>
    </Window>
  );
}

function Tens() {
  const renders = useRef(0);
  renders.current++;
  const rupees = useGame(() => player.state()?.rupees ?? 0, (a, b) => Math.floor(a / 10) === Math.floor(b / 10));
  return <Window title="tens"><Text>{"rupees " + rupees}</Text><Text>{"renders " + renders.current}</Text></Window>;
}

// canvas: onDraw runs when the Canvas renders (its props changed), and its list is sent only when it changed; a clip is
// closed for the mod; an onDraw that throws is a fault of the component holding the Canvas
let draws = 0;
function Drawing() {
  const [n, setN] = useState(1);
  const [other, setOther] = useState(0);
  const [boom, setBoom] = useState(false);
  return (
    <Window title="canvas">
      <Canvas style={s.canvas} onDraw={(d) => {
        draws++;
        if (boom)
          throw new RangeError("drawn wrong");
        d.rect({ x: 0, y: 0, w: 100, h: 60, stroke: "$border" });
        d.clip({ x: 10, y: 10, w: 40, h: 40 }, () => {
          for (let i = 0; i < n; i++)
            d.circle({ x: 20 + i * 10, y: 30, r: 4, fill: "#ff000080" });
        });
        d.text("n " + n, { x: 50, y: 4, align: "center", size: 21 });
      }} />
      <Text>{"other " + other + " draws " + draws}</Text>
      <Button onPress={() => setN(n + 1)}>More</Button>
      <Button onPress={() => setOther(other + 1)}>Other</Button>
      <Button onPress={() => setBoom(true)}>Boom</Button>
    </Window>
  );
}

// pictures: an Image of the mod's own (missing: it fails, shown as its place), and the icons; a bad icon is refused
function Pictures() {
  const [bad, setBad] = useState(false);
  return (
    <Window title="pictures">
      <Image src="images/missing.png" fit="cover" tint="$accent" style={s.picture} />
      {/* @ts-expect-error -- "smiley" is no built-in icon: the types refuse it, and so does the host (the case) */}
      <Icon name={bad ? "smiley" : "heart"} tint="$danger" />
      <Button onPress={() => setBad(true)}>Bad icon</Button>
    </Window>
  );
}

// many: past a canvas's 10,000 commands, the call throws at once (no batch is refused)
function Many() {
  return (
    <Window title="many">
      <Canvas style={s.small} onDraw={(d) => {
        for (let i = 0; i < 10001; i++)
          d.line({ x1: 0, y1: 0, x2: 1, y2: 1 });
      }} />
    </Window>
  );
}

// huds: two HUD roots mounted from an effect: one hidden while the game hides its own HUD (the default), one kept
// (hideWithGame false: a timer)
function Huds() {
  useEffect(() => {
    const hearts = mount(<Text>hearts</Text>, { surface: "hud" });
    const timer = mount(<Text>timer</Text>, { surface: "hud", region: "top-right", hideWithGame: false });
    return () => {
      hearts.unmount();
      timer.unmount();
    };
  }, []);
  return <Window title="huds"><Text>huds</Text></Window>;
}

// project: a point in front of the camera and one behind it, as project() places them each frame
const said = (p: ProjectedPoint | null) => (p ? `${p.visible} ${p.behind}` : "null");
function Projected() {
  const [text, setText] = useState("");
  useFrame(() => {
    const now = `${said(project({ x: 0, y: 1, z: -5 }))} / ${said(project({ x: 0, y: 1, z: 9 }))}`;
    if (now !== text)
      setText(now);
  });
  return <Window title="project"><Text>{text}</Text></Window>;
}

// memo: a line drawn again only when its props changed by their fields (its row is made anew each render)
const MemoLine = memo(function MemoLine({ row }: { row: { readonly name: string; readonly n: number } }) {
  log.info(`line ${row.name}`);
  return <Text>{`${row.name} ${row.n}`}</Text>;
});

function Memoed() {
  const [again, setAgain] = useState(0);
  const [b, setB] = useState(0);
  const rows = [{ name: "a", n: 0 }, { name: "b", n: b }];
  return (
    <Window title="memo">
      <Column>{rows.map((r) => <MemoLine key={r.name} row={r} />)}</Column>
      <Button onPress={() => setAgain(again + 1)}>Again</Button>
      <Button onPress={() => setB(b + 1)}>Bump b</Button>
    </Window>
  );
}

type Cases = { readonly [name: string]: Component };
// the cases that are a window, and those that are the settings page: each mount renders nothing for the other's
const WINDOWS: Cases = { keys: Keys, idle: Idle, effects: Effects, throws: Throws, order: Order, frame: Ticker,
  game: Rupees, purse: Purse, tens: Tens, hang: Hang, slots: Slots, chat: Chat, refused: Refused, canvas: Drawing,
  pictures: Pictures, many: Many, huds: Huds, project: Projected, memo: Memoed };
const PAGES: Cases = { settings: Settings, settingrows: SettingRows };

function Pick({ of }: { of: Cases }) {
  const [name] = useSetting("case");
  const Case = of[name];
  return Case ? <Case /> : null;
}

export const handle = mount(<Pick of={WINDOWS} />, { open: true });
export const page = mount(<Pick of={PAGES} />, { surface: "settings" });
