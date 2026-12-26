# Worker Sum

Heavy work given to a worker ([workers](../../workers.md)): the mod starts one with `start()` of
`claysong/worker`, posts it the numbers to add up, and logs each answer when it comes back. The game's frame never
waits for a worker; an answer is heard at a serial phase, like every other event.

What it shows:

- `start("src/worker.ts")`: the worker is a module of the mod's own folder (a TypeScript source, compiled as it is
  loaded, as `src/main.ts` is), run in an interpreter of its own with no game API: it imports only `claysong`, `claysong/log` and
  `claysong/worker`;
- `post()` and `message` on both sides (`worker` in the mod, `parent` in the worker), each message a copied value;
- a throw in the worker heard by the mod as `error` (`stopped` once it has faulted three times);
- no permission: a worker needs none, and has none.

Its tests ([test/sum.test.ts](test/sum.test.ts)) check the answers, the error, and that the worker's log lines are
the mod's, marked with the worker's number.

It is TypeScript, with nothing to build: the game compiles `src/` as it loads it. Run the tests with
`Longshot.exe mod test` in this folder, or from the root of a Claysong checkout (they run headless on the game's own
engine over a fake game, no game needed):

```sh
Longshot.exe mod test docs/modding/examples/worker-sum
```
