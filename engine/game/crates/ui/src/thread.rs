//! The UI thread: [`crate::core::Core`] on a thread of its own (`lsmod-ui`), ticked per present.
//!
//! The presenting thread calls [`UiThread::present`] each present: it hands over that present's input and the
//! target's size and wakes the thread, and takes the newest frame the thread finished (so the UI is at most one
//! present behind its input, and the present never waits for a layout). With nothing changed the thread finishes no
//! new frame and the present gets the last one again, marked `same`: an idle tree costs a wake-up and a compare.
//! The main thread's batches come by [`UiThread::send`]; the events go back by [`UiThread::take_events`].

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;

use crate::core::{Core, Msg};
use crate::draw::Frame;
use crate::events::Event;
use crate::input::{Input, Output};

#[derive(Default)]
struct Shared {
    msgs: Vec<Msg>,
    input: Option<(Input, u32, u32)>,
    /// The newest finished frame, not yet taken.
    done: Option<Frame>,
    events: Vec<Event>,
    out: Output,
    stop: bool,
    dropped: u64,
}

/// The UI thread's handle.
pub struct UiThread {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    join: Option<JoinHandle<()>>,
    /// The frame the presenting thread holds (the renderer's until the next present).
    held: Option<Frame>,
}

impl std::fmt::Debug for UiThread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiThread").finish_non_exhaustive()
    }
}

fn lock(m: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl UiThread {
    /// The thread started, with an empty UI. `prepare` runs on it first (the host's below-normal priority).
    pub fn spawn(prepare: impl FnOnce() + Send + 'static) -> std::io::Result<Self> {
        let shared = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
        let s2 = Arc::clone(&shared);
        let join = std::thread::Builder::new().name("lsmod-ui".into()).spawn(move || {
            prepare();
            run(&s2);
        })?;
        Ok(Self { shared, join: Some(join), held: None })
    }

    /// A message of the main thread's, applied at the thread's next tick.
    pub fn send(&self, m: Msg) {
        let (mx, cv) = &*self.shared;
        lock(mx).msgs.push(m);
        cv.notify_one();
    }

    /// One present: its input handed over, and the newest frame (the last one again, `same`, when none is new;
    /// `None` before the first). The frame is the caller's until its next call.
    ///
    /// What a frame changed of the textures (fresh pages and images, dirty rects, drops) is handed over until the
    /// renderer says it took it (`input.taken`, the frame's serial): the held frame keeps it, and a newer frame that
    /// replaces it carries it forward. A new frame's serial is always above the last one's, so `taken` names one frame.
    pub fn present(&mut self, input: Input, width: u32, height: u32) -> (Option<&Frame>, Output) {
        self.present_with(Vec::new(), input, width, height)
    }

    /// [`Self::present`], with this present's own messages (the engine's screens made from its input: the menu's
    /// frame) handed over with its input at once, so the thread never applies them with an older present's input (the
    /// menu's frame gone while its page is still hosted: the page drawn alone, without its card and banner).
    pub fn present_with(&mut self, msgs: Vec<Msg>, input: Input, width: u32, height: u32) -> (Option<&Frame>, Output) {
        let taken = input.taken;
        let (mx, cv) = &*self.shared;
        let (fresh, out) = {
            let mut g = lock(mx);
            hand_in(&mut g, msgs, input, width, height);
            let mut out = g.out.clone();
            out.copy = g.out.copy.take(); // (a copy asked for once)
            (g.done.take(), out)
        };
        cv.notify_one();
        hand_over(&mut self.held, fresh, taken);
        (self.held.as_ref(), out)
    }

    /// The events posted since the last call, and how many were dropped in all.
    pub fn take_events(&self) -> (Vec<Event>, u64) {
        let (mx, _) = &*self.shared;
        let mut g = lock(mx);
        (std::mem::take(&mut g.events), g.dropped)
    }
}

impl Drop for UiThread {
    fn drop(&mut self) {
        {
            let (mx, cv) = &*self.shared;
            lock(mx).stop = true;
            cv.notify_one();
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// A present's messages and input given to the thread, under one lock: a present the thread has not taken yet keeps
/// its presses and moves in this one, not dropped.
fn hand_in(g: &mut Shared, msgs: Vec<Msg>, input: Input, width: u32, height: u32) {
    g.msgs.extend(msgs);
    let mut input = input;
    if let Some((earlier, _, _)) = g.input.take() {
        input.absorb(earlier);
    }
    g.input = Some((input, width, height));
}

/// What the thread ticks next: the messages so far and the newest input, taken together.
fn take_work(g: &mut Shared) -> (Vec<Msg>, Option<(Input, u32, u32)>) {
    (std::mem::take(&mut g.msgs), g.input.take())
}

fn run(shared: &Arc<(Mutex<Shared>, Condvar)>) {
    let mut core = Core::new();
    let (mx, cv) = &**shared;
    loop {
        let (msgs, input) = {
            let mut g = lock(mx);
            while !g.stop && g.msgs.is_empty() && g.input.is_none() {
                g = cv.wait(g).unwrap_or_else(PoisonError::into_inner);
            }
            if g.stop {
                return;
            }
            take_work(&mut g)
        };
        for m in msgs {
            core.apply(m);
        }
        let Some((input, w, h)) = input else { continue };
        let frame = core.tick(&input, w, h);
        let events = core.take_events();
        let mut g = lock(mx);
        if let Some(f) = frame {
            // (a frame not taken yet is replaced: what it said changed of the textures is carried into the new one)
            if let Some(old) = g.done.take() {
                g.done = Some(merge(old, f, &|id| core.atlas().page_pixels(id).map(<[u8]>::to_vec)));
            } else {
                g.done = Some(f);
            }
        }
        if g.events.len() + events.len() > crate::caps::EVENTS {
            let room = crate::caps::EVENTS.saturating_sub(g.events.len());
            g.dropped += u64::try_from(events.len().saturating_sub(room)).unwrap_or(0);
            g.events.extend(events.into_iter().take(room));
        } else {
            g.events.extend(events);
        }
        g.dropped += std::mem::take(&mut core.dropped);
        let mut out = core.output();
        if out.copy.is_none() {
            out.copy = g.out.copy.take(); // (one not taken yet by a present is kept)
        }
        g.out = out;
    }
}

/// The frame held for the renderer after a present: `fresh` (the thread's newest, if any) carrying what `held` changed
/// of the textures unless the renderer `taken` it, or `held` again, its changes told no more once taken.
fn hand_over(held: &mut Option<Frame>, fresh: Option<Frame>, taken: Option<u64>) {
    let took = |h: &Frame| taken == Some(h.serial);
    match fresh {
        Some(mut f) => {
            if let Some(h) = held.as_ref() {
                f.serial = f.serial.max(h.serial.saturating_add(1));
            }
            *held = Some(match held.take() {
                Some(old) if !took(&old) => carry(old, f),
                _ => f,
            });
        }
        None => {
            if let Some(h) = held
                && took(h)
            {
                h.same = true;
                // (what changed of the textures was taken: told no more)
                for p in &mut h.pages {
                    p.dirty = [0; 4];
                    p.pixels = Vec::new();
                    p.fresh = false;
                    p.whole = None;
                }
                for i in &mut h.images {
                    i.fresh = None;
                }
                h.dropped_pages.clear();
                h.dropped_images.clear();
            }
        }
    }
}

/// `new` over `old`, a frame the renderer was handed but never took: [`merge`], the whole pages from `new`'s own copies.
fn carry(old: Frame, new: Frame) -> Frame {
    let wholes: Vec<(u32, std::sync::Arc<[u8]>)> =
        new.pages.iter().filter_map(|p| Some((p.id, p.whole.clone()?))).collect();
    merge(old, new, &|id| wholes.iter().find(|(i, _)| *i == id).map(|(_, w)| w.to_vec()))
}

/// `new` over `old`, a frame the renderer never took: `old`'s texture changes kept (a page's dirty rects merged, its
/// pixels taken whole from `new` when both changed it; images still fresh; drops of both).
fn merge(old: Frame, mut new: Frame, whole: &dyn Fn(u32) -> Option<Vec<u8>>) -> Frame {
    for p in &mut new.pages {
        let Some(o) = old.pages.iter().find(|o| o.id == p.id) else { continue };
        if o.dirty[2] == 0 {
            continue;
        }
        p.fresh |= o.fresh;
        if p.dirty[2] == 0 {
            p.dirty = o.dirty;
            p.pixels.clone_from(&o.pixels);
        } else {
            // (both changed it)
            let x0 = o.dirty[0].min(p.dirty[0]);
            let y0 = o.dirty[1].min(p.dirty[1]);
            let x1 = (o.dirty[0] + o.dirty[2]).max(p.dirty[0] + p.dirty[2]);
            let y1 = (o.dirty[1] + o.dirty[3]).max(p.dirty[1] + p.dirty[3]);
            if [x0, y0, x1 - x0, y1 - y0] != p.dirty
                && let Some(px) = whole(p.id)
            {
                // (the union's texels are not at hand: the page sent whole, as new, which every renderer takes)
                p.fresh = true;
                p.dirty = [0, 0, p.width, p.height];
                p.pixels = px;
            }
        }
    }
    for i in &mut new.images {
        if i.fresh.is_none()
            && let Some(o) = old.images.iter().find(|o| o.id == i.id)
        {
            i.fresh.clone_from(&o.fresh);
        }
    }
    let mut dp = old.dropped_pages;
    dp.extend(new.dropped_pages);
    new.dropped_pages = dp;
    let mut di = old.dropped_images;
    di.extend(new.dropped_images);
    new.dropped_images = di;
    new
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Shared, hand_in, hand_over, take_work};
    use crate::draw::{Frame, ImageInfo, PageInfo};

    fn page(id: u32, fresh: bool, dirty: [u32; 4], fill: u8) -> PageInfo {
        let whole: Arc<[u8]> = vec![fill; 16].into();
        let n = (dirty[2] * dirty[3]) as usize;
        PageInfo {
            id,
            format: 0,
            width: 4,
            height: 4,
            dirty,
            pixels: if fresh { whole.to_vec() } else { vec![fill; n] },
            fresh,
            whole: (!fresh && n > 0).then_some(whole),
        }
    }
    fn image(id: u32, fresh: bool) -> ImageInfo {
        ImageInfo { id, width: 1, height: 1, fresh: fresh.then(|| Arc::from(&[1u8, 2, 3, 4][..])) }
    }
    fn frame(serial: u64, pages: Vec<PageInfo>, images: Vec<ImageInfo>) -> Frame {
        Frame { serial, pages, images, ..Frame::default() }
    }
    fn fresh_ids(f: &Frame) -> (Vec<u32>, Vec<u32>) {
        (
            f.pages.iter().filter(|p| p.fresh).map(|p| p.id).collect(),
            f.images.iter().filter(|i| i.fresh.is_some()).map(|i| i.id).collect(),
        )
    }

    /// Several presents with no draw between them: every page and image made since is handed over until taken, then
    /// never again.
    #[test]
    fn texture_changes_are_kept_until_taken() {
        let mut held = None;
        hand_over(&mut held, Some(frame(1, vec![page(1, true, [0, 0, 4, 4], 7)], vec![image(10, true)])), None);
        // (presents with nothing new and nothing taken: the changes stay)
        hand_over(&mut held, None, None);
        hand_over(&mut held, None, None);
        let f = held.as_ref().expect("a frame");
        assert_eq!(fresh_ids(f), (vec![1], vec![10]));
        assert!(!f.same);
        // (a newer frame, still untaken: page 1 and image 10 carried into it with its own page 2 and image 11)
        let mut p1 = page(1, false, [0, 0, 0, 0], 7);
        p1.pixels.clear();
        hand_over(
            &mut held,
            Some(frame(1, vec![p1, page(2, true, [0, 0, 4, 4], 8)], vec![image(10, false), image(11, true)])),
            None,
        );
        let f = held.as_ref().expect("a frame");
        assert_eq!(f.serial, 2, "a new frame's serial is above the last one's");
        assert_eq!(fresh_ids(f), (vec![1, 2], vec![10, 11]));
        assert_eq!(f.pages[0].pixels, vec![7; 16], "page 1 whole, as it was made");
        // (the renderer takes serial 2: its changes are told no more)
        hand_over(&mut held, None, Some(2));
        let f = held.as_ref().expect("a frame");
        assert!(f.same);
        assert_eq!(fresh_ids(f), (vec![], vec![]));
        assert!(f.pages.iter().all(|p| p.dirty[2] == 0 && p.pixels.is_empty()));
        // (a newer frame after the take: only its own change, none twice)
        hand_over(&mut held, Some(frame(3, vec![page(3, true, [0, 0, 4, 4], 9)], vec![image(10, false)])), Some(2));
        assert_eq!(fresh_ids(held.as_ref().expect("a frame")), (vec![3], vec![]));
    }

    /// A page dirtied in two untaken frames, the rects apart: sent whole from the newer frame's texels.
    #[test]
    fn two_untaken_dirty_rects_send_the_page_whole() {
        let mut held = None;
        hand_over(&mut held, Some(frame(1, vec![page(1, false, [0, 0, 1, 1], 5)], vec![])), None);
        hand_over(&mut held, Some(frame(2, vec![page(1, false, [3, 3, 1, 1], 6)], vec![])), None);
        let p = &held.as_ref().expect("a frame").pages[0];
        assert!(p.fresh);
        assert_eq!(p.dirty, [0, 0, 4, 4]);
        assert_eq!(p.pixels, vec![6; 16]);
    }

    /// A present the UI's thread did not take yet keeps its presses in the next (l8: a headless run's scripted Tab, one
    /// present's nav, was overwritten by the next present's empty one while the thread was behind).
    #[test]
    fn a_present_not_taken_keeps_its_presses_in_the_next() {
        use crate::input::{Input, nav as navb};
        let mut later =
            Input { nav: 0, pointer: [5.0, 6.0], keys: vec![2], text: "b".into(), dt: 0.5, ..Input::default() };
        let earlier = Input {
            nav: navb::TAB_NEXT,
            pressed: 1,
            keys: vec![1],
            text: "a".into(),
            wheel: [0.0, 1.0],
            dt: 0.25,
            pointer: [1.0, 1.0],
            ..Input::default()
        };
        later.absorb(earlier);
        assert_eq!(later.nav, navb::TAB_NEXT);
        assert_eq!(later.pressed, 1);
        assert_eq!((later.keys.as_slice(), later.text.as_str()), (&[1u16, 2][..], "ab"), "in their order");
        assert_eq!((later.wheel, later.dt, later.pointer), ([0.0, 1.0], 0.75, [5.0, 6.0]), "the pointer the newest");
    }

    /// The menu closed while the thread is behind: the frame's Gone, sent with the present that closes it, is applied
    /// with that present's input (no page hosted), never with the earlier one that still hosts the page (which drew the
    /// page alone, without its card, banner and help).
    #[test]
    fn a_presents_messages_go_with_its_own_input() {
        use crate::core::{Host, Msg};
        use crate::input::Input;
        let hosting = Input {
            host: Some(Host { surface: 1, mod_id: "system/menu".into(), ..Host::default() }),
            ..Input::default()
        };
        let mut g = Shared::default();
        // (a present still hosting, not taken yet by the thread)
        hand_in(&mut g, Vec::new(), hosting, 1920, 1080);
        // (the next closes the menu: its frame gone with it)
        hand_in(&mut g, vec![Msg::Gone(7)], Input::default(), 1920, 1080);
        let (msgs, input) = take_work(&mut g);
        assert!(matches!(msgs[..], [Msg::Gone(7)]));
        assert!(input.is_some_and(|i| i.0.host.is_none()), "the Gone with the input that hosts no page");
        assert!(take_work(&mut g).1.is_none() && g.msgs.is_empty(), "taken together, once");
    }
}
