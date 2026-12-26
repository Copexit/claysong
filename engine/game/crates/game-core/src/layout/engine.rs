//! What the engine's callbacks over the host's own features read at their sites (crate::engine): the registers each
//! site's instruction left its values in, and the offsets they name.

/// `camera.update` (entry): the player camera is x0.
pub const MOUSE_CAMERA_REG: usize = 0;
/// `text.boxDraw` and `text.boxLayout` (entry): the text box is x0.
pub const PROMPTS_BOX_REG: usize = 0;
/// `font.glyphRender` (entry): FreeType's glyph slot is x1.
pub const PROMPTS_GLYPH_REG: usize = 1;

/// The jitter sites: the view is x28.
pub const JITTER_VIEW_REG: usize = 28;
/// ... and its projection is at the view's +0x1a8.
pub const JITTER_PROJECTION: u64 = 0x1a8;
/// `jitter.viewRows` (after `ldp q21, q22`): the projection's rows 0 (x) and 1 (y) are in q19 and q20.
pub const JITTER_ROWS: (Option<usize>, Option<usize>) = (Some(19), Some(20));
/// `jitter.viewRowX` (after `ldr q26`): row 0 alone, in q26.
pub const JITTER_ROW_X: (Option<usize>, Option<usize>) = (Some(26), None);
/// `jitter.viewRowY` (after `ldr q6`): row 1 alone, in q6.
pub const JITTER_ROW_Y: (Option<usize>, Option<usize>) = (None, Some(6));
