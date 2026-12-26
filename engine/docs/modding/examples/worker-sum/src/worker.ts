// Worker Sum's worker: it runs in an interpreter of its own, with no game API (only "claysong", "claysong/log" and
// "claysong/worker"), answers each message from its mod, and throws for a request it cannot do.

import log from "claysong/log";
import { parent } from "claysong/worker";

parent.message.on((request) => {
  const { upTo } = request as { upTo: number };
  if (!Number.isInteger(upTo) || upTo < 1)
    throw new RangeError(`upTo must be a whole number of 1 or more, not ${upTo}`);
  let sum = 0;
  for (let i = 1; i <= upTo; i++)
    sum += i;
  parent.post({ upTo, sum });
});

log.debug("worker ready");
