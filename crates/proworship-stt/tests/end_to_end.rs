#![cfg(target_os = "macos")]

use anyhow::{ensure, Context, Result};
use proworship_stt::transcribe_file;
use std::{
    env,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
};

const JOHN: &str = "Turn with me in your Bibles to John chapter three, verse sixteen.";
const PSALM: &str = "Psalm twenty three, verse four.";

fn installed_model() -> Option<PathBuf> {
    let model = env::var_os("FREESHOW_STT_MODEL_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME").map(|home| {
                PathBuf::from(home).join("Library/Application Support/ProWorship/models/nemotron")
            })
        })
        .filter(|dir| dir.is_dir());
    if model.is_none() {
        eprintln!("Skipping speech test: Nemotron model directory is missing");
    }
    model
}

fn generate_speech(wav: &Path, options: &[&str], sentence: &str) -> Result<bool> {
    match Command::new("say")
        .args(["-v", "Samantha"])
        .args(options)
        .arg("-o")
        .arg(wav)
        .args(["--file-format=WAVE", "--data-format=LEI16@16000", sentence])
        .status()
    {
        Ok(status) => {
            ensure!(status.success(), "say exited with {status}");
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            eprintln!("Skipping speech test: macOS say is unavailable");
            Ok(false)
        }
        Err(error) => Err(error).context("Generating speech with macOS say"),
    }
}

#[test]
#[ignore = "requires the downloaded Nemotron model and macOS say"]
fn transcribes_john_three_sixteen() -> Result<()> {
    let Some(model_dir) = installed_model() else {
        return Ok(());
    };
    let scratch = tempfile::tempdir()?;
    let wav = match env::var_os("FREESHOW_STT_TEST_WAV") {
        Some(wav) => PathBuf::from(wav),
        None => {
            let wav = scratch.path().join("john-three-sixteen.wav");
            if !generate_speech(
                &wav,
                &["-r", "130"],
                "Please turn with me to John, chapter three, verse sixteen.",
            )? {
                return Ok(());
            }
            wav
        }
    };

    let transcript = transcribe_file(&model_dir, &wav, Some("en"))?.join(" ");
    println!("{transcript}");
    let lower = transcript.to_lowercase();
    for word in ["turn", "john", "chapter", "verse"] {
        assert!(lower.contains(word), "Missing {word:?} in {transcript:?}");
    }
    assert!(
        lower.contains("three") || lower.contains("chapter 3"),
        "{transcript:?}"
    );
    assert!(
        lower.contains("sixteen") || lower.contains("verse 16"),
        "{transcript:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires the downloaded Nemotron model and macOS say"]
fn transcribes_first_words() -> Result<()> {
    let Some(model_dir) = installed_model() else {
        return Ok(());
    };
    let scratch = tempfile::tempdir()?;
    let cases: [(&str, &[&str]); 4] = [
        (JOHN, &["turn"]),
        ("For God so loved the world…", &["for"]),
        (PSALM, &["psalm", "psalms"]),
        ("Good morning everyone…", &["good"]),
    ];

    let mut failures = Vec::new();
    for (index, (sentence, expected)) in cases.into_iter().enumerate() {
        let wav = scratch.path().join(format!("utterance-{index}.wav"));
        if !generate_speech(&wav, &[], sentence)? {
            return Ok(());
        }
        let transcript = transcribe_file(&model_dir, &wav, Some("en"))?.join(" ");
        println!("{sentence:?} -> {transcript:?}");
        let first = transcript
            .split(|c: char| !c.is_alphabetic())
            .find(|word| !word.is_empty())
            .unwrap_or_default();
        if !expected.iter().any(|word| first.eq_ignore_ascii_case(word)) {
            failures.push(format!("{sentence:?} -> {transcript:?}"));
        }
    }
    assert!(failures.is_empty(), "Wrong first words: {failures:?}");
    Ok(())
}

#[test]
#[ignore = "requires the downloaded Nemotron model and macOS say"]
fn transcribes_after_silence_and_flushes_final_word() -> Result<()> {
    let Some(model_dir) = installed_model() else {
        return Ok(());
    };
    let scratch = tempfile::tempdir()?;
    let start = scratch.path().join("start.wav");
    let end = scratch.path().join("end.wav");
    if !generate_speech(&start, &[], JOHN)? || !generate_speech(&end, &[], PSALM)? {
        return Ok(());
    }

    let mut start = hound::WavReader::open(start)?;
    let mut end = hound::WavReader::open(end)?;
    let spec = start.spec();
    let silence = std::iter::repeat_n(0_i16, (spec.sample_rate * 5) as usize);
    let silence_wav = scratch.path().join("silence.wav");
    let mut writer = hound::WavWriter::create(&silence_wav, spec)?;
    for sample in silence.clone() {
        writer.write_sample(sample)?;
    }
    writer.finalize()?;
    assert!(transcribe_file(&model_dir, &silence_wav, Some("en"))?.is_empty());

    // Leave only a small fraction of say's trailing silence so EOF must flush the last word.
    let end_len = end.len().saturating_sub(spec.sample_rate * 15 / 100) as usize;
    let joined = scratch.path().join("joined.wav");
    let mut writer = hound::WavWriter::create(&joined, spec)?;
    for sample in start
        .samples::<i16>()
        .chain(silence.map(Ok))
        .chain(end.samples::<i16>().take(end_len))
    {
        writer.write_sample(sample?)?;
    }
    writer.finalize()?;

    let transcript = transcribe_file(&model_dir, &joined, Some("en"))?.join(" ");
    println!("Speech before and after 5 seconds of silence: {transcript:?}");
    let words: Vec<_> = transcript
        .split(|c: char| !c.is_alphabetic())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    assert_eq!(
        words.first().map(String::as_str),
        Some("turn"),
        "{transcript:?}"
    );
    assert!(
        words
            .windows(2)
            .any(|pair| pair[0] == "sixteen" && matches!(pair[1].as_str(), "psalm" | "psalms")),
        "{transcript:?}"
    );
    assert_eq!(
        words.last().map(String::as_str),
        Some("four"),
        "{transcript:?}"
    );
    Ok(())
}
