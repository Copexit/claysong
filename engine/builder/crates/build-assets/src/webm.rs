//! The movie's WebM, for the one frame the banner takes: the video track's codec and its frames, in the order the
//! decoder eats them.
//!
//! `matroska-demuxer` reads the container (Matroska and WebM, simple blocks and block groups, sizes known or not, cues
//! and all); this is the thin part that is ours: pick the video track, keep its frames in file order, and say the
//! reason when there is none. VP9's blocks are stored in decode order, which is the order the decoder takes them.

use build_core::{Error, Result};
use matroska_demuxer::{Frame, MatroskaFile, TrackType};
use std::io::Cursor;

/// The movie's video track: its codec (`V_VP9` in the dumps this recipe is for) and its frames' payloads.
pub struct Movie {
    /// The video track's CodecID (`V_VP9`, `V_VP8`, `V_AV1`, ...).
    pub codec: String,
    /// Its frames' payloads, in file order.
    pub frames: Vec<Vec<u8>>,
    /// Which of those payloads the container marks as a keyframe (`false` when it does not say): a decoder can start
    /// at one instead of at the movie's first byte.
    pub keyframes: Vec<bool>,
}

fn why(msg: impl Into<String>) -> Error {
    Error::format("the movie", msg.into())
}

/// [`Movie`] of a WebM's bytes.
pub fn read(bytes: &[u8]) -> Result<Movie> {
    let mut mkv = MatroskaFile::open(Cursor::new(bytes)).map_err(|e| why(format!("not a WebM this reads ({e})")))?;
    let video =
        mkv.tracks().iter().find(|t| t.track_type() == TrackType::Video).ok_or_else(|| why("no video track"))?;
    let number = video.track_number().get();
    let codec = video.codec_id().to_owned();
    let mut frames = Vec::new();
    let mut keyframes = Vec::new();
    let mut frame = Frame::default();
    while mkv.next_frame(&mut frame).map_err(|e| why(format!("a block that does not parse ({e})")))? {
        if frame.track == number {
            frames.push(std::mem::take(&mut frame.data));
            keyframes.push(frame.is_keyframe.unwrap_or(false));
        }
    }
    if frames.is_empty() {
        return Err(why("its video track has no frames"));
    }
    Ok(Movie { codec, frames, keyframes })
}
