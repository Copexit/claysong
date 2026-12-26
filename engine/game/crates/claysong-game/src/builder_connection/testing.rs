//! The tests' fake builder: the other end of the channel (Linux, a SOCK_SEQPACKET pair as the builder's; Windows,
//! two pipes).

use std::fs::File;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{GAME_OPS, Connection, frame};

/// The ends `start` takes in a test, in place of the host's (none: no channel).
pub(crate) static ENDS: std::sync::Mutex<Option<(i64, i64)>> = std::sync::Mutex::new(None);

/// A fake builder on the other end: it reads the game's messages and writes what the test says.
pub(crate) struct FakeBuilder {
    pub(crate) from_game: frame::MessageReader<File>,
    pub(crate) to_game: File,
}

impl FakeBuilder {
    /// The next message the game sent, as JSON.
    pub(crate) fn next(&mut self) -> Value {
        let msg = self.from_game.next_message().expect("a message from the game").expect("not the end");
        serde_json::from_slice(&msg).expect("JSON")
    }

    pub(crate) fn say(&mut self, v: &Value) {
        frame::write_message(&mut self.to_game, frame::BUILDER_JSON | frame::REPLY, v.to_string().as_bytes())
            .expect("to the game");
    }
}

/// Two ends of a channel: the game's (read, write) and the builder's (read, write).
pub(crate) fn pair() -> ((File, File), (File, File)) {
    #[cfg(unix)]
    {
        use std::os::fd::{FromRawFd as _, OwnedFd};
        let mut sv = [-1; 2];
        // SAFETY: a plain call writing two new descriptors into `sv`, each owned once below.
        #[allow(unsafe_code)]
        let (g, b) = unsafe {
            assert_eq!(
                libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, sv.as_mut_ptr()),
                0
            );
            (File::from(OwnedFd::from_raw_fd(sv[0])), File::from(OwnedFd::from_raw_fd(sv[1])))
        };
        ((g.try_clone().unwrap(), g), (b.try_clone().unwrap(), b))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::OwnedHandle;
        let file = |h: OwnedHandle| File::from(h);
        let (game_rd, builder_wr) = std::io::pipe().unwrap();
        let (builder_rd, game_wr) = std::io::pipe().unwrap();
        ((file(game_rd.into()), file(game_wr.into())), (file(builder_rd.into()), file(builder_wr.into())))
    }
}

/// A connection to a fake builder that answered `hello` with `ops`.
pub(crate) fn linked(ops: &[&str]) -> (Connection, FakeBuilder) {
    let ((game_rd, game_wr), (builder_rd, builder_wr)) = pair();
    let mut b = FakeBuilder { from_game: frame::MessageReader::new(builder_rd, false), to_game: builder_wr };
    let ops: Vec<String> = ops.iter().map(|s| (*s).to_owned()).collect();
    let builder = std::thread::spawn(move || {
        let hello = b.next();
        assert_eq!(hello, json!({"id": 1, "op": "hello", "v": 2, "stamp": ""}), "the fake host has no stamp");
        // (an event before the answer is skipped)
        b.say(&json!({"event": "profile_changed"}));
        b.say(&json!({"id": 1, "ok": true, "result": {"v": 2, "builder": "test", "ops": ops, "start": {}}}));
        b
    });
    let connection = Connection::connect(game_rd, game_wr).expect("hello answered");
    (connection, builder.join().unwrap())
}

/// Waits (five seconds at most) for `f` to give something.
pub(crate) fn wait<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(t) = f() {
            return t;
        }
        assert!(Instant::now() < until, "nothing came");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Every op a builder with the mod tooling names in its `hello`.
pub(crate) fn all_ops() -> Vec<&'static str> {
    let mut v = vec!["hello", "profile"];
    v.extend(GAME_OPS);
    v
}
