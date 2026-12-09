use anyhow::{ensure, Context, Result};
use proworship_stt::Listener;
use std::{
    env,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let seconds = match args.next() {
        Some(seconds) => seconds.to_str().context("Invalid duration")?.parse()?,
        None => 10,
    };
    let model_dir = match args.next() {
        Some(dir) => PathBuf::from(dir),
        None => {
            PathBuf::from(env::var_os("HOME").context("Pass a model directory when HOME is unset")?)
                .join("Library/Application Support/ProWorship/models/nemotron")
        }
    };
    ensure!(
        args.next().is_none(),
        "Usage: listen [seconds] [model-directory]"
    );

    let listener = Listener::start(&model_dir, None, Some("en"))?;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(seconds) && !listener.is_finished() {
        for event in listener.poll() {
            println!("{event:?}");
        }
        thread::sleep(Duration::from_millis(50));
    }

    listener.request_stop();
    while !listener.is_finished() {
        thread::sleep(Duration::from_millis(20));
    }
    for event in listener.poll() {
        println!("{event:?}");
    }
    Ok(())
}
