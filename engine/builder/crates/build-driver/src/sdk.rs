//! The SDK's old place in the game folder, `sdk/tools/`: a build before the mod tools moved into the builder
//! (`Longshot.exe mod`, the crate `modtool`) copied mod-tools' JavaScript there for the game's `claysong mod`. No
//! build puts anything there now; the finish takes out what an older build put there ([`is_tools`]).

/// Where an older build put the tools in the game folder.
pub const TOOLS_PLACE: &str = "sdk/tools";

/// Whether a file of the game folder (its path in it, with `/`) is one an older build put under [`TOOLS_PLACE`]: the
/// finish takes those out.
#[must_use]
pub fn is_tools(rel: &str) -> bool {
    rel.strip_prefix(TOOLS_PLACE).is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_under_sdk_tools_is_the_tools() {
        assert!(is_tools("sdk/tools/lib/game-cli.js"));
        assert!(!is_tools("sdk/tools"));
        assert!(!is_tools("sdk/toolsx/a"));
        assert!(!is_tools("sdk/docs/modding/tools.md"));
    }
}
