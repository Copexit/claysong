//! Shadows' fit in the site runtime, the first measured case (docs/dev/reference/hooks.md#the-site-runtime): the
//! TypeScript port (`tests/sites.ts`) run through the site runtime on the same written hits as the native fit
//! (`hooks::SteadyFit`), for parity, and timed against it (`cargo test -p sysmod-shadows --release --test site_runtime
//! -- --ignored --nocapture`, through the queue). Game-free: the guest memory is the fake game's.

use std::sync::{Arc, Mutex};

use api::script::{SiteCode, SiteRuntime};
use game_sites::snapshot::{self, Layout};
use game_sites::{Handler, SiteCx, SiteId, chain};
use host_sys::fake;
use script::sites::Sites;
use sysmod_shadows::hooks::{FitMode, SteadyFit};
use sysmod_shadows::layout;

const NATIVE: u64 = 0x9000_0000;
const SCRIPT: u64 = 0x9100_0000;
const SIZE: u32 = 3072;

fn put(c: u64, off: u64, v: &[f32]) {
    for (i, x) in v.iter().enumerate() {
        fake::write_u32(c + off + 4 * i as u64, x.to_bits());
    }
}

fn get(c: u64, off: u64, n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let b = fake::read(c + off + 4 * i as u64, 4);
            f32::from_le_bytes([b[0], b[1], b[2], b[3]])
        })
        .collect()
}

/// Cascade 0 at `c` as the game leaves it for hit `k`: the sun turning slowly, the view walking and turning.
fn frame(c: u64, k: u32) {
    let t = f64::from(k) * 0.01;
    let (sx, sy) = ((0.6 + 0.001 * t).cos(), (0.6 + 0.001 * t).sin());
    put(c, layout::CASCADE_BASIS, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    put(c, layout::CASCADE_BASIS + 0x20, &[sx as f32, -sy as f32, 0.0, 0.0]);
    put(c, layout::CASCADE_NEAR.offset(), &[0.1]);
    put(c, layout::CASCADE_FAR.offset(), &[10.0]);
    put(c, layout::CASCADE_P00.offset(), &[1.0]);
    put(c, layout::CASCADE_P11.offset(), &[1.7]);
    let (yc, ys) = (t.cos() as f32, t.sin() as f32);
    put(c, layout::CASCADE_VIEW, &[yc, 0.0, ys, 0.3 * t as f32, 0.0, 1.0, 0.0, 1.5, -ys, 0.0, yc, -0.2 * t as f32]);
}

fn bounds(k: u32) -> [f32; 4] {
    let w = (k % 7) as f32 * 0.1;
    [-3.0 - w, 2.0 + w, -1.0, 1.5 + w]
}

struct Ts {
    rt: Arc<Sites>,
    snap: snapshot::SnapshotId,
    on: Vec<game_sites::HandlerHandle>,
    basis: SiteId,
    fit_box: SiteId,
}

fn ts() -> Ts {
    let layout = Layout::parse([("size", "u32")]).unwrap();
    let snap = snapshot::claim(1).unwrap();
    snapshot::publish(snap, vec![u64::from(SIZE)].into_boxed_slice());
    let code = SiteCode {
        id: api::call::ModId::new("system/shadows"),
        source: include_str!("sites.ts").into(),
        layout,
        snap: Some(snap),
        fields: true,
    };
    let rt = Arc::new(Sites::new(&code).expect("tests/sites.ts reads"));
    let basis = SiteId::by_name("shadow.fitBasis").unwrap();
    let fit_box = SiteId::by_name("shadow.fitBox").unwrap();
    let mut on = Vec::new();
    for s in [basis, fit_box] {
        let r = Arc::clone(&rt);
        let h = Handler::Shared(Arc::new(move |cx: &mut SiteCx<'_, '_>| {
            r.hit(s, cx);
            cx.next()
        }));
        on.push(chain::add(s, 0, h).unwrap());
    }
    Ts { rt, snap, on, basis, fit_box }
}

impl Drop for Ts {
    fn drop(&mut self) {
        for h in self.on.drain(..) {
            chain::remove(h);
        }
        self.rt.retire();
        snapshot::release(self.snap);
    }
}

/// One fit through the site runtime: the basis hit, then the box's: the box after.
fn ts_fit(t: &Ts, b: [f32; 4]) -> [f32; 4] {
    let mut raw = host_sys::Ctx::zeroed();
    raw.x[19] = SCRIPT;
    chain::fake_hit(t.basis, &mut raw);
    let mut raw = host_sys::Ctx::zeroed();
    raw.x[layout::FIT_BOX_REG] = SCRIPT;
    for (r, v) in layout::FIT_BOX_VREGS.into_iter().zip(b) {
        raw.vreg[r] = [u64::from(v.to_bits()), 0];
    }
    chain::fake_hit(t.fit_box, &mut raw);
    layout::FIT_BOX_VREGS.map(|r| f32::from_bits(raw.vreg[r][0] as u32))
}

fn native_fit(f: &Mutex<SteadyFit>, b: [f32; 4]) -> [f32; 4] {
    let mut f = f.lock().unwrap();
    let _ = f.basis(NATIVE, SIZE, FitMode::Highest);
    let mut b = b;
    let _ = f.fit_box(NATIVE, SIZE, FitMode::Highest, &mut b);
    b
}

fn setup() {
    fake::reset();
    fake::map(NATIVE, 0x400);
    fake::map(SCRIPT, 0x400);
}

#[test]
fn the_script_fit_writes_what_the_native_fit_writes() {
    setup();
    let t = ts();
    let native = Mutex::new(SteadyFit::new());
    let mut squared = 0;
    for k in 0..300 {
        frame(NATIVE, k);
        frame(SCRIPT, k);
        let n = native_fit(&native, bounds(k));
        let s = ts_fit(&t, bounds(k));
        assert_eq!(n, s, "the box at hit {k}");
        squared += usize::from(n != bounds(k));
        assert_eq!(
            get(NATIVE, layout::CASCADE_BASIS, 8),
            get(SCRIPT, layout::CASCADE_BASIS, 8),
            "the basis at hit {k}"
        );
    }
    assert_eq!(squared, 300, "every fit made the steady square");
}

#[test]
#[ignore = "a timing, run on its own: cargo test -p sysmod-shadows --release --test site_runtime -- --ignored --nocapture"]
fn site_runtime_cost_of_the_fit() {
    const FITS: u32 = 20_000;
    setup();
    let t = ts();
    let native = Mutex::new(SteadyFit::new());
    let time = |what: &str, f: &mut dyn FnMut(u32)| {
        for k in 0..FITS / 10 {
            f(k);
        }
        let start = std::time::Instant::now();
        for k in 0..FITS {
            f(k);
        }
        let ns = start.elapsed().as_nanos() as f64 / f64::from(FITS);
        println!("site_runtime: shadows' fit (basis and box), {what}: {ns:.0} ns a fit");
        ns
    };
    let n = time("native", &mut |k| {
        frame(NATIVE, k);
        std::hint::black_box(native_fit(&native, bounds(k)));
    });
    let s = time("site runtime (TypeScript)", &mut |k| {
        frame(SCRIPT, k);
        std::hint::black_box(ts_fit(&t, bounds(k)));
    });
    println!("site_runtime: shadows' fit: the site runtime costs {:.1}x the native fit", s / n);
}
