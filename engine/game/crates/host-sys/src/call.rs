use crate::Ctx;

/// What a call made with [`game_call_more`] gives back.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CallResult {
    /// x0 after the call.
    pub x0: u64,
    /// s0 (the low 32 bits of v0) after the call.
    pub s0: f32,
    /// s1 after the call.
    pub s1: f32,
}

/// Whether this build has a game function at `fn_addr`.
#[must_use]
pub fn has(fn_addr: u64) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: a lookup in the host's function table.
        unsafe { crate::ffi::game_has(fn_addr) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::has_function(fn_addr)
    }
}

/// Calls the game's function at `fn_addr` with up to 8 integer arguments; its x0, or `None` when the host
/// refused (no such function, not a guest thread, another thread's context, too many arguments).
///
/// # Safety
///
/// `ctx` must be the calling guest thread's own context (as the lifted code handed it to the hook making the call,
/// or [`current_ctx`]'s), and not borrowed elsewhere for the call's length: the host writes it and puts every
/// register back afterwards. A null `ctx`, or another thread's, is refused (`None`).
pub unsafe fn game_call(ctx: *mut Ctx, fn_addr: u64, sp: u64, args: &[u64]) -> Option<u64> {
    if args.len() > 8 {
        return None;
    }
    #[cfg(not(feature = "fake"))]
    {
        let mut ret = 0u64;
        // SAFETY: the caller's contract for ctx; args points at args.len() values, and ret is ours.
        let ran = unsafe { crate::ffi::game_call(ctx, fn_addr, sp, args.len() as i32, args.as_ptr(), &raw mut ret) };
        (ran != 0).then_some(ret)
    }
    #[cfg(feature = "fake")]
    {
        let _ = sp;
        crate::fake::call(ctx, fn_addr, args).map(|r| r.x0)
    }
}

/// [`game_call`], with x8 and the connection register as the game's own caller gives them, and s0 and s1 back.
///
/// # Safety
///
/// As [`game_call`].
pub unsafe fn game_call_more(
    ctx: *mut Ctx,
    fn_addr: u64,
    sp: u64,
    args: &[u64],
    x8: Option<u64>,
    lr: Option<u64>,
) -> Option<CallResult> {
    if args.len() > 8 {
        return None;
    }
    #[cfg(not(feature = "fake"))]
    {
        let (mut s0, mut s1, mut ret) = (0f32, 0f32, 0u64);
        let more = crate::ffi::GameCallMore {
            set_x8: i32::from(x8.is_some()),
            x8: x8.unwrap_or(0),
            set_lr: i32::from(lr.is_some()),
            lr: lr.unwrap_or(0),
            s0: &raw mut s0,
            s1: &raw mut s1,
        };
        // SAFETY: the caller's contract for ctx; every pointer is to a local that outlives the call.
        let ran = unsafe {
            crate::ffi::game_call_more(
                ctx,
                fn_addr,
                sp,
                args.len() as i32,
                args.as_ptr(),
                &raw mut ret,
                &raw const more,
            )
        };
        (ran != 0).then_some(CallResult { x0: ret, s0, s1 })
    }
    #[cfg(feature = "fake")]
    {
        let _ = (sp, x8, lr);
        crate::fake::call(ctx, fn_addr, args)
    }
}

/// Runs the game's function at `fn_addr` on `ctx` as the lifted call would: with the context's registers as they
/// are (the arguments, x8 and LR the caller set), and left as the function leaves them, nothing put back. `false`
/// when the host refused (no such function, not a guest thread, another thread's context).
///
/// # Safety
///
/// `ctx` must be the calling guest thread's own context, as the lifted code handed it to the hook making the call,
/// and not borrowed elsewhere for the call's length: the function writes it.
pub unsafe fn run_on(ctx: *mut Ctx, fn_addr: u64) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: the caller's contract for ctx.
        unsafe { crate::ffi::game_run(ctx, fn_addr) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::run(ctx, fn_addr)
    }
}

/// The stack pointer of the calling guest thread's own context, `None` on a thread that is no guest thread: where
/// code outside a hook (a frame phase's callback) puts what a call it makes reads from below the stack.
#[must_use]
pub fn own_thread_sp() -> Option<u64> {
    #[cfg(not(feature = "fake"))]
    {
        let c = current_ctx();
        if c.is_null() {
            return None;
        }
        // SAFETY: c is this thread's own context (the host's thread-local), alive while the thread is; no lifted code
        // runs on this thread while this host code does, and no other thread writes another's registers. Volatile:
        // one read of the field, no reference made.
        Some(unsafe { core::ptr::read_volatile(&raw const (*c).x[31]) })
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::own_sp()
    }
}

/// The calling guest thread's own context (`hos_ctx`: the thread's, or the fiber's it runs), null on a thread that
/// is no guest thread.
#[must_use]
pub fn current_ctx() -> *mut Ctx {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads the host's thread-local pointer.
        unsafe { crate::ffi::hos_ctx() }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::own_ctx()
    }
}

/// The function the thread's last replace-site hook stored (`hos_site_callee`).
#[must_use]
pub fn site_callee() -> u64 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads the host's thread-local.
        unsafe { crate::ffi::hos_site_callee_get() }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::site_callee()
    }
}

/// Puts the thread's `hos_site_callee` back (a handler chain does, before each handler and the site's callback).
pub fn set_site_callee(callee: u64) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: writes the host's thread-local.
    unsafe {
        crate::ffi::hos_site_callee_set(callee);
    }
    #[cfg(feature = "fake")]
    crate::fake::set_site_callee(callee);
}
