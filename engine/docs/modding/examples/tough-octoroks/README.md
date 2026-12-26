# Tough Octoroks

An example of the permission `content.patch` ([typed patches](../../content.md#typed-patches)): a content module that
calls `patch()` once, setting every Octorok's life to twelve. The content stage writes it as a `patches/` file of the
mod's, so it applies, conflicts and is logged as such a file would be; it needs no `content.add`.

`Longshot.exe mod test docs/modding/examples/tough-octoroks` checks the file the game would make.
