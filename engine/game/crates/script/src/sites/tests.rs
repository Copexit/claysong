use super::*;
use game_sites::{Handler, chain};

fn code(source: &str, fields: bool) -> (SiteCode, snapshot::SnapshotId) {
    let layout = Layout::parse([("fov", "f32")]).unwrap();
    let snap = snapshot::claim(layout.words()).unwrap();
    let c = SiteCode { id: api::call::ModId::new("a/x"), source: source.into(), layout, snap: Some(snap), fields };
    (c, snap)
}

/// `rt` on camera.lens while `f` runs, its hits made with the angle `angle` (s0) and camera `camera` (x19).
fn on_lens(rt: &Arc<Sites>, f: impl FnOnce(&mut dyn FnMut(f32, u64) -> f32)) {
    // (one test's handler on the site at a time: the chains are the process's)
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let site = SiteId::by_name("camera.lens").unwrap();
    let r = Arc::clone(rt);
    let on = chain::add(
        site,
        0,
        Handler::Shared(Arc::new(move |cx: &mut SiteCx<'_, '_>| {
            r.hit(site, cx);
            cx.next()
        })),
    )
    .unwrap();
    let mut hit = |angle: f32, camera: u64| {
        let mut raw = host_sys::Ctx::zeroed();
        raw.x[19] = camera;
        raw.vreg[0] = [u64::from(angle.to_bits()), 0];
        chain::fake_hit(site, &mut raw);
        f32::from_bits(raw.vreg[0][0] as u32)
    };
    f(&mut hit);
    chain::remove(on);
}

#[test]
fn a_handler_changes_its_draft_with_the_snapshot_and_keeps_scratch() {
    host_sys::fake::reset();
    let (c, snap) = code(
        r#"import { handle } from "claysong/sites";
handle("camera.lens", (a: { angle: number }, snap: { fov: number }, scratch: { n?: number }) => {
  scratch.n = (scratch.n ?? 0) + 1;
  a.angle = a.angle * snap.fov + scratch.n;
});
"#,
        false,
    );
    let rt = Arc::new(Sites::new(&c).unwrap());
    assert_eq!(rt.sites(), [SiteId::by_name("camera.lens").unwrap()]);
    snapshot::publish(snap, vec![u64::from(2.0f32.to_bits())].into_boxed_slice());
    on_lens(&rt, |hit| {
        assert_eq!(hit(30.0, 0), 61.0, "30 x 2 + the first hit");
        assert_eq!(hit(30.0, 0), 62.0, "scratch kept between hits on a thread");
        snapshot::publish(snap, vec![u64::from(1.0f32.to_bits())].into_boxed_slice());
        assert_eq!(hit(30.0, 0), 33.0, "the new snapshot");
    });
    rt.retire();
    snapshot::release(snap);
}

#[test]
fn a_handler_that_throws_or_runs_past_its_budget_leaves_the_hit_untouched_then_is_switched_off() {
    host_sys::fake::reset();
    let (c, snap) = code(
        r#"import { handle } from "claysong/sites";
handle("camera.lens", (a: { angle: number }) => {
  a.angle = 1;
  if (a.angle > 0) throw new Error("no");
});
"#,
        false,
    );
    let rt = Arc::new(Sites::new(&c).unwrap());
    on_lens(&rt, |hit| {
        for _ in 0..OFF_AFTER {
            assert_eq!(hit(30.0, 0), 30.0, "untouched");
        }
        assert!(rt.sites.iter().all(|e| e.off.load(Ordering::Relaxed)), "off for the site");
    });
    rt.retire();
    let (c, _) = code(
        r#"import { handle } from "claysong/sites";
handle("camera.lens", (a: { angle: number }) => { a.angle = 5; for (;;) {} });
"#,
        false,
    );
    let rt = Arc::new(Sites::new(&c).unwrap());
    // (the fake clock stands still: each ask moves it on past the budget)
    host_sys::fake::set_tick(HIT_NS);
    on_lens(&rt, |hit| assert_eq!(hit(30.0, 0), 30.0, "cut off: its draft not applied"));
    host_sys::fake::set_tick(0);
    rt.retire();
    snapshot::release(snap);
}

#[test]
fn fields_are_drafted_for_a_mod_that_may_reach_them_only() {
    host_sys::fake::reset();
    host_sys::fake::map(0x9400_0000, 0x100);
    host_sys::fake::write_u32(0x9400_0010, 7);
    let src = r#"import { handle, fields } from "claysong/sites";
handle("camera.lens", (a: { camera: number }) => {
  fields!.set(a.camera + 0x10, "u32", fields!.get(a.camera + 0x10, "u32")! * 3);
});
"#;
    let (c, snap) = code(src, true);
    let rt = Arc::new(Sites::new(&c).unwrap());
    on_lens(&rt, |hit| {
        hit(1.0, 0x9400_0000);
    });
    assert_eq!(host_sys::fake::read(0x9400_0010, 4), 21u32.to_le_bytes());
    rt.retire();
    let (c, _) = code(src, false);
    let rt = Arc::new(Sites::new(&c).unwrap());
    on_lens(&rt, |hit| {
        hit(1.0, 0x9400_0000);
    });
    assert_eq!(host_sys::fake::read(0x9400_0010, 4), 21u32.to_le_bytes(), "no fields: it threw, nothing written");
    rt.retire();
    snapshot::release(snap);
}

#[test]
fn the_code_is_checked_when_it_is_read() {
    let (c, snap) = code("import { x } from \"./other\";\nx();\n", false);
    assert!(Sites::new(&c).unwrap_err().contains("imports only"));
    let (c, _) = code("export const a = 1;\n", false);
    assert!(Sites::new(&c).unwrap_err().contains("exports nothing"));
    let (c, _) = code("import { handle } from \"claysong/sites\";\nhandle(\"no.such\", () => {});\n", false);
    assert!(Sites::new(&c).unwrap_err().contains("no hook site"));
    let (c, _) = code("const a = 1;\n", false);
    assert!(Sites::new(&c).unwrap_err().contains("handles no site"));
    snapshot::release(snap);
}
