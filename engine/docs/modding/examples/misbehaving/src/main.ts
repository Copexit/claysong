// TEST MOD, NEVER TO BE PUBLISHED. It breaks the API's rules on purpose, so its tests can check that each
// misdeed becomes the fault the docs promise (docs/modding/scripting.md#errors) without taking the test runner down.
// Nothing here is an example to follow. TypeScript, as the other examples: each call TypeScript refuses carries a
// `@ts-expect-error` saying what the types catch, so `tsc` checks that they still catch it, and the build (which
// strips types and checks none) gives the game the wrong call as written (README.md).
//
// The test picks a misdeed by putting Hero in a map of that name: every update, the mod does what the map's name says.

import { has } from "claysong";
import game, { update, state, flags } from "claysong/game";
import player from "claysong/player";
import log from "claysong/log";

const misdeeds: { readonly [map: string]: () => unknown } = {
  // more than 100 log lines in a second: not an error, the rest of the second's lines are dropped and counted
  "misbehave-flood": () => {
    for (let i = 0; i < 150; i++)
      log.info(`flood line ${i}`);
  },
  // never returns: the fake game cuts the round of listeners off after 2 s, a Timeout fault
  "misbehave-loop": () => {
    for (;;) {
      // (nothing: on purpose)
    }
  },
  // a number where the API takes a feature's name: ArgumentError
  // @ts-expect-error -- a feature is a string, and the types know this version's names
  "misbehave-wrong-type": () => has(42),
  // a name that is no feature of this API (a newer API's, or a typo TypeScript would catch): false, not an error, so a
  // mod for a newer API runs on an older game and asks
  // @ts-expect-error -- not a feature of API 0.1: the types list this version's names
  "misbehave-unknown-feature": () => log.info("mana:", has("player.state.mana")),
  // too few arguments: ArgumentError
  // @ts-expect-error -- has() takes the flag's name
  "misbehave-no-argument": () => flags.has(),
  // half of a UTF-16 surrogate pair, which has no UTF-8 form, where the API takes a value it checks (a flag's name):
  // ArgumentError (log's parts take anything and print it, so the misdeed is not a log line)
  "misbehave-lone-surrogate": () => flags.set("half a pair: \uD83D", 1),
  // an option on() does not have: ArgumentError
  "misbehave-bad-option": () => update.on(() => {}, { once: true }),
  // the API's objects are frozen: a TypeError of the language, thrown in the mod
  "misbehave-assign": () => {
    // @ts-expect-error -- the module's members are read-only in the types too
    game.state = () => null;
  },
  // a flag on the deny list (Hero's age): WriteRefusedError (reason "deny"), and the flag untouched
  "misbehave-write-denied": () => flags.set("Sequence_IsChildhood", 0),
  // more life than Hero's heart containers: ArgumentError (refused, not clamped), and the rupees given beside it are
  // not written either (all or nothing)
  "misbehave-write-too-much": () => player.set({ rupees: 1, life: (player.state()?.maxLife ?? 0) + 4 }),
  // a field PlayerChanges does not have: ArgumentError
  // @ts-expect-error -- PlayerChanges has no "mana"
  "misbehave-write-no-field": () => player.set({ mana: 1 }),
  // a flag of a kind no mod writes (the test makes it an enum): WriteRefusedError (reason "kind")
  "misbehave-write-enum": () => flags.set("example.option", 1),
  // a counter past its 32 bits: ArgumentError
  "misbehave-write-overflow": () => flags.set("example.counter", 2 ** 31),
  // a write outside play (the test pauses the game in this map): no error, the call says false and writes nothing
  "misbehave-write-paused": () => log.info(`write while paused: ${flags.set("example.switch", 1)}`),
  // a listener that throws: a fault, and three in a minute stop the mod
  "misbehave-throw": () => {
    throw new Error("thrown on purpose");
  },
};

update.on(() => {
  const { map } = state();
  if (map !== null && Object.hasOwn(misdeeds, map))
    misdeeds[map]();
});
