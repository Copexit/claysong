// claysong/mods, claysong/net, claysong/ipc and claysong/worker: the modules through which a mod works with other mods, the network
// and its own workers (Modding API spec 7.4, 9.4, 9.8), in JavaScript, run inside each mod's own runtime. It is the source
// of truth for both places it runs:
//
//   - the game: modapi/generate.py turns this file into host/modapi/together_js.h (a C string), and
//     host/modapi/ui_module.c evaluates it in the mod's (or the worker's) QuickJS context the first time it imports one of
//     these modules;
//   - the fake game (`Longshot.exe mod test`): the same file, run on the game's own engine over a fake game
//     (game/crates/modtool/src/testing_game/).
//
// It is one function expression (no `;` after it), called once a runtime with:
//
//   native  the host's part (host/modapi/together.c modtogether_js_define; docs/modding/mods-together.md#for-contributors
//           lists every member): plain functions over values, ids and promises. Every check is the host's: what is
//           refused here is refused again there
//   api     { claysong }: the runtime's own (frozen) object of the module "claysong" (the error classes)
//
// and returns { "claysong/mods": ..., "claysong/net": ..., "claysong/ipc": ..., "claysong/worker": ... }: the modules' objects by specifier,
// frozen, whose own members are their exports (and the object itself their default).
//
// The host delivers what arrives (another mod's event, a registry's change, a socket's message, a worker's message) by
// calling the function given to native.onDeliver, at a serial phase of the frame (a worker: at its own turn), with a kind
// and its values. Values cross between runtimes as copies (the API's structured values): no function, no object of
// another runtime, ever reaches this one. Nothing here comes from the game.
(function claysongTogether(native, api) {
  "use strict";
  // (the built-ins it uses, taken once: the mod's own code runs later and may put its own names on its global)
  const ObjectC = Object, ArrayC = Array, MapC = Map, SetC = Set, StringC = String, SymbolC = Symbol, JSONC = JSON,
    Uint8ArrayC = Uint8Array, NumberC = Number, PromiseC = Promise;
  const freezeOne = ObjectC.freeze, keysOf = ObjectC.keys, isArray = ArrayC.isArray, create = ObjectC.create,
    define = ObjectC.defineProperty, isInteger = NumberC.isInteger, parse = JSONC.parse;
  const rejected = (e) => PromiseC.reject(e);
  const DISPOSE = typeof SymbolC.dispose === "symbol" ? SymbolC.dispose : null;
  const L = api.claysong;
  const inWorker = native.context === "worker";

  function argError(what, message) {
    return new L.ArgumentError(what + ": " + message, {});
  }
  function contextError(what, message) {
    return new L.ContextError(what + ": " + message, {});
  }
  function text(what, v, name) {
    if (typeof v !== "string")
      throw argError(what, name + " must be a string, not " + (v === null ? "null" : typeof v));
    return v;
  }

  // ---- events of this module: an object whose on(listener) returns a Subscription, as the schema's events ----

  // The listeners of one event; deliver() calls each with the value. A throw is a fault of the mod: the rest still run,
  // and the first throw is thrown again at the end so the host counts it (one fault a delivery)
  function emitter(what, watch) {
    const listeners = [];
    let watching = false;
    function update() {
      const want = listeners.length > 0;
      if (watch && want !== watching) {
        watching = want;
        watch(want);
      }
    }
    const event = {
      on(listener, options) {
        if (typeof listener !== "function")
          throw argError(what + ".on()", "needs a function as its first argument");
        if (options !== undefined && (options === null || typeof options !== "object" || keysOf(options).length))
          throw argError(what + ".on()", "its options are an object with no field yet (SubscribeOptions)");
        const entry = { listener };
        listeners.push(entry);
        update();
        let done = false;
        function off() {
          if (done)
            return;
          done = true;
          const i = listeners.indexOf(entry);
          if (i >= 0)
            listeners.splice(i, 1);
          update();
        }
        const sub = { off };
        if (DISPOSE)
          define(sub, DISPOSE, { value: off });
        return freezeOne(sub);
      },
    };
    freezeOne(event);
    function deliver(value) {
      let first = null, threw = false;
      for (const entry of listeners.slice()) {
        if (listeners.indexOf(entry) < 0)
          continue;
        try {
          entry.listener(value);
        } catch (e) {
          if (!threw)
            first = e, threw = true;
        }
      }
      if (threw)
        throw first;
    }
    return { event, deliver, clear() { listeners.length = 0; update(); } };
  }

  // ---- what the host delivers ----

  const onEvent = new MapC();      // full event name -> emitter
  const onRegistry = new MapC();   // registry name -> emitter
  const sockets = new MapC();      // socket id -> its state
  const workers = new MapC();      // worker id -> its state
  const links = new MapC();        // ipc connection id -> its state
  const parent = inWorker ? emitter("parent.message") : null;

  native.onDeliver(function deliver(kind, a, b, c, d) {
    switch (kind) {
    case "event": {   // (full name, data, the mod that emitted it)
      const e = onEvent.get(a);
      if (e)
        e.deliver(b);
      return;
    }
    case "command": {   // (a command of this mod's the player ran from the palette: its id, its arguments)
      const run = commandRuns.get(a);
      if (run)
        run(b);
      return;
    }
    case "registry": {
      const r = onRegistry.get(a);
      if (r)
        r.deliver(undefined);
      return;
    }
    case "net-message": {   // (socket id, text or null, bytes or null)
      const s = sockets.get(a);
      if (s)
        s.message.deliver(freezeOne({ text: b, bytes: c }));
      return;
    }
    case "net-close": {   // (socket id, code, reason, error or null)
      const s = sockets.get(a);
      if (!s)
        return;
      s.open = false;
      sockets.delete(a);
      s.message.clear();
      s.closed.deliver(freezeOne({ code: b, reason: c, error: d }));
      s.closed.clear();
      return;
    }
    case "ipc-open": {   // (connection id)
      const k = links.get(a);
      if (k)
        k.connected = true;
      return;
    }
    case "ipc-data": {   // (connection id, bytes)
      const k = links.get(a);
      if (k)
        k.data.deliver(b);
      return;
    }
    case "ipc-closed": {   // (connection id, reason, error or null)
      const k = links.get(a);
      if (!k)
        return;
      k.connected = false;
      k.open = false;
      links.delete(a);
      k.data.clear();
      k.closed.deliver(freezeOne({ reason: b, error: c }));
      k.closed.clear();
      return;
    }
    case "worker-message": {   // (worker id, value)
      const w = workers.get(a);
      if (w)
        w.message.deliver(b);
      return;
    }
    case "worker-error": {   // (worker id, what happened, whether the worker stopped)
      const w = workers.get(a);
      if (!w)
        return;
      if (c)
        w.running = false;
      w.error.deliver(freezeOne({ message: b, stopped: !!c }));
      return;
    }
    case "worker-exit": {   // (worker id)
      const w = workers.get(a);
      if (w) {
        w.running = false;
        workers.delete(a);
      }
      return;
    }
    case "parent-message":
      if (parent)
        parent.deliver(a);
      return;
    }
  });

  // ---- claysong/mods (spec 9.8) ----

  const LOCAL = /^[a-z][A-Za-z0-9]{0,63}$/;
  const BUILT_IN_REGISTRIES = ["keybinds", "hud", "markers", "commands", "items", "locations", "actors"];

  // "changed" -> "<self>:changed"; "owner/name:changed" as it is. The host checks the name again
  function eventName(what, name) {
    text(what, name, "the event's name");
    if (LOCAL.test(name))
      return native.self + ":" + name;
    const colon = name.lastIndexOf(":");
    if (colon > 0 && name.indexOf("/") > 0 && LOCAL.test(name.slice(colon + 1)))
      return name;
    throw argError(what, "\"" + name + "\" is neither this mod's event (\"changed\": a letter, then letters and digits) "
      + "nor another mod's (\"owner/name:changed\")");
  }
  function registryName(what, name) {
    text(what, name, "the registry's name");
    if (BUILT_IN_REGISTRIES.indexOf(name) >= 0)
      return name;
    if (LOCAL.test(name))
      return native.self + ":" + name;
    const colon = name.lastIndexOf(":");
    if (colon > 0 && name.indexOf("/") > 0 && LOCAL.test(name.slice(colon + 1)))
      return name;
    throw argError(what, "\"" + name + "\" is not a registry's name: one of Claysong's (" + BUILT_IN_REGISTRIES.join(", ")
      + "), this mod's own (\"targets\") or another mod's (\"owner/name:targets\")");
  }

  const modEvents = new MapC();   // full name -> the event object handed out (one per name)
  function event(name) {
    if (inWorker)
      throw contextError("claysong/mods event()", "a worker has no mods API");
    const full = eventName("claysong/mods event()", name);
    let ev = modEvents.get(full);
    if (ev)
      return ev;
    let e = onEvent.get(full);
    if (!e) {
      e = emitter("event \"" + full + "\"", (want) => native.listen(full, want));
      onEvent.set(full, e);
    }
    const own = full.slice(0, full.lastIndexOf(":")) === native.self;
    ev = freezeOne({
      name: full,
      on: e.event.on,
      emit(data) {
        if (!own)
          throw contextError("event \"" + full + "\" emit()", "only " + full.slice(0, full.lastIndexOf(":"))
            + " emits its own events; this mod listens to them");
        native.emit(full.slice(full.lastIndexOf(":") + 1), data === undefined ? null : data);
      },
    });
    modEvents.set(full, ev);
    return ev;
  }

  function emit(name, data) {
    text("claysong/mods emit()", name, "the event's name");
    if (!LOCAL.test(name))
      throw argError("claysong/mods emit()", "a mod emits its own events, by their short name (\"changed\"); \"" + name
        + "\" is not one");
    event(name).emit(data);
  }

  const registries = new MapC();
  function registry(name) {
    if (inWorker)
      throw contextError("claysong/mods registry()", "a worker has no mods API");
    const full = registryName("claysong/mods registry()", name);
    let reg = registries.get(full);
    if (reg)
      return reg;
    let e = onRegistry.get(full);
    if (!e) {
      e = emitter("registry \"" + full + "\" changed", (want) => native.regWatch(full, want));
      onRegistry.set(full, e);
    }
    reg = freezeOne({
      name: full,
      add(entry) {
        const id = native.regAdd(full, entry === undefined ? null : entry);
        let done = false;
        function remove() {
          if (done)
            return;
          done = true;
          native.regRemove(full, id);
        }
        const handle = { remove };
        if (DISPOSE)
          define(handle, DISPOSE, { value: remove });
        return freezeOne(handle);
      },
      list() {
        const all = native.regList(full);
        for (const x of all)
          freezeOne(x);
        return freezeOne(all);
      },
      changed: e.event,
    });
    registries.set(full, reg);
    return reg;
  }

  // A command of the palette (the built-in registry "commands"): its entry added, and its function run when the player
  // chooses it (the host delivers "command" with its id and its arguments, checked against the entry's). The host checks
  // the entry again: one it cannot read is left out of the palette
  const commandRuns = new MapC();   // command id -> its function
  function command(entry, run) {
    if (inWorker)
      throw contextError("claysong/mods command()", "a worker has no mods API");
    if (entry === null || typeof entry !== "object" || isArray(entry))
      throw argError("claysong/mods command()", "its first argument is the command: { id, label, help?, args? }");
    if (typeof run !== "function")
      throw argError("claysong/mods command()", "needs the function the command runs as its second argument");
    const id = text("claysong/mods command()", entry.id, "the command's id");
    if (!LOCAL.test(id))
      throw argError("claysong/mods command()", "\"" + id + "\" is not a command's id (a letter, then letters and digits)");
    if (commandRuns.has(id))
      throw argError("claysong/mods command()", "this mod has a command \"" + id + "\" already");
    const handle = registry("commands").add(entry);
    commandRuns.set(id, run);
    let done = false;
    function remove() {
      if (done)
        return;
      done = true;
      commandRuns.delete(id);
      handle.remove();
    }
    const h = { remove };
    if (DISPOSE)
      define(h, DISPOSE, { value: remove });
    return freezeOne(h);
  }

  // An object of another mod's exports, each an async function calling it through the host
  function imports(id, names) {
    const o = create(null);
    for (const name of names)
      o[name] = { [name]: (...args) => native.call(id, name, args) }[name];
    return freezeOne(o);
  }

  function load(id) {
    if (inWorker)
      return rejected(contextError("claysong/mods load()", "a worker has no mods API"));
    try {
      text("claysong/mods load()", id, "the mod's id");
      return native.load(id).then((names) => (names === null ? null : imports(id, names)));
    } catch (e) {
      return rejected(e);
    }
  }

  function guard(permission, fn) {
    text("claysong/mods guard()", permission, "the permission");
    if (typeof fn !== "function")
      throw argError("claysong/mods guard()", "needs the function it guards as its second argument");
    native.checkPermission(permission);   // (a permission this API has, or ArgumentError)
    const guarded = function (...args) {
      const caller = native.caller();
      if (caller !== null && !native.callerHas(permission))
        throw new L.PermissionError(caller + " called an export of " + native.self + " that needs " + permission
          + ", which " + caller + " does not hold", { permission });
      return fn.apply(this, args);
    };
    return freezeOne(guarded);
  }

  function inMod(what) {
    if (inWorker)
      throw contextError("claysong/mods " + what, "a worker has no mods API");
  }

  // ---- (system mods only: mods.inspect and mods.control, docs/modding/system-mods.md) ----

  // A value deep-frozen once: inspect() hands the same snapshot back for the rest of its frame
  function deepFreeze(v) {
    if (v !== null && typeof v === "object" && !ObjectC.isFrozen(v)) {
      for (const k of keysOf(v))
        deepFreeze(v[k]);
      freezeOne(v);
    }
    return v;
  }
  let lastSnapshot = null;
  function inspect() {
    inMod("inspect()");
    const v = native.inspect();
    if (v !== lastSnapshot)
      lastSnapshot = deepFreeze(v);
    return v;
  }
  function modId(what, id) {
    return text("claysong/mods " + what, id, "the mod's id");
  }

  const mods = {
    self: native.self,
    inspect,
    logs(id) { inMod("logs()"); return deepFreeze(native.logs(modId("logs()", id))); },
    restart(id) { inMod("restart()"); return native.restart(modId("restart()", id)); },
    setEnabled(id, on) {
      inMod("setEnabled()");
      if (typeof on !== "boolean")
        throw argError("claysong/mods setEnabled()", "its second argument is true (on) or false (off)");
      return native.setEnabled(modId("setEnabled()", id), on);
    },
    reload(id) { inMod("reload()"); return native.reload(modId("reload()", id)); },
    running(id) { inMod("running()"); return native.running(text("claysong/mods running()", id, "the mod's id")); },
    caller() { inMod("caller()"); return native.caller(); },
    load,
    guard,
    event,
    emit,
    registry,
    command,
    claimant(claim) { inMod("claimant()"); return native.claimant(text("claysong/mods claimant()", claim, "the claim")); },
    claims() { inMod("claims()"); return freezeOne(native.claims()); },
  };

  // ---- claysong/net (spec 9.4) ----

  const METHODS = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"];

  function socketOf(id, protocol, url) {
    const s = { open: true, message: emitter("socket message"), closed: emitter("socket closed") };
    sockets.set(id, s);
    return freezeOne({
      url,
      protocol,
      get open() { return s.open; },
      send(data) {
        if (typeof data !== "string" && !(data instanceof Uint8ArrayC))
          throw argError("socket send()", "sends a string (a text message) or a Uint8Array (a binary one)");
        if (!s.open)
          throw contextError("socket send()", "the socket is closed");
        native.netSend(id, data);
      },
      close(code, reason) {
        if (code !== undefined && (!isInteger(code) || (code !== 1000 && (code < 3000 || code > 4999))))
          throw argError("socket close()", "a close code is 1000, or one of 3000 to 4999");
        if (reason !== undefined)
          text("socket close()", reason, "the reason");
        if (s.open)
          native.netClose(id, code === undefined ? 1000 : code, reason === undefined ? "" : reason);
      },
      message: s.message.event,
      closed: s.closed.event,
    });
  }

  function connect(url, options) {
    try {
      if (inWorker)
        throw contextError("claysong/net connect()", "a worker has no network; its mod has");
      text("claysong/net connect()", url, "the URL");
      let protocols = [];
      if (options !== undefined) {
        if (options === null || typeof options !== "object")
          throw argError("claysong/net connect()", "its options are an object (ConnectOptions)");
        for (const k of keysOf(options))
          if (k !== "protocols")
            throw argError("claysong/net connect()", "its options have no field \"" + k + "\"");
        if (options.protocols !== undefined) {
          if (!isArray(options.protocols) || options.protocols.some((p) => typeof p !== "string"))
            throw argError("claysong/net connect()", "protocols is a list of strings");
          protocols = options.protocols.slice();
        }
      }
      return native.netConnect(url, protocols).then((r) => socketOf(r[0], r[1], r[2]));
    } catch (e) {
      return rejected(e);
    }
  }

  function responseOf(r) {
    const body = r.body, headers = freezeOne(r.headers);
    return freezeOne({
      status: r.status,
      ok: r.status >= 200 && r.status < 300,
      url: r.url,
      headers,
      bytes() { return new Uint8ArrayC(body); },
      text() {
        if (r.text === null)
          throw new L.NetError("the body of " + r.url + " is not UTF-8 text", { url: r.url, reason: "not-text" });
        return r.text;
      },
      json() { return parse(this.text()); },
    });
  }

  function fetch(url, options) {
    try {
      if (inWorker)
        throw contextError("claysong/net fetch()", "a worker has no network; its mod has");
      text("claysong/net fetch()", url, "the URL");
      let method = "GET", headers = create(null), body = null, timeout = 30;
      if (options !== undefined) {
        if (options === null || typeof options !== "object")
          throw argError("claysong/net fetch()", "its options are an object (FetchOptions)");
        for (const k of keysOf(options))
          if (k !== "method" && k !== "headers" && k !== "body" && k !== "timeout")
            throw argError("claysong/net fetch()", "its options have no field \"" + k + "\"");
        if (options.method !== undefined) {
          if (METHODS.indexOf(options.method) < 0)
            throw argError("claysong/net fetch()", "method is one of " + METHODS.join(", "));
          method = options.method;
        }
        if (options.headers !== undefined) {
          if (options.headers === null || typeof options.headers !== "object")
            throw argError("claysong/net fetch()", "headers is an object of strings");
          for (const k of keysOf(options.headers))
            headers[k] = text("claysong/net fetch()", options.headers[k], "the header " + k);
        }
        if (options.body !== undefined && options.body !== null) {
          if (typeof options.body !== "string" && !(options.body instanceof Uint8ArrayC))
            throw argError("claysong/net fetch()", "body is a string or a Uint8Array");
          body = options.body;
        }
        if (options.timeout !== undefined) {
          if (typeof options.timeout !== "number" || !(options.timeout > 0 && options.timeout <= 120))
            throw argError("claysong/net fetch()", "timeout is in seconds, more than 0 and at most 120");
          timeout = options.timeout;
        }
      }
      return native.netFetch(url, method, headers, body, timeout).then(responseOf);
    } catch (e) {
      return rejected(e);
    }
  }

  const net = { connect, fetch, limits: freezeOne(native.netLimits()) };

  // ---- claysong/ipc (spec 9.4.1) ----

  // A Connection: a mod's resource (the spec's handle grammar, 9.2.1): close() is its release ([Symbol.dispose] too),
  // after which its other members throw StaleHandleError and nothing more is heard of it
  function connectionOf(id, endpoint) {
    const k = { released: false, open: true, connected: false, data: emitter("connection data"),
      closed: emitter("connection closed") };
    links.set(id, k);
    function live(what) {
      if (k.released)
        throw new L.StaleHandleError("connection " + what + ": the connection was closed by its mod (close())", {});
    }
    function close() {
      if (k.released)
        return;
      k.released = true;
      k.open = false;
      links.delete(id);
      k.data.clear();
      k.closed.clear();
      native.ipcClose(id);
    }
    const c = {
      endpoint,
      send(bytes) {
        live("send()");
        if (!(bytes instanceof Uint8ArrayC))
          throw argError("connection send()", "sends a Uint8Array");
        if (!k.open)
          return false;
        return native.ipcSend(id, bytes);
      },
      connected() {
        live("connected()");
        return k.open && native.ipcConnected(id);
      },
      close,
      data: freezeOne({ on(fn, o) { live("data.on()"); return k.data.event.on(fn, o); } }),
      closed: freezeOne({ on(fn, o) { live("closed.on()"); return k.closed.event.on(fn, o); } }),
    };
    if (DISPOSE)
      define(c, DISPOSE, { value: close });
    return freezeOne(c);
  }

  function ipcConnect(endpoint) {
    if (inWorker)
      throw contextError("claysong/ipc connect()", "a worker has no IPC; its mod has");
    text("claysong/ipc connect()", endpoint, "the endpoint");
    return connectionOf(native.ipcConnect(endpoint), endpoint);
  }

  const ipc = { connect: ipcConnect, limits: freezeOne(native.ipcLimits()), pid: native.ipcPid() };

  // ---- claysong/worker (spec 7.4) ----

  function start(path) {
    if (inWorker)
      throw contextError("claysong/worker start()", "a worker starts no workers of its own");
    text("claysong/worker start()", path, "the module's path");
    const id = native.workerStart(path);
    const w = { running: true, message: emitter("worker message"), error: emitter("worker error") };
    workers.set(id, w);
    return freezeOne({
      get running() { return w.running; },
      post(value) {
        if (!w.running)
          throw contextError("worker post()", "the worker has stopped");
        native.workerPost(id, value === undefined ? null : value);
      },
      terminate() {
        if (!w.running)
          return;
        w.running = false;
        workers.delete(id);
        native.workerStop(id);
      },
      message: w.message.event,
      error: w.error.event,
    });
  }

  const parentObject = freezeOne({
    post(value) {
      if (!inWorker)
        throw contextError("claysong/worker parent.post()", "only a worker has a parent; a mod posts to its worker");
      native.parentPost(value === undefined ? null : value);
    },
    message: inWorker ? parent.event : freezeOne({
      on() {
        throw contextError("claysong/worker parent.message.on()", "only a worker has a parent");
      },
    }),
  });

  const worker = { start, parent: parentObject, limits: freezeOne(native.workerLimits()) };

  return {
    "claysong/mods": freezeOne(mods),
    "claysong/net": freezeOne(net),
    "claysong/ipc": freezeOne(ipc),
    "claysong/worker": freezeOne(worker),
  };
})
