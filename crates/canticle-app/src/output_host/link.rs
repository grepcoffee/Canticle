//! The control side of the pipe: a supervisor thread that starts the host, keeps it
//! fed with the newest scene, and starts it again if it dies. Nothing here ever makes
//! the UI thread wait on the host.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use super::protocol::{line, Feeds, FromHost, ToHost};

/// One running host.
pub(crate) struct HostIo {
    pub input: Box<dyn Write + Send>,
    pub output: Box<dyn Read + Send>,
    /// Ends the host if it is still running, and reaps it.
    pub kill: Box<dyn FnMut() + Send>,
}

pub(crate) type Spawn = Box<dyn FnMut() -> std::io::Result<HostIo> + Send>;
pub(crate) type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy)]
pub(crate) struct Timing {
    /// A host that has painted nothing by now cannot draw: give up on it at once. For
    /// one that has only taken windowless scenes, this counts from the first newer
    /// scene it has not acknowledged.
    pub ready: Duration,
    /// A drawing host that shows nothing newer for this long, with a newer scene
    /// waiting, is hung.
    pub ack: Duration,
    /// Give up after `max_failures` inside this long.
    pub window: Duration,
    pub max_failures: usize,
    /// How long a host may take to exit after `Quit` before it is killed.
    pub quit: Duration,
    /// How often a host is asked whether it is alive.
    pub ping: Duration,
    /// A host that leaves that unanswered this long is hung. Longer than `ack`: with
    /// nothing new to show, a wrong guess costs more than a late one.
    pub silence: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            ready: Duration::from_secs(5),
            ack: Duration::from_secs(4),
            window: Duration::from_secs(60),
            max_failures: 3,
            quit: Duration::from_secs(1),
            ping: Duration::from_secs(2),
            silence: Duration::from_secs(8),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LinkEvent {
    Closed(u64),
    /// A key was typed in an output window; the keyboard belongs to control.
    Focus,
    /// A key pressed in an output window.
    Key {
        key: egui::Key,
        modifiers: egui::Modifiers,
    },
    /// How NDI and Syphon are doing in the host.
    Feeds(Box<Feeds>),
    /// The host died or hung and a new one is being started.
    Relaunched(String),
    /// The host cannot be relied on; it will not be started again.
    Failed(String),
}

#[derive(Default)]
struct State {
    /// The newest scene line; older unsent ones are simply replaced.
    latest: Option<Arc<str>>,
    version: u64,
    quit: bool,
    /// How many times the writer has been asked to send `Ping`.
    pings: u64,
    /// The supervisor has finished: its host is gone.
    done: bool,
    /// Which host is current, so a dead one's writer thread exits.
    generation: u64,
    events: Vec<LinkEvent>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, event: LinkEvent) {
        self.lock().events.push(event);
    }
}

pub(crate) struct Link {
    shared: Arc<Shared>,
    /// How long [`Retiring::wait`] may take.
    patience: Duration,
}

/// A link that has been told to quit and may still be closing its host.
pub(crate) struct Retiring {
    shared: Arc<Shared>,
    patience: Duration,
}

impl Retiring {
    pub(crate) fn done(&self) -> bool {
        self.shared.lock().done
    }

    /// Wait until the host has exited or been killed. Only for when the app is exiting:
    /// the supervisor thread dies with the process, so a hung host would be left up.
    pub(crate) fn wait(&self) {
        let state = self.shared.lock();
        let _ = self
            .shared
            .changed
            .wait_timeout_while(state, self.patience, |s| !s.done);
    }
}

impl Link {
    pub(crate) fn start(spawn: Spawn, wake: Wake, timing: Timing) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
        });
        let supervised = shared.clone();
        let started = thread::Builder::new()
            .name("output-host-supervisor".into())
            .spawn(move || supervise(&supervised, spawn, &wake, timing));
        if let Err(error) = started {
            shared.lock().done = true;
            shared.push(LinkEvent::Failed(error.to_string()));
        }
        Link {
            shared,
            patience: timing.quit + Duration::from_secs(1),
        }
    }

    /// Hand over the current scene. Returns at once; an identical one is not resent.
    pub(crate) fn publish(&self, scene: String) {
        let mut state = self.shared.lock();
        if state.latest.as_deref() == Some(scene.as_str()) {
            return;
        }
        state.latest = Some(scene.into());
        state.version += 1;
        self.shared.changed.notify_all();
    }

    pub(crate) fn drain_events(&self) -> Vec<LinkEvent> {
        std::mem::take(&mut self.shared.lock().events)
    }

    /// Tell the host to close, without waiting for it.
    pub(crate) fn retire(self) -> Retiring {
        Retiring {
            shared: self.shared.clone(),
            patience: self.patience,
        }
    }
}

impl Drop for Link {
    /// Tell the host to close. The supervisor sends `Quit`, and kills a host that does
    /// not exit, so nothing here waits on the host.
    fn drop(&mut self) {
        self.shared.lock().quit = true;
        self.shared.changed.notify_all();
    }
}

fn write_loop(shared: &Shared, mut input: Box<dyn Write + Send>, generation: u64) {
    let mut sent = 0;
    let mut pinged = shared.lock().pings;
    loop {
        let (scene, ping, quit) = {
            let mut state = shared.lock();
            while state.version == sent
                && state.pings == pinged
                && !state.quit
                && state.generation == generation
            {
                state = shared
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if state.generation != generation {
                return;
            }
            let scene = (state.version != sent)
                .then(|| state.latest.clone())
                .flatten();
            sent = state.version;
            let ping = state.pings != pinged;
            pinged = state.pings;
            (scene, ping, state.quit)
        };
        if quit {
            let message = line(&ToHost::Quit).unwrap_or_default();
            let _ = input
                .write_all(message.as_bytes())
                .and_then(|()| input.flush());
            return;
        }
        if ping {
            let message = line(&ToHost::Ping).unwrap_or_default();
            if input
                .write_all(message.as_bytes())
                .and_then(|()| input.flush())
                .is_err()
            {
                return;
            }
        }
        if let Some(scene) = scene {
            // Its number goes first, so the host can say which scene it has shown.
            let numbered = line(&ToHost::Seq(sent)).unwrap_or_default();
            if input
                .write_all(numbered.as_bytes())
                .and_then(|()| input.write_all(scene.as_bytes()))
                .and_then(|()| input.flush())
                .is_err()
            {
                return;
            }
        }
    }
}

/// Why a host did not work out.
struct Failure {
    why: String,
    /// Starting another would not help: it never drew, or cannot read the scene.
    give_up: bool,
}

impl Failure {
    fn retry(why: impl Into<String>) -> Self {
        Failure {
            why: why.into(),
            give_up: false,
        }
    }

    fn give_up(why: impl Into<String>) -> Self {
        Failure {
            why: why.into(),
            give_up: true,
        }
    }
}

/// Run one host until its output ends, it stops answering or control says quit.
fn run_host(
    shared: &Arc<Shared>,
    host: HostIo,
    wake: &Wake,
    timing: Timing,
) -> Result<(), Failure> {
    let HostIo {
        input,
        output,
        mut kill,
    } = host;
    let generation = {
        let mut state = shared.lock();
        state.generation += 1;
        state.generation
    };
    let writer = shared.clone();
    let (tx, rx) = mpsc::channel();
    let spawned = thread::Builder::new()
        .name("output-host-writer".into())
        .spawn(move || write_loop(&writer, input, generation))
        .and_then(|_| {
            thread::Builder::new()
                .name("output-host-reader".into())
                .spawn(move || {
                    for text in BufReader::new(output).lines().map_while(Result::ok) {
                        // Anything else on stdout is a stray print, not a message.
                        if let Ok(message) = serde_json::from_str::<FromHost>(&text) {
                            if tx.send(message).is_err() {
                                break;
                            }
                        }
                    }
                })
        });
    if let Err(error) = spawned {
        kill();
        return Err(Failure::give_up(error.to_string()));
    }
    let mut started = Instant::now();
    let mut tick = started;
    // The newest scene the host has painted or taken; `None` until it has either.
    let mut shown: Option<u64> = None;
    // Whether it has ever painted. Taking a windowless scene does not prove it can.
    let mut drawn = false;
    let mut waiting_since: Option<Instant> = None;
    let mut quit_since = None;
    // When the unanswered `Ping` was sent, and when the host was last heard from.
    let mut asked: Option<Instant> = None;
    let mut heard = started;
    let result = loop {
        let message = rx.recv_timeout(Duration::from_millis(100));
        // The computer slept, or this process was stopped: the host was not late.
        if tick.elapsed() > Duration::from_secs(1) {
            started = Instant::now();
            waiting_since = None;
            asked = asked.map(|_| Instant::now());
        }
        tick = Instant::now();
        if message.is_ok() {
            asked = None;
            heard = tick;
        }
        match message {
            Ok(message @ (FromHost::Shown { seq } | FromHost::Taken { seq })) => {
                drawn |= matches!(message, FromHost::Shown { .. });
                if shown.is_none_or(|old| seq > old) {
                    shown = Some(seq);
                    waiting_since = None;
                }
            }
            Ok(FromHost::Alive) => {}
            Ok(FromHost::Unreadable) => {
                break Err(Failure::give_up("it could not read what to show"))
            }
            Ok(FromHost::Closed { id }) => {
                shared.push(LinkEvent::Closed(id));
                wake();
            }
            Ok(FromHost::Focus) => {
                shared.push(LinkEvent::Focus);
                wake();
            }
            Ok(FromHost::Key { key, modifiers }) => {
                shared.push(LinkEvent::Key { key, modifiers });
                wake();
            }
            Ok(FromHost::Feeds(feeds)) => {
                shared.push(LinkEvent::Feeds(feeds));
                wake();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break Err(if shown.is_some() {
                    Failure::retry("it stopped")
                } else {
                    Failure::give_up("it stopped before drawing")
                })
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let (quit, version) = {
            let state = shared.lock();
            (state.quit, state.version)
        };
        if quit {
            if quit_since.get_or_insert_with(Instant::now).elapsed() > timing.quit {
                break Ok(());
            }
        } else if let Some(seq) = shown {
            if version <= seq {
                waiting_since = None;
            } else {
                let waited = waiting_since.get_or_insert_with(Instant::now).elapsed();
                if drawn && waited > timing.ack {
                    break Err(Failure::retry("it stopped answering"));
                }
                // Its first window: as long, and as final, as for a new host.
                if !drawn && waited > timing.ready {
                    break Err(Failure::give_up("it did not start drawing"));
                }
            }
        } else if started.elapsed() > timing.ready {
            break Err(Failure::give_up("it did not start drawing"));
        }
        // The check above sees only a host with something new to show.
        if !quit && shown.is_some() {
            match asked {
                Some(at) if at.elapsed() > timing.silence => {
                    break Err(Failure::retry("it stopped answering"));
                }
                None if heard.elapsed() >= timing.ping => {
                    asked = Some(Instant::now());
                    shared.lock().pings += 1;
                    shared.changed.notify_all();
                }
                _ => {}
            }
        }
    };
    kill();
    shared.lock().generation += 1;
    shared.changed.notify_all();
    result
}

fn supervise(shared: &Arc<Shared>, mut spawn: Spawn, wake: &Wake, timing: Timing) {
    let mut failures: Vec<Instant> = Vec::new();
    while !shared.lock().quit {
        let result = match spawn() {
            Ok(host) => run_host(shared, host, wake, timing),
            Err(error) => Err(Failure::give_up(error.to_string())),
        };
        if shared.lock().quit {
            break;
        }
        let failure = result.err().unwrap_or_else(|| Failure::retry("it stopped"));
        failures.push(Instant::now());
        failures.retain(|at| at.elapsed() < timing.window);
        if failure.give_up || failures.len() >= timing.max_failures {
            shared.push(LinkEvent::Failed(failure.why));
            wake();
            break;
        }
        shared.push(LinkEvent::Relaunched(failure.why));
        wake();
        thread::sleep(Duration::from_millis(200));
    }
    shared.lock().done = true;
    shared.changed.notify_all();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{pipe, PipeReader, PipeWriter};

    /// The host end of one spawned fake.
    struct Fake {
        input: BufReader<PipeReader>,
        output: PipeWriter,
    }

    impl Fake {
        /// The next line that is not a heartbeat, which a slow machine may slip in.
        fn read(&mut self) -> String {
            loop {
                let text = self.read_line();
                if text != "\"Ping\"" {
                    return text;
                }
            }
        }

        fn read_line(&mut self) -> String {
            let mut text = String::new();
            self.input.read_line(&mut text).unwrap();
            text.trim_end().to_owned()
        }

        /// The next scene and its number.
        fn scene(&mut self) -> (u64, String) {
            let ToHost::Seq(seq) = serde_json::from_str(&self.read()).unwrap() else {
                panic!("a scene must be numbered");
            };
            (seq, self.read())
        }

        fn say(&mut self, message: &FromHost) {
            self.output
                .write_all(line(message).unwrap().as_bytes())
                .unwrap();
        }
    }

    fn fakes(timing: Timing) -> (Link, mpsc::Receiver<Fake>) {
        let (tx, rx) = mpsc::channel();
        let spawn: Spawn = Box::new(move || {
            let (host_in, control_out) = pipe()?;
            let (control_in, host_out) = pipe()?;
            let _ = tx.send(Fake {
                input: BufReader::new(host_in),
                output: host_out,
            });
            Ok(HostIo {
                input: Box::new(control_out),
                output: Box::new(control_in),
                kill: Box::new(|| {}),
            })
        });
        (Link::start(spawn, Arc::new(|| {}), timing), rx)
    }

    fn wait_for(link: &Link, wanted: fn(&LinkEvent) -> bool) -> LinkEvent {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if let Some(event) = link.drain_events().into_iter().find(wanted) {
                return event;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("event never arrived");
    }

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn a_relaunched_host_is_sent_the_latest_scene() {
        let (link, rx) = fakes(Timing::default());
        link.publish("first\n".into());
        let mut one = rx.recv_timeout(WAIT).unwrap();
        let (seq, text) = one.scene();
        assert_eq!(text, "first");
        one.say(&FromHost::Shown { seq });
        link.publish("second\n".into());
        assert_eq!(one.scene().1, "second");
        drop(one);
        wait_for(&link, |e| matches!(e, LinkEvent::Relaunched(_)));
        let mut two = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(two.scene().1, "second");
    }

    #[test]
    fn a_busy_host_gets_only_the_newest_scene_and_never_blocks_the_ui() {
        let (link, rx) = fakes(Timing::default());
        // Far larger than a pipe buffer, so writing it blocks until the host reads.
        let big = format!("{}\n", "a".repeat(4 << 20));
        link.publish(big.clone());
        let mut host = rx.recv_timeout(WAIT).unwrap();
        thread::sleep(Duration::from_millis(100));
        let start = Instant::now();
        link.publish("b\n".into());
        link.publish("c\n".into());
        assert!(start.elapsed() < Duration::from_millis(100));
        assert_eq!(host.scene().1.len(), big.len() - 1);
        assert_eq!(host.scene().1, "c");
    }

    #[test]
    fn closed_windows_are_reported_and_dropping_the_link_says_quit() {
        let (link, rx) = fakes(Timing::default());
        let mut host = rx.recv_timeout(WAIT).unwrap();
        host.say(&FromHost::Shown { seq: 0 });
        host.say(&FromHost::Closed { id: 9 });
        assert_eq!(
            wait_for(&link, |e| matches!(e, LinkEvent::Closed(_))),
            LinkEvent::Closed(9)
        );
        let (key, modifiers) = (egui::Key::Num5, egui::Modifiers::ALT);
        host.say(&FromHost::Key { key, modifiers });
        assert_eq!(
            wait_for(&link, |e| matches!(e, LinkEvent::Key { .. })),
            LinkEvent::Key { key, modifiers }
        );
        let reader = thread::spawn(move || host.read());
        drop(link);
        assert_eq!(reader.join().unwrap(), "\"Quit\"");
    }

    #[test]
    fn a_host_that_keeps_dying_is_given_up_on() {
        let (link, rx) = fakes(Timing::default());
        for _ in 0..3 {
            let mut host = rx.recv_timeout(WAIT).unwrap();
            host.say(&FromHost::Shown { seq: 0 });
            drop(host);
        }
        wait_for(&link, |e| matches!(e, LinkEvent::Failed(_)));
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
    }

    #[test]
    fn a_host_that_never_draws_is_given_up_on_the_first_time() {
        let (link, rx) = fakes(Timing {
            ready: Duration::from_millis(100),
            ..Timing::default()
        });
        let _held = rx.recv_timeout(WAIT).unwrap();
        wait_for(&link, |e| matches!(e, LinkEvent::Failed(_)));
        assert!(rx.recv_timeout(Duration::from_millis(400)).is_err());
    }

    #[test]
    fn a_host_that_dies_before_drawing_is_not_started_again() {
        let (link, rx) = fakes(Timing::default());
        drop(rx.recv_timeout(WAIT).unwrap());
        wait_for(&link, |e| matches!(e, LinkEvent::Failed(_)));
        assert!(rx.recv_timeout(Duration::from_millis(400)).is_err());
    }

    #[test]
    fn a_drawing_host_that_stops_showing_new_scenes_is_replaced() {
        let (link, rx) = fakes(Timing {
            ack: Duration::from_millis(200),
            ..Timing::default()
        });
        link.publish("first\n".into());
        let mut one = rx.recv_timeout(WAIT).unwrap();
        let seq = one.scene().0;
        one.say(&FromHost::Shown { seq });
        // Quiet while there is nothing newer to show.
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        link.publish("second\n".into());
        let mut two = rx.recv_timeout(WAIT).unwrap();
        assert!(link
            .drain_events()
            .iter()
            .any(|e| matches!(e, LinkEvent::Relaunched(_))));
        assert_eq!(two.scene().1, "second");
    }

    #[test]
    fn a_host_that_hangs_with_nothing_new_to_show_is_replaced() {
        let (link, rx) = fakes(Timing {
            ping: Duration::from_millis(100),
            silence: Duration::from_millis(600),
            ..Timing::default()
        });
        link.publish("first\n".into());
        let mut one = rx.recv_timeout(WAIT).unwrap();
        let seq = one.scene().0;
        one.say(&FromHost::Shown { seq });
        // A host that answers is left alone for longer than `silence`.
        for _ in 0..5 {
            assert_eq!(one.read_line(), "\"Ping\"");
            thread::sleep(Duration::from_millis(100));
            one.say(&FromHost::Alive);
        }
        assert!(link.drain_events().is_empty());
        // Then it stops answering.
        let mut two = rx.recv_timeout(WAIT).unwrap();
        assert!(link
            .drain_events()
            .iter()
            .any(|e| matches!(e, LinkEvent::Relaunched(_))));
        assert_eq!(two.scene().1, "first");
    }

    #[test]
    fn the_first_window_after_windowless_scenes_gets_the_ready_timeout() {
        let (link, rx) = fakes(Timing {
            ready: Duration::from_millis(800),
            ack: Duration::from_millis(100),
            ..Timing::default()
        });
        link.publish("syphon only\n".into());
        let mut host = rx.recv_timeout(WAIT).unwrap();
        let seq = host.scene().0;
        host.say(&FromHost::Taken { seq });
        // Quiet well past `ready` while there is nothing newer.
        assert!(rx.recv_timeout(Duration::from_millis(1000)).is_err());
        assert!(link.drain_events().is_empty());
        link.publish("window\n".into());
        // Longer than `ack`, shorter than `ready`.
        thread::sleep(Duration::from_millis(400));
        assert!(link.drain_events().is_empty());
        wait_for(&link, |e| matches!(e, LinkEvent::Failed(_)));
        assert!(rx.recv_timeout(Duration::from_millis(400)).is_err());
    }

    #[test]
    fn a_scene_the_host_cannot_read_ends_the_host_at_once() {
        let (link, rx) = fakes(Timing::default());
        let mut host = rx.recv_timeout(WAIT).unwrap();
        host.say(&FromHost::Shown { seq: 0 });
        host.say(&FromHost::Unreadable);
        wait_for(&link, |e| matches!(e, LinkEvent::Failed(_)));
        assert!(rx.recv_timeout(Duration::from_millis(400)).is_err());
    }

    #[test]
    fn dropping_a_link_to_a_hung_host_does_not_block_and_the_host_is_killed() {
        let killed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = killed.clone();
        let mut held = Vec::new();
        let spawn: Spawn = Box::new(move || {
            let (host_in, control_out) = pipe()?;
            let (control_in, host_out) = pipe()?;
            // Never read, never written, never closed.
            held.push((host_in, host_out));
            let flag = flag.clone();
            Ok(HostIo {
                input: Box::new(control_out),
                output: Box::new(control_in),
                kill: Box::new(move || flag.store(true, std::sync::atomic::Ordering::SeqCst)),
            })
        });
        let timing = Timing {
            quit: Duration::from_millis(400),
            ..Timing::default()
        };
        let link = Link::start(spawn, Arc::new(|| {}), timing);
        link.publish(format!("{}\n", "a".repeat(4 << 20)));
        thread::sleep(Duration::from_millis(100));
        let start = Instant::now();
        let retiring = link.retire();
        assert!(start.elapsed() < Duration::from_millis(50));
        assert!(!killed.load(std::sync::atomic::Ordering::SeqCst));
        retiring.wait();
        assert!(killed.load(std::sync::atomic::Ordering::SeqCst));
        assert!(retiring.done());
    }
}
