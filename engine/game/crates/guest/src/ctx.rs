//! A guest thread's registers, and calls into the game.

use core::marker::PhantomData;
use core::ptr::NonNull;

use host_sys::Ctx;

/// A function of the game, by its guest address in this build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GameFn(pub u64);

impl GameFn {
    /// Whether this build has a function there (another game build may not).
    #[must_use]
    pub fn exists(self) -> bool {
        host_sys::call::has(self.0)
    }
}

/// Why a call into the game was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// More than 8 integer arguments: the call convention passes only 8 in registers.
    #[error("a game call takes at most 8 arguments, not {0}")]
    TooManyArguments(usize),
    /// The host refused: no such function in this build, not a guest thread, or another thread's context.
    #[error("the game's function at {0:#x} was not called (no such function, or not a guest thread)")]
    Refused(u64),
    /// A call on the calling thread's own context from a thread that is no guest thread (a host thread, a worker):
    /// only a guest thread runs the game's code.
    #[error("the game's function at {0:#x} was not called: this thread is no guest thread")]
    NotGuestThread(u64),
}

impl CallError {
    /// A stable number for the error.
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            CallError::TooManyArguments(_) => 1,
            CallError::Refused(_) => 2,
            CallError::NotGuestThread(_) => 3,
        }
    }
}

/// What a call adds to its arguments: the stack pointer it runs with, and x8 and LR as the game's own caller gives
/// them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CallOpts {
    /// The stack pointer the function runs with (the host aligns it down to 16); 0 for the context's own.
    pub sp: u64,
    /// x8, AAPCS64's indirect result address (where the callee writes a returned record); `None`: x8 as the context
    /// has it.
    pub x8: Option<u64>,
    /// The return address the callee sees; `None`: 0, as for a call from the host.
    pub lr: Option<u64>,
}

/// The registers of the guest thread a hook runs on, borrowed for the length of the hook's call.
///
/// A hook site's callback is handed the thread's context by the lifted code; it may read and write the registers
/// its site's table entry names. This wraps it so that reads and writes are by register number, and a vector
/// register's float is written as the A64 instruction would (the rest of the register zeroed).
///
/// It holds a pointer, not a `&mut Ctx`: the host sets the context's `poll` from another thread while the hook runs,
/// so the context is never this thread's alone. The registers are (the lifted code on this thread is paused in the
/// call), and they are reached field by field.
pub struct GuestCtx<'a> {
    raw: NonNull<Ctx>,
    _borrow: PhantomData<&'a mut Ctx>,
}

impl<'a> GuestCtx<'a> {
    /// Wraps a context the caller owns (a test's, or the stand-in host's).
    #[must_use]
    pub fn new(raw: &'a mut Ctx) -> Self {
        Self { raw: NonNull::from(raw), _borrow: PhantomData }
    }

    /// Wraps the context the lifted code handed a hook, `None` for null.
    ///
    /// # Safety
    ///
    /// `c` must be null or the context the lifted code passed to the `extern "C"` function now running on this
    /// thread, whose registers nothing else reads or writes until that function returns (another thread may set its
    /// `poll`, an atomic); the borrow must not outlive it.
    #[must_use]
    pub unsafe fn from_raw(c: *mut Ctx) -> Option<Self> {
        NonNull::new(c).map(|raw| Self { raw, _borrow: PhantomData })
    }

    /// The raw context, for the host's functions that take it (a call into the game).
    #[must_use]
    pub fn as_raw(&mut self) -> *mut Ctx {
        self.raw.as_ptr()
    }

    /// The X registers (X0 to X30, SP), the field alone.
    fn xs(&self) -> &[u64; 32] {
        // SAFETY: new's or from_raw's contract: the context is valid for 'a and its registers this thread's; a
        // reference to this field covers none of `poll`.
        unsafe { &(*self.raw.as_ptr()).x }
    }

    fn xs_mut(&mut self) -> &mut [u64; 32] {
        // SAFETY: as xs; `&mut self` makes this the only reference to the field.
        unsafe { &mut (*self.raw.as_ptr()).x }
    }

    /// The vector registers, the field alone.
    fn vs(&self) -> &[[u64; 2]; 32] {
        // SAFETY: as xs.
        unsafe { &(*self.raw.as_ptr()).vreg }
    }

    fn vs_mut(&mut self) -> &mut [[u64; 2]; 32] {
        // SAFETY: as xs_mut.
        unsafe { &mut (*self.raw.as_ptr()).vreg }
    }

    /// The whole context, shared: `poll` is an atomic, so another thread's store beside a shared reference is sound.
    fn shared(&self) -> &Ctx {
        // SAFETY: as xs; nothing writes the registers while this borrow of self lives.
        unsafe { self.raw.as_ref() }
    }

    /// X register `n` (0 to 30; 31 is SP).
    ///
    /// # Panics
    ///
    /// When `n` is above 31: a register number is a constant of the caller's.
    #[must_use]
    pub fn x(&self, n: usize) -> u64 {
        self.xs()[n]
    }

    /// Sets X register `n`.
    ///
    /// # Panics
    ///
    /// When `n` is above 31.
    pub fn set_x(&mut self, n: usize, v: u64) {
        self.xs_mut()[n] = v;
    }

    /// W register `n`: the low 32 bits of X register `n`.
    #[must_use]
    pub fn w(&self, n: usize) -> u32 {
        self.xs()[n] as u32
    }

    /// Sets W register `n` (the upper 32 bits of X register `n` zeroed, as a W write does).
    pub fn set_w(&mut self, n: usize, v: u32) {
        self.xs_mut()[n] = u64::from(v);
    }

    /// The stack pointer.
    #[must_use]
    pub fn sp(&self) -> u64 {
        self.xs()[31]
    }

    /// The hero register (X30).
    #[must_use]
    pub fn lr(&self) -> u64 {
        self.xs()[30]
    }

    /// The low 64 bits of vector register `n`.
    #[must_use]
    pub fn vreg_u64(&self, n: usize) -> u64 {
        self.vs()[n][0]
    }

    /// The float in the low 32 bits of vector register `n` (`s<n>`).
    #[must_use]
    pub fn vreg_f32(&self, n: usize) -> f32 {
        f32::from_bits(self.vs()[n][0] as u32)
    }

    /// The double in the low 64 bits of vector register `n` (`d<n>`).
    #[must_use]
    pub fn vreg_f64(&self, n: usize) -> f64 {
        f64::from_bits(self.vs()[n][0])
    }

    /// Vector register `n` whole: its low and high 64 bits.
    #[must_use]
    pub fn vreg(&self, n: usize) -> [u64; 2] {
        self.vs()[n]
    }

    /// Sets vector register `n` whole.
    pub fn set_vreg(&mut self, n: usize, v: [u64; 2]) {
        self.vs_mut()[n] = v;
    }

    /// The Z flag (the last compare found equal).
    #[must_use]
    pub fn z(&self) -> bool {
        self.shared().z != 0
    }

    /// `addend + a * b` rounded once, single precision, each a float's bits, exactly as the lifted code computes it
    /// under this thread's FPCR: for a hook that replaces an `fmul` or `fmadd`.
    #[must_use]
    pub fn fpe_fma32(&self, a: u32, b: u32, addend: u32) -> u32 {
        host_sys::fpe::fma32(self.shared(), a, b, addend)
    }

    /// `a / b`, single precision, as [`fpe_fma32`](Self::fpe_fma32): for a hook that replaces an `fdiv`.
    #[must_use]
    pub fn fpe_div32(&self, a: u32, b: u32) -> u32 {
        host_sys::fpe::div32(self.shared(), a, b)
    }

    /// Sets `s<n>`: the float's bits in the low 32 bits, the rest of the register zeroed, as an A64 scalar write.
    pub fn set_vreg_f32(&mut self, n: usize, v: f32) {
        self.vs_mut()[n] = [u64::from(v.to_bits()), 0];
    }

    /// Sets `d<n>`, the rest of the register zeroed.
    pub fn set_vreg_f64(&mut self, n: usize, v: f64) {
        self.vs_mut()[n] = [v.to_bits(), 0];
    }

    /// Sets the low 64 bits of vector register `n`, the rest zeroed.
    pub fn set_vreg_u64(&mut self, n: usize, v: u64) {
        self.vs_mut()[n] = [v, 0];
    }

    /// Calls the game's function on this thread, with up to 8 integer arguments: its x0.
    ///
    /// The host saves and puts back every register of this context around the call, and takes a virtual core back
    /// for it when the thread gave its own up (see `game.h`). A hook that holds a host lock the game's threads also
    /// take must not call.
    pub fn call(&mut self, f: GameFn, args: &[u64]) -> Result<u64, CallError> {
        if args.len() > 8 {
            return Err(CallError::TooManyArguments(args.len()));
        }
        let raw = self.as_raw();
        // SAFETY: raw is the context this hook was given (from_raw's contract, or a context the caller owns, which the
        // host refuses as another thread's), and self's borrow keeps everything else off it for the call.
        unsafe { host_sys::call::game_call(raw, f.0, 0, args) }.ok_or(CallError::Refused(f.0))
    }

    /// [`call`](Self::call) with what `opts` adds: x0, s0 and s1 after the call. Every register of this context is put
    /// back afterwards, as for `call`.
    pub fn call_with(
        &mut self,
        f: GameFn,
        opts: CallOpts,
        args: &[u64],
    ) -> Result<host_sys::call::CallResult, CallError> {
        if args.len() > 8 {
            return Err(CallError::TooManyArguments(args.len()));
        }
        let raw = self.as_raw();
        // SAFETY: as in call.
        unsafe { host_sys::call::game_call_more(raw, f.0, opts.sp, args, opts.x8, opts.lr) }
            .ok_or(CallError::Refused(f.0))
    }

    /// Runs the game's function on this context as the lifted call it stands in for would: with the registers as they
    /// are now (the arguments, x8 and LR the hook set, or the site gave), and left as the function leaves them: nothing
    /// is put back. For a replace site's callback that makes the call the lift made there (its `bl` or `blr`).
    pub fn run(&mut self, f: GameFn) -> Result<(), CallError> {
        let raw = self.as_raw();
        // SAFETY: raw is the context this hook was given (from_raw's contract, or one the caller owns, which the host
        // refuses as another thread's), and self's borrow keeps everything else off it for the call.
        if unsafe { host_sys::call::run_on(raw, f.0) } { Ok(()) } else { Err(CallError::Refused(f.0)) }
    }
}

/// Calls the game's function on the calling guest thread with its own context (`hos_ctx`: the thread's, or the fiber's
/// it runs): for code that runs on a guest thread outside a hook (a frame phase's callback on the main thread). The host
/// calls the game only with the calling thread's own context (`game_call` refuses a null one); on a thread that is no
/// guest thread this refuses with [`CallError::NotGuestThread`].
///
/// Not for a hook's code: a hook has its context as a [`GuestCtx`] (the one the lifted code handed it, which is this
/// same context) and calls with [`GuestCtx::call`].
pub fn call_own_thread(f: GameFn, args: &[u64]) -> Result<u64, CallError> {
    call_own_thread_with(f, CallOpts::default(), args).map(|r| r.x0)
}

/// [`call_own_thread`] with what `opts` adds: x0, s0 and s1 after the call.
pub fn call_own_thread_with(f: GameFn, opts: CallOpts, args: &[u64]) -> Result<host_sys::call::CallResult, CallError> {
    if args.len() > 8 {
        return Err(CallError::TooManyArguments(args.len()));
    }
    let own = host_sys::call::current_ctx();
    if own.is_null() {
        return Err(CallError::NotGuestThread(f.0));
    }
    // SAFETY: own is the calling guest thread's own context (hos_ctx), alive while the thread is; no lifted code runs on
    // this thread while this host code does, no other thread writes another's registers, and this function is not
    // called from inside a hook (whose GuestCtx would borrow the same context): its contract above.
    unsafe { host_sys::call::game_call_more(own, f.0, opts.sp, args, opts.x8, opts.lr) }.ok_or(CallError::Refused(f.0))
}

/// The calling guest thread's own stack pointer, `None` on a thread that is no guest thread: for code outside a hook
/// that puts what a call reads below the stack (with [`CallOpts::sp`] under it).
#[must_use]
pub fn own_thread_sp() -> Option<u64> {
    host_sys::call::own_thread_sp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_float_write_zeroes_the_rest_of_the_register() {
        let mut raw = Ctx::zeroed();
        raw.vreg[0] = [u64::MAX, u64::MAX];
        let mut c = GuestCtx::new(&mut raw);
        c.set_vreg_f32(0, 1.5);
        assert_eq!(c.vreg_f32(0), 1.5);
        assert_eq!(raw.vreg[0], [u64::from(1.5f32.to_bits()), 0]);
    }

    #[test]
    fn a_w_write_zeroes_the_upper_half() {
        let mut raw = Ctx::zeroed();
        raw.x[3] = u64::MAX;
        let mut c = GuestCtx::new(&mut raw);
        c.set_w(3, 5);
        assert_eq!(c.x(3), 5);
    }

    #[test]
    fn a_call_reaches_the_fake_game() {
        host_sys::fake::reset();
        host_sys::fake::add_function(0x8010_0000, |args| host_sys::call::CallResult {
            x0: args[0] + args[1],
            ..Default::default()
        });
        let mut raw = Ctx::zeroed();
        let mut c = GuestCtx::new(&mut raw);
        assert_eq!(c.call(GameFn(0x8010_0000), &[2, 3]), Ok(5));
        assert_eq!(c.call(GameFn(0x8010_0004), &[]), Err(CallError::Refused(0x8010_0004)));
        assert_eq!(c.call(GameFn(0x8010_0000), &[0; 9]), Err(CallError::TooManyArguments(9)));
    }

    #[test]
    fn a_call_with_options_hands_back_the_floats() {
        host_sys::fake::reset();
        host_sys::fake::add_function(0x8010_0000, |args| host_sys::call::CallResult { x0: args[0], s0: 1.5, s1: -2.0 });
        let mut raw = Ctx::zeroed();
        let mut c = GuestCtx::new(&mut raw);
        let r = c.call_with(GameFn(0x8010_0000), CallOpts { x8: Some(0x9000_0000), ..CallOpts::default() }, &[7]);
        assert_eq!(r, Ok(host_sys::call::CallResult { x0: 7, s0: 1.5, s1: -2.0 }));
    }

    #[test]
    fn an_own_thread_call_needs_a_guest_thread_and_its_own_context() {
        host_sys::fake::reset();
        host_sys::fake::add_function(0x8010_0000, |args| host_sys::call::CallResult {
            x0: args[0] + 1,
            ..Default::default()
        });
        assert_eq!(
            call_own_thread(GameFn(0x8010_0000), &[1]),
            Err(CallError::NotGuestThread(0x8010_0000)),
            "no guest thread"
        );
        assert_eq!(CallError::NotGuestThread(0).code(), 3);
        host_sys::fake::set_own_sp(Some(0x7000));
        assert_eq!(call_own_thread(GameFn(0x8010_0000), &[1]), Ok(2));
        assert_eq!(
            call_own_thread_with(GameFn(0x8010_0004), CallOpts::default(), &[]),
            Err(CallError::Refused(0x8010_0004)),
            "no such function"
        );
        assert_eq!(call_own_thread(GameFn(0x8010_0000), &[0; 9]), Err(CallError::TooManyArguments(9)));
    }

    #[test]
    fn a_run_leaves_the_registers_as_the_function_left_them() {
        host_sys::fake::reset();
        host_sys::fake::add_function(0x8010_0000, |args| host_sys::call::CallResult {
            x0: args[0] * args[1],
            ..Default::default()
        });
        let mut raw = Ctx::zeroed();
        raw.x[0] = 6;
        raw.x[1] = 7;
        raw.x[19] = 0x55;
        let mut c = GuestCtx::new(&mut raw);
        assert_eq!(c.run(GameFn(0x8010_0000)), Ok(()));
        assert_eq!((c.x(0), c.x(1), c.x(19)), (42, 7, 0x55));
        assert_eq!(c.run(GameFn(0x8010_0008)), Err(CallError::Refused(0x8010_0008)));
    }

    #[test]
    fn the_flag_and_whole_vector_registers_read_as_set() {
        let mut raw = Ctx::zeroed();
        raw.z = 1;
        let mut c = GuestCtx::new(&mut raw);
        assert!(c.z());
        c.set_vreg(3, [1, 2]);
        assert_eq!(c.vreg(3), [1, 2]);
    }

    #[test]
    fn exact_float_helpers_compute() {
        let mut raw = Ctx::zeroed();
        let c = GuestCtx::new(&mut raw);
        assert_eq!(f32::from_bits(c.fpe_fma32(2f32.to_bits(), 3f32.to_bits(), 1f32.to_bits())), 7.0);
        assert_eq!(f32::from_bits(c.fpe_div32(3f32.to_bits(), 2f32.to_bits())), 1.5);
    }

    #[test]
    fn the_own_threads_stack_pointer_is_the_hosts() {
        host_sys::fake::reset();
        assert_eq!(own_thread_sp(), None);
        host_sys::fake::set_own_sp(Some(0x7000));
        assert_eq!(own_thread_sp(), Some(0x7000));
    }
}
