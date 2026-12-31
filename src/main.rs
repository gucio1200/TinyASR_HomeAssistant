//! TinyASR speech-to-text for Home Assistant, over the Wyoming protocol.

mod hass;
mod recognizer;
mod server;
mod wyoming;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;
use std::sync::Arc;
use std::thread;

use recognizer::Recognizer;
use tinyasr::{Models, lid};

const USAGE: &str = "usage: wyoming-tinyasr --model FILE.tzf|DIR --vad silero_vad.onnx [options]
  --model FILE|DIR    a model or a folder of them; may be given several times
  --listen ADDR:PORT  where to listen (0.0.0.0:10300)
  --language CODE     when the client names none (the model's first);
                      pl,en: listen for both, the main one first
  --detector FILE     tinylid.bin, tells several languages apart
  --threads N         CPU threads (4)
  --beam N            1: fastest, 4: most accurate (4)
  --phrases FILE      device and room names to favour, one per line
  --hass URL          take these names from Home Assistant (http://...), token in HASS_TOKEN
  --debug             log what was said";

fn num<T: FromStr>(flag: &str, v: &str) -> Result<T, String> {
    v.parse().map_err(|_| format!("{flag}: bad value {v:?}"))
}

fn read_phrases(path: &str) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let lines = text.lines().map(str::trim);
    Ok(lines.filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_string).collect())
}

fn model_files(path: &str) -> Result<Vec<PathBuf>, String> {
    if !Path::new(path).is_dir() {
        return Ok(vec![path.into()]);
    }
    let entries = std::fs::read_dir(path).map_err(|e| format!("{path}: {e}"))?;
    let mut files: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    files.retain(|f| f.extension().is_some_and(|e| e == "tzf"));
    files.sort();
    Ok(files)
}

fn load_detector(path: &str, vad: &str, threads: usize) -> Result<lid::Model, String> {
    let mut detector = lid::Model::from_file(path).map_err(|e| format!("{path}: {e}"))?;
    let vad_model = std::fs::read(vad).map_err(|e| format!("{vad}: {e}"))?;
    detector.set_vad(&vad_model).map_err(|e| format!("{vad}: {e}"))?;
    detector.set_threads(threads);
    Ok(detector)
}

fn run() -> Result<(), String> {
    let (mut files, mut vad, mut detector, mut hass) = (Vec::new(), None, None, None);
    let mut spoken: Vec<String> = Vec::new();
    let mut listen = "0.0.0.0:10300".to_string();
    let (mut threads, mut beam, mut phrases, mut debug) = (4usize, 4usize, Vec::new(), false);
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--debug" => {
                debug = true;
                continue;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ => {}
        }
        let mut value = || args.next().ok_or_else(|| format!("{flag}: missing value"));
        match flag.as_str() {
            "--model" => files.extend(model_files(&value()?)?),
            "--vad" => vad = Some(value()?),
            "--listen" => listen = value()?,
            "--language" => spoken = value()?.split(',').map(|l| l.trim().to_string()).collect(),
            "--detector" => detector = Some(value()?),
            "--threads" => threads = num(&flag, &value()?)?,
            "--beam" => beam = num(&flag, &value()?)?,
            "--phrases" => phrases = read_phrases(&value()?)?,
            "--hass" => hass = Some(value()?),
            _ => return Err(format!("unknown option {flag}\n{USAGE}")),
        }
    }
    let Some(vad) = vad.filter(|_| !files.is_empty()) else {
        return Err(USAGE.into());
    };
    if threads == 0 || beam == 0 {
        return Err("--threads and --beam must be at least 1".into());
    }
    let hass = match hass {
        Some(url) => Some((url, std::env::var("HASS_TOKEN").map_err(|_| "--hass needs HASS_TOKEN in the environment")?)),
        None => None,
    };

    let threads_each = threads.div_ceil(spoken.len().max(1));
    let mut models = Vec::new();
    for file in &files {
        let mut model = Models::load_file(file, &vad).map_err(|e| format!("{}: {e}", file.display()))?;
        model.set_threads(threads_each);
        models.push(model);
    }
    let detector = detector.map(|file| load_detector(&file, &vad, threads_each)).transpose()?;
    let phrase_count = phrases.len();
    let rec = Arc::new(Recognizer::new(models, detector, &spoken, beam, phrases)?);

    let listener = TcpListener::bind(&listen).map_err(|e| format!("{listen}: {e}"))?;
    eprintln!(
        "listening on {listen}; languages: {}; default: {}; threads: {threads}; beam: {beam}; phrases: {phrase_count}",
        rec.languages().join(", "),
        rec.spoken().join(", "),
    );
    if let Some((url, token)) = hass {
        let rec = rec.clone();
        thread::spawn(move || hass::follow(&url, &token, &rec));
    }
    server::run(listener, rec, debug);
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
