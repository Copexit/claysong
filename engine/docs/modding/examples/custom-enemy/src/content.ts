// Custom Enemy's content module: run once while the game starts (docs/modding/content.md). A new enemy, the Brave Octorok:
// a copy of the game's Octorok with three times its life, a drop of its own, a behaviour tree of its own (with two new
// nodes: a hop before what its first command runs), and the mod's
// scripted component "custom-enemy.Flee" (src/flee.ts) on every one. Nothing of the game is in this file: the actor it
// copies is named, and its pack, on the player's PC, is what the new one is made of.

import { actor, text, tree } from "claysong/content";
import log from "claysong/log";

// Its behaviour tree: a copy of the Octorok's main one, the copy's own file in the new pack. A change names a node and a
// parameter of the tree, which are the game's data: they are not written in this repository, so TWEAKS is empty here and
// the copy behaves as the Octorok's own tree. Put yours in it ({ op: "param", node: 3, name: ..., value: ... }), read
// from your own copy of the tree (docs/modding/behaviour.md#trees); the fake game's test shows the form.
const TWEAKS: { op: "param"; node: number | string; name: string; value: number }[] = [];
// Two new nodes (docs/modding/behaviour.md#new-nodes): a sequence that its first command now starts at, which runs a hop
// (one of the game's OneShot nodes, an upward push of its rigid body) and then what the command ran before ({ command: 0
// }, the node it started at in the Octorok's tree). The game makes them only if its own trees use that class, which the
// content stage checks against the player's game when it makes the pack; a game run is what shows the hop.
const brave = tree({
  id: "BraveAction",
  from: "AI/Enemy_Octorok.action.root.ainb",
  add: [
    { id: "Start", kind: "sequence", children: ["Hop", { command: 0 }] },
    { id: "Hop", class: "OneShotPhysicsRigidBodySetVelocityMps", inputs: { LinearVelocity: [0, 3, 0] } },
  ],
  patch: [{ op: "root", command: 0, to: "Start" }, ...TWEAKS],
});

const octorok = actor({
  id: "Brave",
  from: "Enemy_Octorok",
  components: {
    // its life: in the file the life component names (LifeParameters), three times the Octorok's
    Life: { "LifeParameters/MaxLife": { $mul: 3 } },
    // its drop: the Octorok's first drop table's sub-table's third item, a blue rupee three at a time
    Drop: {
      "DropTableResourceList/0/SubTableList/0/Items/2/DropActorName": "Work/Actor/Obj_Rupee_Blue.engine__actor__ActorParam.gyml",
      "DropTableResourceList/0/SubTableList/0/Items/2/DropCreateCount": 3,
    },
    // its behaviour: the tree above, in the Octorok's main slot
    BSA: { ActionSlotMainAin: brave },
  },
  scripts: ["custom-enemy.Flee"],
});

// its name, where the game names enemies
text({ file: "ActorMsg/Enemy.msbt", label: `${octorok}_Name`, text: { en: "Brave Octorok", fr: "Octorok brave" } });

log.info(`content: ${octorok} with ${brave}`);
