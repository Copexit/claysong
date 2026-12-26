// Worker Sum: heavy work given to a worker (docs/modding/workers.md). The mod starts one worker, posts it the numbers
// to add up, and logs the answer when it comes back, at a serial phase of a later frame; the game's frame never waits
// for it. A request the worker cannot do is thrown there and heard as the worker's `error`.

import log from "claysong/log";
import { start } from "claysong/worker";

const worker = start("src/worker.ts");

worker.message.on((answer) => {
  const { upTo, sum } = answer as { upTo: number; sum: number };
  log.info(`1 + ... + ${upTo} = ${sum}`);
});
worker.error.on((e) => log.warn(`the worker failed: ${e.message}${e.stopped ? " (it stopped)" : ""}`));

worker.post({ upTo: 1000 });
worker.post({ upTo: -1 });
worker.post({ upTo: 100000 });
