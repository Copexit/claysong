// Memory Viewer: a window that shows the running game's memory as hex, 16 bytes a line, read again each frame. The
// unsafe tier's example (docs/modding/unsafe.md): it holds memory.read, which no mod with the network may hold, and the
// Mods tab marks it Unsafe. TSX, compiled by the game as it loads it.

import { List, Text, TextInput, Window, mount, styles, useGame, useState } from "claysong/ui";
import { Button, Column, Row } from "claysong/ui/kit";
import { read, regions } from "claysong/memory";
import { MemoryError } from "claysong";

const LINES = 8;
const WIDTH = 16;
const hex = (n: number, digits: number) => n.toString(16).padStart(digits, "0");

const s = styles({
  muted: { color: "$muted" },
  danger: { color: "$danger" },
  field: { size: { width: 240 } },
});

/** A line of the dump: its address and its 16 bytes. */
interface DumpLine {
  at: number;
  bytes: number[];
}

/** The lines at address, or the reason the game refused the read */
type Dump = { lines: DumpLine[]; refused?: undefined } | { lines?: undefined; refused: string };

function dump(address: number): Dump {
  try {
    const bytes = new Uint8Array(read(address, LINES * WIDTH));
    return { lines: Array.from({ length: LINES }, (_, i) => ({ at: address + i * WIDTH,
      bytes: Array.from(bytes.subarray(i * WIDTH, (i + 1) * WIDTH)) })) };
  } catch (e) {
    if (e instanceof MemoryError)
      return { refused: `${e.reason} at ${e.address}` };
    throw e;
  }
}

function Line({ line }: { line: DumpLine }) {
  return (
    <Row gap={8}>
      <Text style={s.muted}>{hex(line.at, 10)}</Text>
      <Text>{line.bytes.map((b) => hex(b, 2)).join(" ")}</Text>
    </Row>
  );
}

function Viewer() {
  const parts = regions();
  const [address, setAddress] = useState(parts.length ? parts[0].start : 0);
  const [draft, setDraft] = useState("");
  // (read at each update: the game's memory changes every frame)
  const shown = useGame(() => dump(address), (a, b) => JSON.stringify(a) === JSON.stringify(b));
  const go = (to: number) => setAddress(Math.max(0, to));
  return (
    <Window title="Memory" width={560}>
      <Column gap={6}>
        <Text style={s.muted}>{`${parts.length} part${parts.length === 1 ? "" : "s"} of the game's memory`}</Text>
        <Row gap={8}>
          <TextInput style={s.field} value={draft} placeholder="Address (hex)" onChange={setDraft}
            onSubmit={(text) => { const n = parseInt(text, 16); if (Number.isSafeInteger(n)) go(n); setDraft(""); }} />
          <Button onPress={() => go(address - LINES * WIDTH)}>Back</Button>
          <Button onPress={() => go(address + LINES * WIDTH)}>On</Button>
        </Row>
        {shown.refused !== undefined
          ? <Text style={s.danger}>{`Refused: ${shown.refused}`}</Text>
          // (a row every 30 virtual px: the game draws only the rows that show)
          : <List items={shown.lines} itemSize={30} keyOf={(l) => l.at} render={(l) => <Line line={l} />} />}
      </Column>
    </Window>
  );
}

export const viewer = mount(<Viewer />, { open: true });
