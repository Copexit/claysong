/// What the decoder made of a texture's level 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoded {
    /// RGBA8, its values as stored.
    Done(Vec<u8>),
    /// A format it does not take (float, signed, 16-bit).
    NotTaken,
    /// Data shorter than the level, or a size it refuses.
    Bad,
    /// No decoder yet: the renderer may still load (ask again later).
    Later,
    /// No decoder, and there will be none.
    Never,
}

/// Level 0 of a texture (its BRTI's format, `width` x `height`, its blocks' height as log2 of GOBs, its data)
/// made RGBA8. The stand-in host has no renderer: [`Decoded::Never`].
#[must_use]
pub fn decode(format: u32, width: u32, height: u32, gobs: u32, data: &[u8]) -> Decoded {
    #[cfg(not(feature = "fake"))]
    {
        let Some(n) = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)) else {
            return Decoded::Bad;
        };
        if width > 16384 || height > 16384 {
            return Decoded::Bad;
        }
        let mut rgba = vec![0u8; n];
        // SAFETY: data and rgba are live buffers of the sizes given (rgba width * height * 4 bytes, as the
        // decoder writes).
        let r = unsafe {
            crate::ffi::hos_texture_decode(
                format,
                width,
                height,
                gobs,
                data.as_ptr().cast(),
                data.len() as u64,
                rgba.as_mut_ptr(),
            )
        };
        match r {
            1 => Decoded::Done(rgba),
            0 => Decoded::NotTaken,
            -2 => Decoded::Later,
            -3 => Decoded::Never,
            _ => Decoded::Bad,
        }
    }
    #[cfg(feature = "fake")]
    {
        let _ = (format, width, height, gobs, data);
        Decoded::Never
    }
}
