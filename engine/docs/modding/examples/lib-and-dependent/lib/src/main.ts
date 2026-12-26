// Example Library: a small library mod, for local/example-dependent to depend on. It needs no permission.
//
// mod.toml's "exports" names what other mods may call: `count`, which a dependent imports with
// `import { count } from "mod:local/example-lib"`. A call from another mod comes through the host and is asynchronous
// for the caller (it gets a Promise); here it is a plain function. The library also has an event, "counted", which any
// mod hears as "local/example-lib:counted": it says how many times the library has counted for other mods.
//
// The import names the built file, ./format.js, which the build makes from ./format.ts.

import log from "claysong/log";
import { caller, event } from "claysong/mods";
import { count as words } from "./format.ts";

/** Heard by other mods as "local/example-lib:counted": the counts made for other mods so far. */
const counted = event<{ total: number }>("counted");
let total = 0;

/** A count with the right one of two words: count(1, "rupee", "rupees") is "1 rupee". Another mod's call is counted. */
export function count(n: number, one: string, many: string): string {
  if (caller() !== null) {
    total += 1;
    counted.emit({ total });
  }
  return words(n, one, many);
}

log.info(`example-lib ready: ${words(1, "helper", "helpers")}`);
