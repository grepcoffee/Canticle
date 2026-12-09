use crate::{
    decoder::{Emission, Pipeline},
    SttEvent,
};
use anyhow::{ensure, Context, Result};
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    Device, FromSample, Host, SampleFormat, SizedSample, Stream, StreamConfig,
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const INPUT_BATCH: usize = 4096;
const CAPTURE_BUFFER_SECONDS: usize = 4;

fn name(device: &Device) -> Option<String> {
    Some(device.description().ok()?.name().to_owned())
}

/// Names of audio input devices, with the system default first.
pub fn input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let mut names: Vec<_> = host
        .default_input_device()
        .as_ref()
        .and_then(name)
        .into_iter()
        .collect();
    if let Ok(devices) = host.input_devices() {
        for name in devices.filter_map(|device| name(&device)) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

fn select_device(host: &Host, selected: Option<&str>) -> Result<Device> {
    let default = host.default_input_device();
    match selected.filter(|name| !name.is_empty()) {
        None => default.context("No default microphone input is available"),
        Some(selected) => {
            if let Some(device) = default.filter(|device| name(device).as_deref() == Some(selected))
            {
                return Ok(device);
            }
            host.input_devices()
                .context("Listing microphone inputs")?
                .find(|device| name(device).as_deref() == Some(selected))
                .with_context(|| format!("Microphone input \"{selected}\" is unavailable"))
        }
    }
}

#[derive(Default)]
struct Control {
    stop: AtomicBool,
    level: AtomicU32,
}

/// A running microphone transcription. Capture and inference are owned by a worker thread.
pub struct Listener {
    events: Receiver<SttEvent>,
    worker: JoinHandle<()>,
    control: Arc<Control>,
}

impl Listener {
    /// Start listening on `device` (None = default input). `language` e.g. "en".
    /// Waits for model and microphone initialization before returning.
    pub fn start(
        model_dir: &Path,
        device: Option<&str>,
        language: Option<&str>,
    ) -> Result<Listener> {
        let dir = model_dir.to_owned();
        let device = device.map(str::to_owned);
        let language = language.map(str::to_owned);
        let control = Arc::new(Control::default());
        let worker_control = Arc::clone(&control);
        let (ready_tx, ready) = mpsc::sync_channel(1);
        let (events_tx, events) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("nemotron-microphone".to_owned())
            .spawn(move || {
                let capture = Capture::new(
                    &dir,
                    device.as_deref(),
                    language.as_deref(),
                    &worker_control,
                    &events_tx,
                );
                match capture {
                    Ok(capture) => {
                        if ready_tx.send(Ok(())).is_ok() {
                            if let Err(error) = capture.run(&worker_control, &events_tx) {
                                worker_control.stop.store(true, Ordering::Relaxed);
                                let _ = events_tx.send(SttEvent::Error(format!("{error:#}")));
                            }
                        }
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                    }
                }
                worker_control.level.store(0, Ordering::Relaxed);
            })?;
        ready
            .recv()
            .context("Nemotron microphone worker exited during startup")??;
        Ok(Self {
            events,
            worker,
            control,
        })
    }

    /// Events since the last poll. Never blocks.
    pub fn poll(&self) -> Vec<SttEvent> {
        let mut events = Vec::new();
        loop {
            match self.events.try_recv() {
                Ok(event) => events.push(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !self.control.stop.swap(true, Ordering::Relaxed)
                        && !events
                            .iter()
                            .any(|event| matches!(event, SttEvent::Error(_)))
                    {
                        events.push(SttEvent::Error("Nemotron microphone worker exited".into()));
                    }
                    break;
                }
            }
        }
        events
    }

    /// Input level 0.0-1.0 for a meter.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.control.level.load(Ordering::Relaxed))
    }

    /// Stop microphone capture and flush on the worker thread.
    /// Use `request_stop` and keep polling to receive final events on the UI thread.
    pub fn stop(self) {
        self.request_stop();
    }

    /// Request a stop while retaining access to final events through `poll`.
    pub fn request_stop(&self) {
        self.control.stop.store(true, Ordering::Relaxed);
        self.worker.thread().unpark();
    }

    /// Whether capture and the final decoding pass are complete.
    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.request_stop();
    }
}

struct Capture {
    stream: Stream,
    consumer: Consumer<f32>,
    pipeline: Pipeline,
}

impl Capture {
    fn new(
        model_dir: &Path,
        device: Option<&str>,
        language: Option<&str>,
        control: &Arc<Control>,
        events: &Sender<SttEvent>,
    ) -> Result<Self> {
        let device = select_device(&cpal::default_host(), device)?;
        let supported = device
            .default_input_config()
            .context("Getting microphone format")?;
        let config = supported.config();
        let rate = config.sample_rate;
        ensure!(config.channels > 0 && rate > 0, "Invalid microphone format");
        let pipeline = Pipeline::new(model_dir, language, rate)?;

        let (producer, consumer) = RingBuffer::new(rate as usize * CAPTURE_BUFFER_SECONDS);
        let sink = CaptureSink {
            producer,
            worker: thread::current(),
            control: Arc::clone(control),
            events: events.clone(),
        };
        let stream = match supported.sample_format() {
            SampleFormat::F32 => sink.open::<f32>(&device, config),
            SampleFormat::F64 => sink.open::<f64>(&device, config),
            SampleFormat::I8 => sink.open::<i8>(&device, config),
            SampleFormat::I16 => sink.open::<i16>(&device, config),
            SampleFormat::I24 => sink.open::<cpal::I24>(&device, config),
            SampleFormat::I32 => sink.open::<i32>(&device, config),
            SampleFormat::I64 => sink.open::<i64>(&device, config),
            SampleFormat::U8 => sink.open::<u8>(&device, config),
            SampleFormat::U16 => sink.open::<u16>(&device, config),
            SampleFormat::U24 => sink.open::<cpal::U24>(&device, config),
            SampleFormat::U32 => sink.open::<u32>(&device, config),
            SampleFormat::U64 => sink.open::<u64>(&device, config),
            format => anyhow::bail!("Unsupported microphone format: {format}"),
        }?;
        stream.play().context("Starting microphone capture")?;
        Ok(Self {
            stream,
            consumer,
            pipeline,
        })
    }

    fn run(self, control: &Control, events: &Sender<SttEvent>) -> Result<()> {
        let Self {
            stream,
            mut consumer,
            mut pipeline,
        } = self;
        let mut stream = Some(stream);
        let mut emit = |output| {
            let event = match output {
                Emission::Interim(text) => SttEvent::Interim(text),
                Emission::Segment {
                    text, confidence, ..
                } => SttEvent::Segment { text, confidence },
            };
            let _ = events.send(event);
        };
        let meter = |level: f32| control.level.store(level.to_bits(), Ordering::Relaxed);
        let mut input = [0.0; INPUT_BATCH];
        loop {
            if control.stop.load(Ordering::Relaxed) {
                drop(stream.take());
            }
            let (samples, _) = consumer.pop_partial_slice(&mut input);
            if !samples.is_empty() {
                pipeline.push(samples, &mut emit, &meter)?;
            } else if stream.is_some() {
                thread::park();
            } else {
                break;
            }
        }
        pipeline.finish(&mut emit, &meter)
    }
}

struct CaptureSink {
    producer: Producer<f32>,
    worker: thread::Thread,
    control: Arc<Control>,
    events: Sender<SttEvent>,
}

impl CaptureSink {
    fn open<T>(mut self, device: &Device, config: StreamConfig) -> Result<Stream>
    where
        T: SizedSample,
        f32: FromSample<T>,
    {
        let channels = usize::from(config.channels);
        let control = Arc::clone(&self.control);
        let worker = self.worker.clone();
        let events = self.events.clone();
        device
            .build_input_stream::<T, _, _>(
                config,
                move |samples, _| {
                    if self.control.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    for frame in samples.chunks_exact(channels) {
                        let mono = frame.iter().copied().map(f32::from_sample_).sum::<f32>()
                            / channels as f32;
                        if self.producer.push(mono).is_err() {
                            capture_error(
                                &self.control,
                                &self.worker,
                                &self.events,
                                "Nemotron microphone buffer overflowed".into(),
                            );
                            return;
                        }
                    }
                    self.worker.unpark();
                },
                move |error| {
                    capture_error(
                        &control,
                        &worker,
                        &events,
                        format!("Microphone capture failed: {error}"),
                    )
                },
                Some(Duration::from_secs(5)),
            )
            .context("Opening microphone capture")
    }
}

fn capture_error(
    control: &Control,
    worker: &thread::Thread,
    events: &Sender<SttEvent>,
    error: String,
) {
    if !control.stop.swap(true, Ordering::Relaxed) {
        let _ = events.send(SttEvent::Error(error));
        worker.unpark();
    }
}

/// Transcribe a WAV at its original rate and channel count through the same
/// streaming decoder as the microphone. Returns committed speech. Blocking.
pub fn transcribe_file(
    model_dir: &Path,
    path: &Path,
    language: Option<&str>,
) -> Result<Vec<String>> {
    let mut reader =
        hound::WavReader::open(path).with_context(|| format!("Opening WAV {}", path.display()))?;
    let spec = reader.spec();
    ensure!(
        spec.channels > 0 && spec.sample_rate > 0,
        "Invalid WAV format"
    );
    let mut pipeline = Pipeline::new(model_dir, language, spec.sample_rate)?;
    let mut transcript: Vec<String> = Vec::new();
    let mut emit = |output| {
        if let Emission::Segment { text, glue, .. } = output {
            if !text.is_empty() {
                match transcript.last_mut().filter(|_| glue) {
                    Some(last) => last.push_str(&text),
                    None => transcript.push(text),
                }
            }
        }
    };

    match spec.sample_format {
        hound::SampleFormat::Float => {
            feed_wav(&mut pipeline, reader.samples::<f32>(), &mut emit, spec)?
        }
        hound::SampleFormat::Int => {
            let scale = 2.0_f32.powi(i32::from(spec.bits_per_sample) - 1);
            let samples = reader
                .samples::<i32>()
                .map(|sample| sample.map(|value| value as f32 / scale));
            feed_wav(&mut pipeline, samples, &mut emit, spec)?;
        }
    }
    pipeline.finish(&mut emit, &|_| {})?;
    Ok(transcript)
}

fn feed_wav(
    pipeline: &mut Pipeline,
    samples: impl Iterator<Item = hound::Result<f32>>,
    emit: &mut impl FnMut(Emission),
    spec: hound::WavSpec,
) -> Result<()> {
    let mut frames = Vec::with_capacity((spec.sample_rate as usize / 10).clamp(1, INPUT_BATCH));
    let mut sum = 0.0;
    for (index, sample) in samples.enumerate() {
        sum += sample.context("Reading WAV sample")?;
        if index % usize::from(spec.channels) == usize::from(spec.channels) - 1 {
            frames.push(sum / f32::from(spec.channels));
            sum = 0.0;
            if frames.len() == frames.capacity() {
                pipeline.push(&frames, emit, &|_| {})?;
                frames.clear();
            }
        }
    }
    pipeline.push(&frames, emit, &|_| {})
}
