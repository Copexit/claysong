# Checker Grass

An example [texture pack](../../textures.md): one image, `textures/Grass_A_Alb.png`, a 4 by 4 checker of two greens
drawn for this example (no game data), in place of the texture of that name. A pack has no script, so it has no
`mod test`: `Longshot.exe mod check docs/modding/examples/checker-grass` decodes each image as the game does. Whether
the name is one of the game's textures needs the game's own files, so only a game run says (the game's log names each
texture a pack replaces, and one it never meets: [If a texture is not replaced](../../textures.md#if-a-texture-is-not-replaced)).
