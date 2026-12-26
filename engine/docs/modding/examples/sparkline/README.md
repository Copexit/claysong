# Sparkline (`local/sparkline`)

The frame time of the last 4 seconds as a small line in the top left corner, sliding smoothly by real time: a graph
the game moves every present, while the script draws only when a new column comes.

- `stats.history(since, false)` reads the renderer's 62.5 ms columns as typed arrays, stamped with their slot's start
  on the present clock; `next` is what to pass the next time.
- One `Canvas` draws the columns, the newest at the right; it is drawn again only when the columns change.
- A `drift` style (`{ x, y, since }`) slides it left a column's width each column's time, from the newest column's
  slot start: the game adds the move at every present, so the line slides smoothly at any frame rate.
- A box with `overflow: "clip"` and rounded corners cuts the line to the graph.

```sh
Longshot.exe mod test docs/modding/examples/sparkline
```
