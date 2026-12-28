//! The control side of the pipe: a supervisor thread that starts the host, keeps it
//! fed with the newest scene, and starts it again if it dies. Nothing here ever makes
//! the UI thread wait on the host.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::protocol::{line, FromHost, ToHost};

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
    /// A host that has not said `Ready` by now counts as failed.
    pub ready: Duration,
    /// Give up after `max_failures` inside this long.
    pub window: Duration,
    pub max_failures: usize,
    /// How long a host may take to exit after `Quit` before it is killed.
    pub quit: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            ready: Duration::from_secs(15),
            window: Duration::from_secs(60),
            max_failures: 3,
            quit: Duration::from_secs(2),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LinkEvent {
    Closed(u64),
    /// The host died and a new one is being started.
    Relaunched,
    /// The host keeps failing; it will not be started again.
    Failed(String),
}

#[derive(Default)]
struct State {
    /// The newest scene line; older unsent ones are simply replaced.
    latest: Option<Arc<str>>,
    version: u64,
    quit: bool,
    quit_written: bool,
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
            shared.push(LinkEvent::Failed(error.to_string()));
        }
        Link { shared }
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
}

impl Drop for Link {
    /// Tell the host to close. Waits (briefly) until that is in the pipe, because the
    /// app may exit next and end of input alone would leave the windows up.
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.quit = true;
        self.shared.changed.notify_all();
        let _ = self
            .shared
            .changed
            .wait_timeout_while(state, Duration::from_millis(500), |s| !s.quit_written);
    }
}

fn write_loop(shared: &Shared, mut input: Box<dyn Write + Send>, generation: u64) {
    let mut sent = 0;
    loop {
        let (scene, quit) = {
            let mut state = shared.lock();
            while state.version == sent && !state.quit && state.generation == generation {
                state = shared
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if state.generation != generation {
                return;
            }
            sent = state.version;
            (state.latest.clone(), state.quit)
        };
        if quit {
            let message = line(&ToHost::Quit).unwrap_or_default();
            let _ = input
                .write_all(message.as_bytes())
                .and_then(|()| input.flush());
            shared.lock().quit_written = true;
            shared.changed.notify_all();
            return;
        }
        if let Some(scene) = scene {
            if input
                .write_all(scene.as_bytes())
                .and_then(|()| input.flush())
                .is_err()
            {
                return;
            }
        }
    }
}

/// Run one host until its output ends. `Err` says why it did not work out.
fn run_host(shared: &Arc<Shared>, host: HostIo, wake: &Wake, timing: Timing) -> Result<(), String> {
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
        return Err(error.to_string());
    }
    let started = Instant::now();
    let mut ready = false;
    let mut quit_since = None;
    let result = loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(FromHost::Ready) => ready = true,
            Ok(FromHost::Closed { id }) => {
                shared.push(LinkEvent::Closed(id));
                wake();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break Err("it stopped".to_owned()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if shared.lock().quit {
            if quit_since.get_or_insert_with(Instant::now).elapsed() > timing.quit {
                break Ok(());
            }
        } else if !ready && started.elapsed() > timing.ready {
            break Err("it did not start drawing".to_owned());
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
            Err(error) => Err(error.to_string()),
        };
        if shared.lock().quit {
            break;
        }
        let why = result.err().unwrap_or_else(|| "it stopped".to_owned());
        failures.push(Instant::now());
        failures.retain(|at| at.elapsed() < timing.window);
        if failures.len() >= timing.max_failures {
            shared.push(LinkEvent::Failed(why));
            wake();
            break;
        }
        shared.push(LinkEvent::Relaunched);
        wake();
        thread::sleep(Duration::from_millis(200));
    }
    // No host is left to tell to quit, so dropping the link must not wait for one.
    shared.lock().quit_written = true;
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
        fn read(&mut self) -> String {
            let mut text = String::new();
            self.input.read_line(&mut text).unwrap();
            text.trim_end().to_owned()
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
        assert_eq!(one.read(), "first");
        link.publish("second\n".into());
        assert_eq!(one.read(), "second");
        drop(one);
        wait_for(&link, |e| *e == LinkEvent::Relaunched);
        let mut two = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(two.read(), "second");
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
        assert_eq!(host.read().len(), big.len() - 1);
        assert_eq!(host.read(), "c");
    }

    #[test]
    fn closed_windows_are_reported_and_dropping_the_link_says_quit() {
        let (link, rx) = fakes(Timing::default());
        let mut host = rx.recv_timeout(WAIT).unwrap();
        host.say(&FromHost::Ready);
        host.say(&FromHost::Closed { id: 9 });
        assert_eq!(
            wait_for(&link, |e| matches!(e, LinkEvent::Closed(_))),
            LinkEvent::Closed(9)
        );
        let reader = thread::spawn(move || host.read());
        drop(link);
        assert_eq!(reader.join().unwrap(), "\"Quit\"");
    }

    #[test]
    fn a_host_that_keeps_dying_is_given_up_on() {
        let (link, rx) = fakes(Timing::default());
        for _ in 0..3 {
            drop(rx.recv_timeout(WAIT).unwrap());
        }
        wait_for(&link, |e| matches!(e, LinkEvent::Failed(_)));
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        let start = Instant::now();
        drop(link);
        assert!(start.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn a_host_that_never_draws_is_given_up_on() {
        let (link, rx) = fakes(Timing {
            ready: Duration::from_millis(100),
            ..Timing::default()
        });
        let _held: Vec<_> = (0..3).map(|_| rx.recv_timeout(WAIT).unwrap()).collect();
        wait_for(&link, |e| matches!(e, LinkEvent::Failed(_)));
    }
}
