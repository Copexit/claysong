//! The questions about mods' network, asked in the builder's own window one at a time ([`Asker`]). The game picks
//! when a question may come (a `set_mods`, a grant), never how often: every id is queued, never dropped; each is
//! asked at most once a run; a "no" holds for the rest of the run; and a window the player cannot see (behind a
//! fullscreen game) holds up the later questions for [`ASK_WAIT`] at most. Then it counts as "not now", with no
//! "no" kept, and the questions go on. An answer given later in that window still counts.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long a question holds up the next one.
pub const ASK_WAIT: Duration = Duration::from_secs(120);

/// What came of asking about one id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The player allowed it (kept by the asking itself).
    Yes,
    /// The player declined: not asked again this run.
    No,
    /// Nothing to ask now (the mod does not load, or needs nothing more): it may be asked later in the run.
    Nothing,
}

type Ask = dyn Fn(&str) -> Answer + Send + Sync;

#[derive(Default)]
struct State {
    queue: VecDeque<String>,
    /// Queued or asked this run.
    asked: HashSet<String>,
    /// Declined this run.
    refused: HashSet<String>,
    /// The asking thread runs.
    running: bool,
}

/// One question at a time, each id once a run (see the module's text).
pub struct Asker {
    state: Mutex<State>,
    ask: Arc<Ask>,
    wait: Duration,
}

impl Asker {
    /// Questions asked by `ask` (which shows the window and keeps a yes), each holding up the next for `wait` at most.
    pub fn new(ask: impl Fn(&str) -> Answer + Send + Sync + 'static, wait: Duration) -> Arc<Asker> {
        Arc::new(Asker { state: Mutex::new(State::default()), ask: Arc::new(ask), wait })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `id` to be asked about, unless it was asked (or queued) this run. Never waits.
    pub fn want(self: &Arc<Self>, id: &str) {
        let mut st = self.lock();
        if st.refused.contains(id) || !st.asked.insert(id.to_owned()) {
            return;
        }
        st.queue.push_back(id.to_owned());
        if st.running {
            return;
        }
        st.running = true;
        drop(st);
        let me = Arc::clone(self);
        if std::thread::Builder::new().name("net-ask".into()).spawn(move || me.run()).is_err() {
            let mut st = self.lock();
            st.running = false;
            st.queue.clear();
            st.asked.remove(id);
        }
    }

    /// Whether the player declined `id` this run.
    #[must_use]
    pub fn refused(&self, id: &str) -> bool {
        self.lock().refused.contains(id)
    }

    fn run(self: Arc<Self>) {
        loop {
            let id = {
                let mut st = self.lock();
                match st.queue.pop_front() {
                    Some(id) => id,
                    None => {
                        st.running = false;
                        return;
                    }
                }
            };
            // (asked on a thread of its own: one the player does not answer holds up the next for `wait` alone, and its
            // answer, given later, still counts)
            let (tx, rx) = std::sync::mpsc::channel();
            let me = Arc::clone(&self);
            let asked = id.clone();
            let spawned = std::thread::Builder::new().name("net-ask-window".into()).spawn(move || {
                let a = (me.ask)(&asked);
                me.answered(&asked, a);
                let _ = tx.send(());
            });
            match spawned {
                Ok(_) => {
                    let _ = rx.recv_timeout(self.wait);
                }
                Err(_) => {
                    let a = (self.ask)(&id);
                    self.answered(&id, a);
                }
            }
        }
    }

    fn answered(&self, id: &str, a: Answer) {
        let mut st = self.lock();
        match a {
            Answer::No => {
                st.refused.insert(id.to_owned());
            }
            Answer::Nothing => {
                st.asked.remove(id);
            }
            Answer::Yes => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn until(what: &str, f: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Every id is asked (a second one wanted while the first is on screen is queued, never dropped), each once a run,
    /// and a "no" holds for the run.
    #[test]
    fn every_id_is_asked_once_and_a_no_holds() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let gate = Arc::new(Mutex::new(()));
        let held = gate.lock().unwrap();
        let (s2, g2) = (seen.clone(), gate.clone());
        let a = Asker::new(
            move |id| {
                drop(g2.lock().unwrap());
                s2.lock().unwrap().push(id.to_owned());
                if id == "b" { Answer::No } else { Answer::Yes }
            },
            ASK_WAIT,
        );
        a.want("a");
        a.want("b"); // (while a's window is open)
        a.want("a");
        drop(held);
        until("both asked", || seen.lock().unwrap().len() == 2);
        until("b's no kept", || a.refused("b"));
        for _ in 0..20 {
            a.want("b");
            a.want("a");
        }
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(*seen.lock().unwrap(), ["a", "b"], "each once a run, a no for the run");
    }

    /// A window the player does not answer (behind a fullscreen game) holds up the next question for the wait alone,
    /// and counts as no "no".
    #[test]
    fn an_unanswered_window_does_not_hold_up_the_next_question() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        let a = Asker::new(
            move |id| {
                s2.lock().unwrap().push(id.to_owned());
                if id == "hidden" {
                    std::thread::sleep(Duration::from_secs(5));
                }
                Answer::Yes
            },
            Duration::from_millis(50),
        );
        a.want("hidden");
        a.want("next");
        until("the next asked", || seen.lock().unwrap().len() == 2);
        assert!(!a.refused("hidden"), "not now, never a no");
    }

    /// Nothing to ask (the mod does not load yet): it may be asked later in the run.
    #[test]
    fn nothing_to_ask_now_may_be_asked_later() {
        let n = Arc::new(Mutex::new(0));
        let n2 = n.clone();
        let a = Asker::new(
            move |_| {
                *n2.lock().unwrap() += 1;
                Answer::Nothing
            },
            ASK_WAIT,
        );
        a.want("x");
        until("asked", || *n.lock().unwrap() == 1);
        until("let go", || !a.lock().asked.contains("x"));
        a.want("x");
        until("asked again", || *n.lock().unwrap() == 2);
    }
}
