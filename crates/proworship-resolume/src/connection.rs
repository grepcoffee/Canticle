use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::{Client, ClipTextOutcome, Command, Connection, LinkState, ResolumeConfig, Status};

const ONLINE_INTERVAL: Duration = Duration::from_secs(1);
const OFFLINE_INTERVAL: Duration = Duration::from_secs(2);
const THUMBNAIL_INTERVAL: Duration = Duration::from_millis(125);
const MAX_THUMBNAILS: usize = 128;
/// Undrained Text Block outcomes kept; older ones are stale by then anyway.
const MAX_CLIP_TEXT_OUTCOMES: usize = 16;

impl Connection {
    /// `repaint` is called whenever `status` changes so the UI can redraw.
    pub fn start(config: ResolumeConfig, repaint: Box<dyn Fn() + Send + Sync>) -> Self {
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
            let _ = sender.send(command);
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

fn run_worker(
    client: Client,
    commands: mpsc::Receiver<Command>,
    shared_status: &Mutex<Status>,
    clip_text_outcomes: &Mutex<Vec<ClipTextOutcome>>,
    stop: &AtomicBool,
    repaint: &dyn Fn(),
) {
    let mut status = Status::default();
    let mut poll_at = Instant::now();
    let mut thumbnail_at = None;
    let mut attempted_thumbnails = HashSet::new();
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
            if poll(&client, &mut status) {
                publish(&status);
            }
            let now = Instant::now();
            if matches!(status.state, LinkState::Online { .. }) {
                poll_at = now + ONLINE_INTERVAL;
                thumbnail_at = Some(now);
            } else {
                poll_at = now + OFFLINE_INTERVAL;
                thumbnail_at = None;
            }
            continue;
        }
        let next_task = thumbnail_at.map_or(poll_at, |time| poll_at.min(time));
        match commands.recv_timeout(next_task.saturating_duration_since(Instant::now())) {
            Ok(command) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if command == Command::Refresh {
                    poll_at = Instant::now();
                } else {
                    let error = client
                        .run(&command, status.composition.as_ref())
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

fn poll(client: &Client, status: &mut Status) -> bool {
    let product = match &status.state {
        LinkState::Online { product } => Ok(product.clone()),
        _ => client.product(),
    };
    match product.and_then(|product| Ok((product, client.composition()?))) {
        Ok((product, composition)) => {
            let state = LinkState::Online { product };
            let changed =
                status.state != state || status.composition.as_ref() != Some(&composition);
            status.state = state;
            status.composition = Some(composition);
            changed
        }
        Err(error) => {
            // Keep the last composition so stable IDs can still be mapped to OSC positions.
            let state = LinkState::Offline(format!("{error:#}"));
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
