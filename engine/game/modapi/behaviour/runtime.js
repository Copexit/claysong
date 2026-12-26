// claysong/behaviour: scripted components, a mod's own behaviour attached to actor types (docs/modding/behaviour.md), in
// JavaScript run inside each mod's own runtime. It is the source of truth for both places it runs:
//
//   - the game: modapi/generate.py turns this file into host/modapi/behaviour_js.h (a C string), and
//     host/modapi/ui_module.c evaluates it in the mod's QuickJS context the first time the mod imports the module;
//   - the fake game (`Longshot.exe mod test`): the same file, run on the game's own engine over a fake game
//     (game/crates/modtool/src/testing_game/).
//
// It is one function expression (no `;` after it), called once a runtime with:
//
//   native  the host's part (host/modapi/ui_module.c behaviour_module): attached(), the [type, component name] pairs the
//           mod's content module declared (content.actor's `scripts`), the actor types its own new actors are
//   api     { claysong, actors, game, log }: the runtime's own (frozen) objects of those modules
//
// and returns { "claysong/behaviour": ... }, frozen.
//
// How it runs. Nothing is built on new engine hooks: a component is fed by the actors' events (spawned, removed, died,
// damaged, lifted: each subscribed with the type as its filter, so the host tells it only of attached types) and by
// game.update, where each component that has onUpdate is run for its actors at its own rate, from actors.list({ type })
// (the frame's frozen snapshot, made once a frame however many ask). With nothing attached there is no subscription at all
// (gate 5); a type nothing is attached to costs nothing. Every callback runs in the mod's own time, under its budget.
// Caps: COMPONENTS definitions, TYPES attached types, ACTORS actors with state, UPDATES onUpdate calls a frame (the rest
// wait for the next: each actor's dt says how long it waited). Nothing here comes from the game.
//
// Calls and queries from a behaviour tree (call, query: docs/dev/reference/behaviour-trees.md#calling-a-mods-code-from-a-tree)
// go over the mod's own flags (content.flag) and claysong/game: a tree's node that sets a game flag sets one of the mod's,
// which flagChanged hears at the serial point a frame later (call runs the function then and sets the flag back to 0);
// a tree's node that reads a game flag reads one the mod's query function wrote at the last serial point (game.update). No
// script runs on the game's threads: a tree only sets and reads flags. Caps: CALLS calls and QUERIES queries a mod.
(function claysongBehaviour(native, api) {
  "use strict";
  const ObjectC = Object, MapC = Map, NumberC = Number, SymbolC = Symbol;
  const freeze = ObjectC.freeze, isFinite = NumberC.isFinite;
  const L = api.claysong, A = api.actors, G = api.game, LOG = api.log;
  const COMPONENTS = 64, TYPES = 64, ACTORS = 256, UPDATES = 512, SCRIPTS = 16, CALLS = 32, QUERIES = 32;
  const FLAG = /^M[0-9a-f]{8}\.[A-Za-z][A-Za-z0-9]{0,23}$/;   // (a mod's flag: content.flag's <word>.<id>)
  const HOOKS = ["onSpawn", "onUpdate", "onDamaged", "onDied", "onLifted", "onRemoved"];
  const NAME = /^[A-Za-z][A-Za-z0-9_-]*(\.[A-Za-z][A-Za-z0-9_-]*)+$/;

  function argError(what, message) {
    return new L.ArgumentError(what + ": " + message, {});
  }
  function limitError(what, message) {
    return new L.LimitError(what + ": " + message, {});
  }

  const defs = new MapC();       // name -> { name, def, rate }
  const types = new MapC();      // type -> { names: [component names], subs: [Subscription] }
  const live = new MapC();       // actor key -> { key, type, actor, states: Map(name -> state), due: Map(name -> seconds) }
  let updateSub = null, dropped = 0, warned = false, clock = 0, updates = 0;

  // ---- faults: every callback runs, and the first throw is thrown again at the end (one fault a delivery, the host's)
  function run(calls) {
    let first = null;
    for (const call of calls) {
      try {
        call();
      } catch (e) {
        if (first === null)
          first = { e };
      }
    }
    if (first !== null)
      throw first.e;
  }

  function stateOf(rec, c) {
    if (!rec.states.has(c.name))
      rec.states.set(c.name, c.def.state ? c.def.state() : {});
    return rec.states.get(c.name);
  }

  // an actor of an attached type seen: its record (state made at its first callback), or null past the cap
  function track(key, type, actor) {
    let rec = live.get(key);
    if (rec)
      return rec;
    if (live.size >= ACTORS) {
      dropped++;
      if (!warned) {
        warned = true;
        // (said once; `stats()` counts them)
        LOG.warn("claysong/behaviour: more than " + ACTORS + " actors have components: the others get none (stats().dropped)");
      }
      return null;
    }
    rec = { key, type, actor, states: new MapC(), last: new MapC() };
    live.set(key, rec);
    return rec;
  }

  function componentsOf(type) {
    const t = types.get(type);
    return t ? t.names.map((n) => defs.get(n)).filter((c) => c) : [];
  }

  function spawn(info) {
    const rec = track(info.key, info.type, info.actor);
    if (!rec)
      return;
    run(componentsOf(info.type).map((c) => () => {
      rec.last.set(c.name, clock);
      if (c.def.onSpawn)
        c.def.onSpawn(info, stateOf(rec, c));
    }));
  }

  function hear(hook) {
    return (e) => {
      const rec = live.get(e.key);
      if (!rec)
        return;
      run(componentsOf(rec.type).map((c) => () => {
        if (c.def[hook])
          c.def[hook](e, stateOf(rec, c), e);
      }));
    };
  }

  function removed(e) {
    const rec = live.get(e.key);
    if (!rec)
      return;
    try {
      run(componentsOf(rec.type).map((c) => () => {
        if (c.def.onRemoved && rec.states.has(c.name))
          c.def.onRemoved(e, rec.states.get(c.name));
      }));
    } finally {
      live.delete(e.key);   // (its state dropped)
    }
  }

  // game.update: each component with onUpdate, for each of its actors whose turn has come (its rate), at most UPDATES calls
  function update(f) {
    clock += f.dt > 0 && isFinite(f.dt) ? f.dt : 0;
    const due = [];
    for (const [type, t] of types) {
      const comps = t.names.map((n) => defs.get(n)).filter((c) => c && c.def.onUpdate);
      if (!comps.length)
        continue;
      for (const info of A.list({ type })) {
        const rec = live.get(info.key);
        if (!rec)
          continue;
        for (const c of comps) {
          if (!rec.last.has(c.name)) {   // (not run for it yet: its time counts from now)
            rec.last.set(c.name, clock);
            continue;
          }
          const dt = clock - rec.last.get(c.name);
          if (c.rate > 0 && dt + 1e-9 < 1 / c.rate)
            continue;
          due.push({ rec, c, info, dt });
        }
      }
    }
    // (past UPDATES, those that waited longest first: the others are due again at the next frame, so none starves)
    if (due.length > UPDATES)
      due.sort((x, y) => y.dt - x.dt);
    const calls = [];
    for (const d of due.length > UPDATES ? due.slice(0, UPDATES) : due) {
      d.rec.last.set(d.c.name, clock);
      calls.push(() => d.c.def.onUpdate(d.info, stateOf(d.rec, d.c), d.dt));
    }
    updates += calls.length;
    run(calls);
  }

  function anyUpdate() {
    for (const t of types.values())
      for (const n of t.names)
        if (defs.has(n) && defs.get(n).def.onUpdate)
          return true;
    return false;
  }
  function watchUpdate() {
    const want = anyUpdate();
    if (want && !updateSub)
      updateSub = G.update.on(update);
    else if (!want && updateSub) {
      updateSub.off();
      updateSub = null;
    }
  }

  // a type's events subscribed, the first time something is attached to it; the actors already there spawned now
  function watchType(type) {
    let t = types.get(type);
    if (t)
      return t;
    if (types.size >= TYPES)
      throw limitError("attach()", "components are attached to at most " + TYPES + " types");
    const filter = { type };
    t = { names: [], subs: [] };
    types.set(type, t);
    try {
      t.subs.push(A.spawned.on((e) => {
        const info = A.info(e.actor);
        spawn(info || { actor: e.actor, key: e.key, type: e.type });
      }, filter));
      t.subs.push(A.removed.on(removed, filter));
      t.subs.push(A.died.on(hear("onDied"), filter));
      t.subs.push(A.damaged.on(hear("onDamaged"), filter));
      t.subs.push(A.lifted.on(hear("onLifted"), filter));
    } catch (e) {
      for (const s of t.subs)
        s.off();
      types.delete(type);
      throw e;
    }
    return t;
  }

  function unwatchType(type) {
    const t = types.get(type);
    if (!t || t.names.length)
      return;
    for (const s of t.subs)
      s.off();
    types.delete(type);
    for (const [key, rec] of live)
      if (rec.type === type)
        live.delete(key);
  }

  function attachOne(type, name) {
    const t = watchType(type);
    if (t.names.includes(name))
      return;
    if (t.names.length >= SCRIPTS)
      throw limitError("attach()", "at most " + SCRIPTS + " components on one type");
    t.names.push(name);
    watchUpdate();
    if (defs.has(name))
      for (const info of A.list({ type }))
        spawnOne(info, defs.get(name));
  }
  // a component newly attached to an actor already there: its own onSpawn only
  function spawnOne(info, c) {
    const rec = track(info.key, info.type, info.actor);
    if (!rec || rec.states.has(c.name))
      return;
    rec.last.set(c.name, clock);
    if (c.def.onSpawn)
      c.def.onSpawn(info, stateOf(rec, c));
  }

  function detachOne(type, name) {
    const t = types.get(type);
    const i = t ? t.names.indexOf(name) : -1;
    if (i < 0)
      return;
    t.names.splice(i, 1);
    for (const rec of live.values())
      if (rec.type === type)
        rec.states.delete(name), rec.last.delete(name);
    unwatchType(type);
    watchUpdate();
  }

  // ---- the module
  function component(name, def) {
    if (typeof name !== "string" || name.length < 3 || name.length > 64 || !NAME.test(name))
      throw argError("component()", "its name is parts between '.', each a letter then letters, digits, _ and - (\"mymod.Flee\")");
    if (def === null || typeof def !== "object")
      throw argError("component()", "its second argument is an object of callbacks");
    for (const k of ObjectC.keys(def))
      if (!HOOKS.includes(k) && k !== "state" && k !== "rate")
        throw argError("component()", "\"" + k + "\" is not one of state, rate, " + HOOKS.join(", "));
    for (const k of HOOKS.concat(["state"]))
      if (def[k] !== undefined && typeof def[k] !== "function")
        throw argError("component()", k + " is a function");
    let rate = 10;   // (onUpdate ten times a second, unless the component says)
    if (def.rate !== undefined) {
      if (def.rate === "frame")
        rate = 0;
      else if (typeof def.rate !== "number" || !(def.rate > 0 && def.rate <= 60))
        throw argError("component()", "rate is \"frame\" (every frame) or a number of times a second, above 0 and up to 60");
      else
        rate = def.rate;
    }
    if (defs.has(name))
      throw argError("component()", "\"" + name + "\" is this mod's component already");
    if (defs.size >= COMPONENTS)
      throw limitError("component()", "a mod has at most " + COMPONENTS + " components");
    const c = freeze({ name, def: freeze(ObjectC.assign({}, def)), rate });
    defs.set(name, c);
    // (the types the mod's content attached it to, now that it exists)
    for (const pair of native.attached())
      if (pair[1] === name)
        attachOne(pair[0], name);
    for (const [type, t] of types)
      if (t.names.includes(name))
        for (const info of A.list({ type }))
          spawnOne(info, c);
    watchUpdate();
    return freeze({ name });
  }

  function nameOf(what, c) {
    const name = c !== null && typeof c === "object" && typeof c.name === "string" ? c.name : c;
    if (typeof name !== "string" || !NAME.test(name))
      throw argError(what, "the component is its name (\"mymod.Flee\") or what component() returned");
    return name;
  }
  function typeOf(what, type) {
    if (typeof type !== "string" || !/^[A-Za-z0-9_]{1,63}$/.test(type))
      throw argError(what, "the type is an actor's game name (Enemy_Octorok), or one of the mod's");
    return type;
  }

  function attach(type, c) {
    const name = nameOf("attach()", c);
    type = typeOf("attach()", type);
    attachOne(type, name);
    let done = false;
    const off = () => {
      if (done)
        return;
      done = true;
      detachOne(type, name);
    };
    return freeze({ off, [typeof SymbolC.dispose === "symbol" ? SymbolC.dispose : "dispose"]: off });
  }

  // ---- calls and queries from a tree, over the mod's flags
  const calls = new MapC();     // flag -> { fn, sub }
  const queries = new MapC();   // flag -> fn
  let querySub = null, called = 0, answered = 0;

  function flagOf(what, name) {
    if (typeof name !== "string" || !FLAG.test(name))
      throw argError(what, "the flag is one of the mod's own, as content.flag named it (\"M1a2b3c4d.Ping\"): a bool or an int");
    return name;
  }
  function disposer(off) {
    return freeze({ off, [typeof SymbolC.dispose === "symbol" ? SymbolC.dispose : "dispose"]: off });
  }

  function call(name, fn) {
    name = flagOf("call()", name);
    if (typeof fn !== "function")
      throw argError("call()", "its second argument is the function a tree's set of the flag calls");
    if (calls.has(name) || queries.has(name))
      throw argError("call()", "\"" + name + "\" is this mod's call or query already");
    if (calls.size >= CALLS)
      throw limitError("call()", "a mod has at most " + CALLS + " calls");
    // (a tree's write of anything but 0 is a call: fn(value), then the flag back to 0, so the next write is heard too;
    // writes of one frame are one call, the last value)
    const sub = G.flagChanged.on((e) => {
      if (!e.value || !calls.has(name))
        return;
      called++;
      try {
        fn(e.value);
      } finally {
        G.flags.set(name, 0);
      }
    }, { flag: name });
    calls.set(name, { fn, sub });
    let done = false;
    return disposer(() => {
      if (done)
        return;
      done = true;
      sub.off();
      calls.delete(name);
    });
  }

  // each query's function at the serial point (game.update), its answer written to its flag when it is not the flag's
  function answer() {
    run([...queries].map(([name, fn]) => () => {
      const v = fn();
      const n = v === true ? 1 : v === false ? 0 : v;
      if (typeof n !== "number" || !NumberC.isInteger(n) || n < -2147483648 || n > 2147483647)
        throw argError("query()", name + ": its function returns true, false or a whole number of 32 bits");
      answered++;
      if (G.flags.get(name) !== n)
        G.flags.set(name, n);
    }));
  }

  function query(name, fn) {
    name = flagOf("query()", name);
    if (typeof fn !== "function")
      throw argError("query()", "its second argument is the function that answers the trees, once a frame");
    if (calls.has(name) || queries.has(name))
      throw argError("query()", "\"" + name + "\" is this mod's call or query already");
    if (queries.size >= QUERIES)
      throw limitError("query()", "a mod has at most " + QUERIES + " queries");
    queries.set(name, fn);
    if (!querySub)
      querySub = G.update.on(answer);
    let done = false;
    return disposer(() => {
      if (done)
        return;
      done = true;
      queries.delete(name);
      if (!queries.size && querySub) {
        querySub.off();
        querySub = null;
      }
    });
  }

  // (what it holds now: for a mod's own checks and the fake game's tests)
  function stats() {
    let states = 0;
    for (const rec of live.values())
      states += rec.states.size;
    return freeze({ components: defs.size, types: types.size, actors: live.size, states, dropped, updates, listening: !!updateSub,
      calls: calls.size, queries: queries.size, called, answered });
  }
  function stateFor(key, name) {
    const rec = live.get(key);
    return rec && rec.states.has(name) ? rec.states.get(name) : undefined;
  }

  return freeze({ "claysong/behaviour": freeze({ component, attach, call, query, stats, stateFor }) });
})
