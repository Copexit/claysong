// The UI demo (docs/modding/ui.md): a HUD and a window over claysong/ui's primitives, styled by styles() and
// the theme's tokens, with the kit's controls, a virtualised List of 10,000 rows, a TextInput, and labels in Arabic
// (right to left) and Japanese, shaped by the game.

import { Box, List, Pressable, Text, TextInput, Window, mount, styles, useState } from "claysong/ui";
import { Badge, Button, Card, Column, Row, Section, Toggle } from "claysong/ui/kit";

const ROWS = 10_000;

const s = styles({
  hud: { padding: "$space.3", gap: "$space.2", background: "$shade", borderRadius: "$radius" },
  title: { fontSize: "$text.large", fontWeight: "bold", color: "$inkBright" },
  rtl: { direction: "rtl", flexDirection: "row", gap: "$space.2" },
  list: { size: { height: 440 }, background: "$surfaceSunken", borderRadius: "$radius" },
  row: {
    flexDirection: "row", alignItems: "center", gap: "$space.3", size: { height: 44 },
    padding: { left: "$space.3", right: "$space.3" }, border: 2, borderColor: "#00000000",
    hover: { background: "$selected" },
    focus: { background: "$selected", borderColor: "$focus" },
    selected: { color: "$accent", fontWeight: "bold" },
  },
  index: { size: { width: 80 }, color: "$muted", textAlign: "end" },
});

function Hud() {
  return (
    <Box style={s.hud}>
      <Text style={s.title}>Forest Village</Text>
      <Box style={s.rtl}><Text>غابة كوكيري</Text><Badge tone="accent">١٢</Badge></Box>
      <Text>森の村</Text>
    </Box>
  );
}

function Row10k({ index, selected, onPick }: { index: number; selected: boolean; onPick: (i: number) => void }) {
  return (
    <Pressable style={s.row} selected={selected} onPress={() => onPick(index)} focusKey={"row" + index}>
      <Text style={s.index}>{index + 1}</Text>
      <Text>Row {index + 1}</Text>
    </Pressable>
  );
}

function Tools() {
  const [picked, setPicked] = useState(0);
  const [name, setName] = useState("");
  const [loud, setLoud] = useState(false);
  return (
    <Window title="UI demo" width={720}>
      <Column>
        <Card>
          <Section title="Name">
            <TextInput value={name} placeholder="Type a name (IME too)" maxLength={64} onChange={setName}
              onSubmit={setName} />
            <Row><Text>Hello, {name || "…"}</Text></Row>
          </Section>
          <Toggle label="Loud" value={loud} onChange={setLoud} />
        </Card>
        <List count={ROWS} itemSize={44} selected={picked} onChange={(i: number) => setPicked(i)} style={s.list}
          render={(i: number) => <Row10k index={i} selected={i === picked} onPick={setPicked} />} />
        <Row justify="end"><Button onPress={() => setPicked(0)}>Back to the top</Button></Row>
      </Column>
    </Window>
  );
}

mount(<Hud />, { surface: "hud", region: "top-left" });
export const tools = mount(<Tools />, { open: true });
