use crate::ModelIntegrity;
use anyhow::{bail, ensure, Context, Result};
use reqwest::{
    blocking::Client,
    header::{ACCEPT_ENCODING, CONTENT_RANGE, RANGE},
    StatusCode,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime},
};

const REVISION: &str = "cba1c96ca5ef0e8393b50584ae153a79145dc492";
const MODEL_REPO: &str =
    "https://huggingface.co/csukuangfj2/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-1120ms-int8-2026-06-11";
const VAD_URL: &str =
    "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx";
const STAMP: &str = "model.json";
const ATTEMPTS: usize = 3;

pub(crate) const ENCODER: &str = "encoder.int8.onnx";
pub(crate) const DECODER: &str = "decoder.int8.onnx";
pub(crate) const JOINER: &str = "joiner.int8.onnx";
pub(crate) const TOKENS: &str = "tokens.txt";
pub(crate) const VAD: &str = "silero_vad.onnx";

struct ModelFile {
    name: &'static str,
    sha256: &'static str,
    size: u64,
}

const FILES: [ModelFile; 5] = [
    ModelFile {
        name: ENCODER,
        sha256: "2fff2166acaa535bd969fb223c1f0783d71029f143cb298bc54c2afe85abf772",
        size: 657_601_521,
    },
    ModelFile {
        name: DECODER,
        sha256: "19f9c98fc6d0a2c33a65a43b36fdb2e914c26c0aa9764be3aebc502a1e982fb0",
        size: 14_978_075,
    },
    ModelFile {
        name: JOINER,
        sha256: "4101c7c679a0bc30483794b27a059e34e79232aa2068d78d51231a22c8b0d7ce",
        size: 9_504_438,
    },
    ModelFile {
        name: TOKENS,
        sha256: "729cc103155bafa785f9cd45746cd41cabe97eab7182fc04d594129587958f8a",
        size: 131_440,
    },
    ModelFile {
        name: VAD,
        sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
        size: 643_854,
    },
];

pub(crate) const TOTAL_BYTES: u64 =
    FILES[0].size + FILES[1].size + FILES[2].size + FILES[3].size + FILES[4].size;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FileStamp {
    size: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl FileStamp {
    fn new(metadata: &Metadata) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            size: metadata.len(),
            modified: metadata.modified()?,
            #[cfg(unix)]
            identity: (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ),
        })
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    revision: String,
    hashes: Vec<String>,
    files: Vec<FileStamp>,
}

fn save_stamp(dir: &Path, files: Vec<FileStamp>) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(
        &mut temp,
        &Stamp {
            revision: REVISION.to_owned(),
            hashes: FILES.iter().map(|entry| entry.sha256.to_owned()).collect(),
            files,
        },
    )?;
    temp.persist(dir.join(STAMP))?;
    Ok(())
}

/// Check the pinned model and VAD SHA-256 digests. A stamp caches verification
/// until file metadata changes. The first verification may block on disk I/O.
pub fn model_status(dir: &Path) -> ModelIntegrity {
    let mut files = Vec::with_capacity(FILES.len());
    for entry in &FILES {
        match dir.join(entry.name).metadata() {
            Ok(metadata) if metadata.is_file() => match FileStamp::new(&metadata) {
                Ok(stamp) => files.push(stamp),
                Err(_) => return ModelIntegrity::Outdated,
            },
            Ok(_) => return ModelIntegrity::Missing,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return ModelIntegrity::Missing
            }
            Err(_) => return ModelIntegrity::Outdated,
        }
    }

    if valid_stamp(dir, &files) {
        return ModelIntegrity::Ok;
    }

    let cancel = AtomicBool::new(false);
    for (entry, expected) in FILES.iter().zip(&files) {
        if !matches!(verified_file(&dir.join(entry.name), entry, &cancel), Ok(Some(ref actual)) if actual == expected)
        {
            return ModelIntegrity::Outdated;
        }
    }
    // A read-only verified model directory is usable without a cached stamp.
    let _ = save_stamp(dir, files);
    ModelIntegrity::Ok
}

fn valid_stamp(dir: &Path, files: &[FileStamp]) -> bool {
    File::open(dir.join(STAMP))
        .ok()
        .and_then(|file| serde_json::from_reader::<_, Stamp>(io::BufReader::new(file)).ok())
        .is_some_and(|stamp| {
            stamp.revision == REVISION
                && stamp
                    .hashes
                    .iter()
                    .map(String::as_str)
                    .eq(FILES.iter().map(|entry| entry.sha256))
                && stamp.files == files
        })
}

/// Download and verify the pinned model and VAD, resuming partial transfers
/// and reusing verified files. Reports bytes downloaded and total bytes.
/// Returns an error when cancelled and preserves partial files. Blocking.
pub fn download_model(dir: &Path, progress: &dyn Fn(u64, u64), cancel: &AtomicBool) -> Result<()> {
    check_cancelled(cancel)?;
    fs::create_dir_all(dir).with_context(|| format!("Creating {}", dir.display()))?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".download.lock"))?;
    lock.try_lock()
        .context("Locking Nemotron model downloads")?;

    let existing_files = FILES
        .iter()
        .map(|entry| FileStamp::new(&dir.join(entry.name).metadata()?))
        .collect::<io::Result<Vec<_>>>();
    if existing_files.is_ok_and(|files| valid_stamp(dir, &files)) {
        check_cancelled(cancel)?;
        progress(TOTAL_BYTES, TOTAL_BYTES);
        return Ok(());
    }

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .build()?;
    let mut done = 0;
    let mut files = Vec::with_capacity(FILES.len());
    progress(done, TOTAL_BYTES);
    for entry in &FILES {
        check_cancelled(cancel)?;
        let path = dir.join(entry.name);
        let stamp = match verified_file(&path, entry, cancel)? {
            Some(stamp) => stamp,
            None => {
                let stamp = download_file(
                    &client,
                    dir,
                    entry,
                    &|bytes| {
                        progress(done + bytes, TOTAL_BYTES);
                    },
                    cancel,
                )
                .with_context(|| format!("Downloading {}", entry.name))?;
                // Re-stat after rename, which can change the file's ctime.
                let installed = FileStamp::new(&path.metadata()?)?;
                ensure!(
                    installed.size == stamp.size && installed.modified == stamp.modified,
                    "{} changed during installation",
                    entry.name
                );
                installed
            }
        };
        files.push(stamp);
        done += entry.size;
        progress(done, TOTAL_BYTES);
    }
    check_cancelled(cancel)?;
    save_stamp(dir, files)?;
    Ok(())
}

fn check_cancelled(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), "Model download cancelled");
    Ok(())
}

fn verified_file(path: &Path, entry: &ModelFile, cancel: &AtomicBool) -> Result<Option<FileStamp>> {
    check_cancelled(cancel)?;
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("Opening {}", path.display())),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != entry.size {
        return Ok(None);
    }
    let stamp = FileStamp::new(&metadata)?;
    let mut sha = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        check_cancelled(cancel)?;
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        sha.update(&buffer[..count]);
    }
    let digest = format!("{:x}", sha.finalize());
    if digest != entry.sha256 || FileStamp::new(&path.metadata()?)? != stamp {
        return Ok(None);
    }
    Ok(Some(stamp))
}

fn download_file(
    client: &Client,
    dir: &Path,
    entry: &ModelFile,
    progress: &dyn Fn(u64),
    cancel: &AtomicBool,
) -> Result<FileStamp> {
    let url = if entry.name == VAD {
        VAD_URL.to_owned()
    } else {
        format!("{MODEL_REPO}/resolve/{REVISION}/{}", entry.name)
    };
    let target = dir.join(entry.name);
    let part = dir.join(format!("{}.part", entry.name));

    for attempt in 1..=ATTEMPTS {
        check_cancelled(cancel)?;
        let mut offset = match part.metadata() {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error.into()),
        };
        if offset == entry.size {
            if let Some(stamp) = verified_file(&part, entry, cancel)? {
                check_cancelled(cancel)?;
                fs::rename(&part, &target)?;
                return Ok(stamp);
            }
        }
        if offset >= entry.size {
            fs::remove_file(&part)?;
            offset = 0;
        }
        match fetch(client, &url, &part, offset, entry.size, progress, cancel) {
            Ok(()) => {
                if let Some(stamp) = verified_file(&part, entry, cancel)? {
                    check_cancelled(cancel)?;
                    fs::rename(&part, &target)?;
                    return Ok(stamp);
                }
                fs::remove_file(&part)?;
                if attempt == ATTEMPTS {
                    bail!("SHA-256 did not match the pinned file");
                }
            }
            Err(error) => {
                check_cancelled(cancel)?;
                if attempt == ATTEMPTS {
                    return Err(error);
                }
            }
        }
    }
    bail!("Model download failed")
}

fn fetch(
    client: &Client,
    url: &str,
    part: &Path,
    offset: u64,
    size: u64,
    progress: &dyn Fn(u64),
    cancel: &AtomicBool,
) -> Result<()> {
    let mut request = client.get(url).header(ACCEPT_ENCODING, "identity");
    if offset != 0 {
        request = request.header(RANGE, format!("bytes={offset}-"));
    }
    let mut response = request.send()?;
    let (mut done, until) = match response.status() {
        StatusCode::OK => (0, size),
        StatusCode::PARTIAL_CONTENT => {
            let range = response
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| parse_range(value, offset, size));
            let Some(range) = range else {
                if offset != 0 {
                    fs::remove_file(part)?;
                }
                bail!("Unexpected Content-Range for model download");
            };
            (offset, range)
        }
        StatusCode::RANGE_NOT_SATISFIABLE if offset != 0 => {
            fs::remove_file(part)?;
            bail!("Server rejected the partial download range");
        }
        status => bail!("Server returned {status}"),
    };
    check_cancelled(cancel)?;
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(done == 0)
        .append(done != 0)
        .open(part)?;
    let mut buffer = [0; 64 * 1024];
    if done != 0 {
        progress(done);
    }
    loop {
        check_cancelled(cancel)?;
        let count = response.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        done += count as u64;
        ensure!(done <= until, "Response was larger than expected");
        file.write_all(&buffer[..count])?;
        progress(done);
    }
    ensure!(done == until, "Download ended at {done} of {until} bytes");
    ensure!(
        done == size,
        "Model download reached {done} of {size} bytes"
    );
    file.sync_all()?;
    Ok(())
}

fn parse_range(value: &str, offset: u64, size: u64) -> Option<u64> {
    let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let end: u64 = end.parse().ok()?;
    (start.parse::<u64>().ok()? == offset
        && total.parse::<u64>().ok()? == size
        && end >= offset
        && end < size)
        .then(|| end + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::BufRead, net::TcpListener, thread};

    #[test]
    fn cancelled_transfer_resumes_with_a_range_request() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let url = format!("http://{}/model", listener.local_addr()?);
        let server = thread::spawn(move || -> io::Result<()> {
            for (range, response) in [
                (None, "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc"),
                (Some("range: bytes=3-"), "HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\nConnection: close\r\n\r\ndef"),
            ] {
                let (mut socket, _) = listener.accept()?;
                socket.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut headers = io::BufReader::new(&socket).lines();
                let mut received = None;
                for line in &mut headers {
                    let line = line?.to_ascii_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if line.starts_with("range: ") {
                        received = Some(line);
                    }
                }
                assert_eq!(received.as_deref(), range);
                socket.write_all(response.as_bytes())?;
            }
            Ok(())
        });

        let dir = tempfile::tempdir()?;
        let part = dir.path().join("model.part");
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()?;
        let cancel = AtomicBool::new(false);
        let err = fetch(
            &client,
            &url,
            &part,
            0,
            6,
            &|_| cancel.store(true, Ordering::Relaxed),
            &cancel,
        )
        .expect_err("transfer should stop when cancelled");
        assert_eq!(err.to_string(), "Model download cancelled");
        assert_eq!(fs::read(&part)?, b"abc");

        cancel.store(false, Ordering::Relaxed);
        fetch(
            &client,
            &url,
            &part,
            part.metadata()?.len(),
            6,
            &|_| {},
            &cancel,
        )?;
        assert_eq!(fs::read(part)?, b"abcdef");
        server.join().expect("HTTP fixture panicked")?;
        Ok(())
    }

    #[test]
    fn rejects_invalid_content_ranges() {
        assert_eq!(parse_range("bytes 3-5/6", 3, 6), Some(6));
        assert_eq!(parse_range("bytes 0-5/6", 3, 6), None);
        assert_eq!(parse_range("bytes 3-5/8", 3, 6), None);
        assert_eq!(parse_range("bytes 3-18446744073709551615/6", 3, 6), None);
    }
}
