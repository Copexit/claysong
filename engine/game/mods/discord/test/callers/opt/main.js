// A mod that sets the Discord status, for system/discord's tests (discord.test.js): it does what the test's driver
// (a stand-in, test/driver) says in its event "do": { to, op: "set" | "clear" | "ipc", activity }, and logs the answer.
import log from "claysong/log";
import ipc from "claysong/ipc";
import { event, self } from "claysong/mods";
import { setActivity, clearActivity } from "mod:system/discord";

event("test/driver:do").on(async (d) => {
  if (d.to !== self) return;
  try {
    if (d.op === "ipc") {   // (it never holds ipc, whatever it calls: the export runs as system/discord)
      ipc.connect("unix:$XDG_RUNTIME_DIR/discord-ipc-0");
      log.info("ipc connected");
      return;
    }
    const r = d.op === "set" ? await setActivity(d.activity) : await clearActivity();
    log.info("answer " + JSON.stringify(r));
  } catch (e) {
    log.info("error " + e.name + (e.reason ? " " + e.reason : "") + (e.permission ? " " + e.permission : ""));
  }
});
