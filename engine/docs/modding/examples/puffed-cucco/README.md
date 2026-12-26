# Puffed Cucco

A cucco of the mod's own whose idle clip, `Wait`, is the mod's: its body (the `Spine` bone) puffing up and back each
second. [content.actor's `animations`](../../assets.md#animations) puts the mod's animation file before the
game's in the copy's AnimationResources.

`anims/puff.gltf` is the source, written by hand: one channel, the bone's scale, by its name. The game's file is made of
it on the author's PC:

    Longshot.exe mod anim docs/modding/examples/puffed-cucco/anims/puff.gltf --loop
    Longshot.exe mod test docs/modding/examples/puffed-cucco

`anims/puff.anim.bfres` is kept with the mod (the curve only: nothing of the game's). For clips that move bones from
their rest pose, animate against your own game's skeleton (never commit or ship it; exporting it is not in the
builder's tools yet). Not yet confirmed in the game: [what a first run must
show](../../../../docs/dev/reference/assets.md#what-a-game-run-has-to-confirm).
