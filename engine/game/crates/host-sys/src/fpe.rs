use crate::Ctx;

/// `addend + a * b` rounded once (FPMulAdd; NaNs in the order addend, a, b), each a float's bits. A multiply is this
/// with a zero addend of the product's sign.
#[must_use]
pub fn fma32(ctx: &Ctx, a: u32, b: u32, addend: u32) -> u32 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: the helper reads the context's FPCR and nothing else of it (A64_NOESC, no write); ctx is borrowed
        // for the call.
        let r = unsafe {
            crate::ffi::recomp_fpe_fma32(core::ptr::from_ref(ctx).cast_mut(), a.into(), b.into(), addend.into())
        };
        r as u32
    }
    #[cfg(feature = "fake")]
    {
        // (the host's fused multiply-add: Arm's NaNs and flush-to-zero are not modelled in tests)
        let _ = ctx;
        f32::from_bits(a).mul_add(f32::from_bits(b), f32::from_bits(addend)).to_bits()
    }
}

/// `a / b`, each a float's bits, as [`fma32`].
#[must_use]
pub fn div32(ctx: &Ctx, a: u32, b: u32) -> u32 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: as in fma32.
        let r = unsafe { crate::ffi::recomp_fpe_div32(core::ptr::from_ref(ctx).cast_mut(), a.into(), b.into()) };
        r as u32
    }
    #[cfg(feature = "fake")]
    {
        let _ = ctx;
        (f32::from_bits(a) / f32::from_bits(b)).to_bits()
    }
}
