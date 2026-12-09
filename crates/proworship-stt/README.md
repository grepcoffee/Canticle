# FreeShow speech-to-text

This crate runs FreeShow's multilingual Nemotron 3.5 int8 transducer and Silero VAD locally. It uses the official `sherpa-onnx-sys` 2.0.1 bindings and reads the C API's JSON hypothesis for trailing blanks and token log probabilities. On Apple silicon, Cargo downloads a pinned prebuilt archive on the first build and links Sherpa and ONNX Runtime statically. There are no Sherpa dylibs to copy into the app bundle.

`download_model` installs the five SHA-256-pinned files and preserves partial downloads across retries and cancellation. The ProWorship model directory on macOS is `~/Library/Application Support/ProWorship/models/nemotron`. Model bytes total 682,859,328. Call model download and first-time integrity checking from a worker thread.

Microphone and WAV transcription both downmix to mono, resample to 16 kHz, and feed 100 ms blocks to the decoder. The Nemotron model advances in 1,120 ms encoder steps. The event API carries interim text and committed speech with optional confidence. Music annotations are filtered from that output. WAV transcription also combines late token continuations with the preceding segment.

`Listener::start` waits for initialization on the capture worker and returns any startup error. `poll` drains events without waiting. To receive final segments after stopping, call `request_stop`, keep polling until `is_finished` is true, then poll once more.

## Verify

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo test -p proworship-stt
cargo test -p proworship-stt --test end_to_end -- --ignored --nocapture
cargo build -p proworship-stt --example listen
```

The ignored macOS test uses the downloaded model and generates a mono 16 kHz WAV with `say`. Set `FREESHOW_STT_MODEL_DIR` to use another model directory or `FREESHOW_STT_TEST_WAV` to use an existing recording of the fixture sentence.

To try your system default microphone interactively, run `cargo run -p proworship-stt --example listen -- 10`. macOS may prompt for microphone permission.
