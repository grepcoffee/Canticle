use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::{Client, ClipTextOutcome, Command, Connection, LinkState, ResolumeConfig, Status};

/// Poll pacing. Crate-visible so tests can shorten the reconnect grace period.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timing {
    pub(crate) online: Duration,
    pub(crate) offline: Duration,
    /// Retry pace while [`LinkState::Reconnecting`].
    pub(crate) reconnect: Duration,
    /// How long a connection that went quiet stays [`LinkState::Reconnecting`] (keeping
    /// its composition, retrying quickly) before it is reported offline.
    pub(crate) reconnect_grace: Duration,
    /// A cue ([`Command::is_cue`]) still queued after this long is dropped, not sent:
    /// a clip fired seconds late, when Arena comes back, is worse than one that didn't.
    pub(crate) stale_cue: Duration,
}

impl Timing {
    fn for_config(config: &ResolumeConfig) -> Self {
        Timing {
            online: Duration::from_secs(1),
            offline: Duration::from_secs(2),
            reconnect: Duration::from_millis(750),
            // Arena on another computer can take a while to come back after a Wi-Fi
            // drop or a restart; on this Mac a quiet Arena has usually quit.
            reconnect_grace: if config.remote {
                Duration::from_secs(20)
            } else {
                Duration::from_secs(6)
            },
            stale_cue: STALE_CUE,
        }
    }
}
/// See [`Timing::stale_cue`].
const STALE_CUE: Duration = Duration::from_millis(1500);
/// Reported when a cue is dropped rather than sent late.
pub(crate) const DROPPED_CUE: &str = "Dropped cue: Arena unreachable";
const THUMBNAIL_INTERVAL: Duration = Duration::from_millis(125);
const MAX_THUMBNAILS: usize = 128;
/// Undrained Text Block outcomes kept; older ones are stale by then anyway.
const MAX_CLIP_TEXT_OUTCOMES: usize = 16;

impl Connection {
    /// `repaint` is called whenever `status` changes so the UI can redraw.
    pub fn start(config: ResolumeConfig, repaint: Box<dyn Fn() + Send + Sync>) -> Self {
        let timing = Timing::for_config(&config);
        Self::start_with(config, timing, repaint)
    }

    pub(crate) fn start_with(
        config: ResolumeConfig,
        timing: Timing,
        repaint: Box<dyn Fn() + Send + Sync>,
    ) -> Self {
        let status = Arc::new(Mutex::new(Status::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let worker_status = Arc::clone(&status);
        let worker_stop = Arc::clone(&stop);
        let clip_text_outcomes = Arc::new(Mutex::new(Vec::new()));
        let worker_outcomes = Arc::clone(&clip_text_outcomes);
        let repaint: Arc<dyn Fn() + Send + Sync> = Arc::from(repaint);
        let worker_repaint = Arc::clone(&repaint);
        let worker = thread::Builder::new()
            .name("resolume".into())
            .spawn(move || {
                run_worker(
                    Client::new(config),
                    timing,
                    receiver,
                    &worker_status,
                    &worker_outcomes,
                    &worker_stop,
                    &*worker_repaint,
                );
            });
        let worker = match worker {
            Ok(worker) => Some(worker),
            Err(error) => {
                status.lock().expect("new Arena status mutex").state =
                    LinkState::Offline(format!("Unable to start Arena worker: {error}"));
                repaint();
                None
            }
        };
        Self {
            status,
            commands: worker.as_ref().map(|_| sender),
            clip_text_outcomes,
            stop,
            worker,
        }
    }

    pub fn send(&self, command: Command) {
        if let Some(sender) = &self.commands {
            let _ = sender.send(Queued {
                command,
                at: Instant::now(),
            });
        }
    }

    /// What Arena made of each [`Command::SetClipText`] since the last call, oldest
    /// first. Cheap enough to call every frame.
    pub fn take_clip_text_outcomes(&self) -> Vec<ClipTextOutcome> {
        self.clip_text_outcomes
            .lock()
            .map(|mut outcomes| std::mem::take(&mut *outcomes))
            .unwrap_or_default()
    }

    /// True while Arena answers, without copying the composition and thumbnails.
    pub fn is_online(&self) -> bool {
        self.status
            .lock()
            .is_ok_and(|status| matches!(status.state, LinkState::Online { .. }))
    }

    pub fn status(&self) -> Status {
        self.status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default()
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.commands.take();
        if let Some(worker) = self.worker.take() {
            if worker.thread().id() != thread::current().id() {
                let _ = worker.join();
            }
        }
    }
}

/// A command and when it was queued, so the worker can drop cues that waited too long.
pub(crate) struct Queued {
    pub(crate) command: Command,
    pub(crate) at: Instant,
}

/// Latest wins: a [`Command::SetParameter`] replaces every earlier one for the same
/// parameter still waiting in `queue`, so a slider dragged while Arena is slow to answer
/// sends its newest value once instead of replaying the whole drag.
pub(crate) fn coalesce(queue: &mut VecDeque<Queued>) {
    let mut seen = HashSet::new();
    let mut keep = vec![true; queue.len()];
    for (index, queued) in queue.iter().enumerate().rev() {
        if let Command::SetParameter(id, _) = queued.command {
            keep[index] = seen.insert(id);
        }
    }
    let mut keep = keep.into_iter();
    queue.retain(|_| keep.next().unwrap_or(true));
}

fn run_worker(
    client: Client,
    timing: Timing,
    commands: mpsc::Receiver<Queued>,
    shared_status: &Mutex<Status>,
    clip_text_outcomes: &Mutex<Vec<ClipTextOutcome>>,
    stop: &AtomicBool,
    repaint: &dyn Fn(),
) {
    let mut status = Status::default();
    let mut poll_at = Instant::now();
    let mut thumbnail_at = None;
    let mut attempted_thumbnails = HashSet::new();
    let mut last_answer: Option<Instant> = None;
    let mut backlog: VecDeque<Queued> = VecDeque::new();
    let publish = |status: &Status| {
        if let Ok(mut shared) = shared_status.lock() {
            *shared = status.clone();
        }
        if !stop.load(Ordering::Relaxed) {
            repaint();
        }
    };

    while !stop.load(Ordering::Relaxed) {
        if Instant::now() >= poll_at {
            if poll(
                &client,
                &mut status,
                &mut last_answer,
                timing.reconnect_grace,
            ) {
                publish(&status);
            }
            let now = Instant::now();
            match status.state {
                LinkState::Online { .. } => {
                    poll_at = now + timing.online;
                    thumbnail_at = Some(now);
                }
                LinkState::Reconnecting(_) => {
                    poll_at = now + timing.reconnect;
                    thumbnail_at = None;
                }
                _ => {
                    poll_at = now + timing.offline;
                    thumbnail_at = None;
                }
            }
            continue;
        }
        let next_task = thumbnail_at.map_or(poll_at, |time| poll_at.min(time));
        let received = match backlog.pop_front() {
            Some(queued) => Ok(queued),
            None => commands.recv_timeout(next_task.saturating_duration_since(Instant::now())),
        };
        let received = received.map(|first| {
            // Take in everything else already waiting, and let newer parameter moves
            // replace older ones before anything is sent.
            backlog.push_front(first);
            while let Ok(more) = commands.try_recv() {
                backlog.push_back(more);
            }
            coalesce(&mut backlog);
            backlog
                .pop_front()
                .expect("backlog holds the received command")
        });
        match received {
            Ok(Queued { command, at }) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if command == Command::Refresh {
                    poll_at = Instant::now();
                } else {
                    let error = run_command(&client, &command, at, &status, timing)
                        .err()
                        .map(|error| format!("{error:#}"));
                    if let Command::SetClipText(clip, text) = &command {
                        if let Ok(mut outcomes) = clip_text_outcomes.lock() {
                            if outcomes.len() >= MAX_CLIP_TEXT_OUTCOMES {
                                outcomes.remove(0);
                            }
                            outcomes.push(ClipTextOutcome {
                                clip: *clip,
                                text: text.clone(),
                                error: error.clone(),
                            });
                        }
                    }
                    if status.last_error != error {
                        status.last_error = error;
                        publish(&status);
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if stop.load(Ordering::Relaxed) || Instant::now() >= poll_at {
                    continue;
                }
                thumbnail_at = None;
                if let Some(id) = next_thumbnail(&status, &attempted_thumbnails) {
                    attempted_thumbnails.insert(id);
                    if let Ok(thumbnail) = client.thumbnail(id) {
                        status.thumbnails.insert(id, Arc::new(thumbnail));
                        publish(&status);
                    }
                    thumbnail_at = Some(Instant::now() + THUMBNAIL_INTERVAL);
                }
            }
        }
    }
}

/// Run one queued command, unless it is a cue that is no longer worth sending.
///
/// Remote Arena that isn't answering gets OSC straight away instead of a REST attempt
/// that could block the queue for seconds; cues that need REST fail at once. On this
/// Mac REST fails instantly anyway, so the REST-then-OSC fallback is kept there.
pub(crate) fn run_command(
    client: &Client,
    command: &Command,
    queued_at: Instant,
    status: &Status,
    timing: Timing,
) -> anyhow::Result<()> {
    if command.is_cue() && queued_at.elapsed() > timing.stale_cue {
        anyhow::bail!(DROPPED_CUE);
    }
    let online = matches!(status.state, LinkState::Online { .. });
    if matches!(command, Command::SetParameter(..)) && !online {
        // A slider value for an Arena that isn't answering: nothing to replay later.
        anyhow::bail!("Arena is not connected");
    }
    if client.config.remote && !online && command.is_cue() {
        return client
            .run_osc_only(command, status.composition.as_ref())
            .map_err(|error| anyhow::anyhow!("{DROPPED_CUE} ({error:#})"));
    }
    // A look recall is many requests: it stops once it is as old as a stale cue.
    let deadline = command.is_cue().then(|| queued_at + timing.stale_cue);
    client.run_before(command, status.composition.as_ref(), deadline)
}

fn poll(
    client: &Client,
    status: &mut Status,
    last_answer: &mut Option<Instant>,
    grace: Duration,
) -> bool {
    let product = match &status.state {
        LinkState::Online { product } => Ok(product.clone()),
        _ => client.product(),
    };
    match product.and_then(|product| Ok((product, client.composition()?))) {
        Ok((product, composition)) => {
            *last_answer = Some(Instant::now());
            let state = LinkState::Online { product };
            let changed =
                status.state != state || status.composition.as_ref() != Some(&composition);
            status.state = state;
            status.composition = Some(composition);
            changed
        }
        Err(error) => {
            // Keep the last composition so stable IDs can still be mapped to OSC positions.
            let reason = format!("{error:#}");
            let state = if last_answer.is_some_and(|at| at.elapsed() < grace) {
                LinkState::Reconnecting(reason)
            } else {
                LinkState::Offline(reason)
            };
            let changed = status.state != state;
            status.state = state;
            changed
        }
    }
}

fn next_thumbnail(status: &Status, attempted: &HashSet<i64>) -> Option<i64> {
    if attempted.len() >= MAX_THUMBNAILS {
        return None;
    }
    status
        .composition
        .as_ref()?
        .layers
        .iter()
        .flat_map(|layer| &layer.clips)
        .find(|clip| clip.has_media && clip.id > 0 && !attempted.contains(&clip.id))
        .map(|clip| clip.id)
}
