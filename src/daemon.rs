use crate::config::{self, Backend, Config};
use crate::keyboard;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const RELEASE_DEBOUNCE: Duration = Duration::from_millis(500);
const MIN_RECORDING: Duration = Duration::from_millis(300);

enum Msg {
    KeyPulse,
    Tick,
}

pub fn run(cfg: Config) {
    let keyboard_device = cfg.keyboard_device.clone();

    eprintln!(
        "vtd: keyboard={:?} trigger_key={} mic_target={:?} backend={:?} phonon_socket={:?} whisper_bin={:?} model={:?}",
        keyboard_device, cfg.trigger_key, cfg.mic_target, cfg.backend, cfg.phonon_socket, cfg.whisper_bin, cfg.whisper_model
    );

    let (tx, rx) = mpsc::channel::<Msg>();

    let reader_tx = tx.clone();
    let trigger_key = cfg.trigger_key;
    std::thread::spawn(move || {
        keyboard::watch(keyboard_device, trigger_key, || {
            let _ = reader_tx.send(Msg::KeyPulse);
        });
    });

    // ticker thread just to guarantee we periodically re-check even under load
    let ticker_tx = tx.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(100));
        if ticker_tx.send(Msg::Tick).is_err() {
            break;
        }
    });
    drop(tx);

    let mut recording: Option<(Child, PathBuf, Instant)> = None;
    let mut last_pulse: Option<Instant> = None;

    for msg in rx {
        match msg {
            Msg::KeyPulse => {
                last_pulse = Some(Instant::now());
                if recording.is_none() {
                    match start_recording(cfg.mic_target.as_deref()) {
                        Ok((child, path)) => {
                            eprintln!("vtd: recording started -> {:?}", path);
                            recording = Some((child, path, Instant::now()));
                        }
                        Err(e) => eprintln!("vtd: failed to start recording: {e}"),
                    }
                }
            }
            Msg::Tick => {
                let should_stop = match (&recording, last_pulse) {
                    (Some(_), Some(lp)) => lp.elapsed() > RELEASE_DEBOUNCE,
                    _ => false,
                };
                if should_stop {
                    if let Some((child, path, started)) = recording.take() {
                        let duration = started.elapsed();
                        stop_recording(child);
                        last_pulse = None;
                        if duration < MIN_RECORDING {
                            eprintln!("vtd: recording too short ({:?}), discarding", duration);
                            let _ = fs::remove_file(&path);
                            continue;
                        }
                        eprintln!("vtd: recording stopped, duration={:?}", duration);
                        process_and_type(&cfg, &path);
                        let _ = fs::remove_file(&path);
                    }
                }
            }
        }
    }
}

fn start_recording(mic_target: Option<&str>) -> std::io::Result<(Child, PathBuf)> {
    let path = std::env::temp_dir().join(format!("vtd-{}.wav", std::process::id()));
    let mut cmd = Command::new("pw-record");
    cmd.arg("--rate").arg("16000").arg("--channels").arg("1");
    if let Some(t) = mic_target {
        cmd.arg("--target").arg(t);
    }
    cmd.arg(&path);
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    let child = cmd.spawn()?;
    Ok((child, path))
}

fn stop_recording(mut child: Child) {
    unsafe {
        libc_kill(child.id() as i32, 15 /* SIGTERM */);
    }
    let _ = child.wait();
}

unsafe fn libc_kill(pid: i32, sig: i32) {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let _ = unsafe { kill(pid, sig) };
}

/// Transcribe via a local speech server on a Unix socket (OpenAI-compatible
/// `/v1/audio/transcriptions`). Shells out to curl, like the rest of vtd.
fn transcribe_server(socket: &PathBuf, wav_path: &PathBuf, prompt: Option<&str>, backend: Backend) -> Result<String, String> {
    let (model, prompt_field, format) = match backend {
        Backend::Phonon => ("model=phonon-2", "hotwords=<-", "response_format=text"),
        Backend::Qwen => ("model=qwen3-asr", "prompt=<-", "response_format=json"),
        Backend::Whisper => unreachable!("whisper is not a socket backend"),
    };
    let mut command = Command::new("curl");
    command
        .args(["-q", "--noproxy", "*", "-sS", "--fail"])
        .arg("--max-time").arg("30")
        .arg("--unix-socket").arg(socket)
        .arg("http://localhost/v1/audio/transcriptions")
        .arg("-F").arg(format!("file=@{}", wav_path.display()))
        .arg("-F").arg(model)
        .arg("-F").arg(format);
    let output = if let Some(prompt) = prompt {
        let mut child = command.arg("-F").arg(prompt_field).stdin(Stdio::piped())
            .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
            .map_err(|e| format!("failed to run curl: {e}"))?;
        let written = {
            let mut input = child.stdin.take().expect("piped curl stdin");
            // A newline tells Phonon to keep a single multi-word term intact.
            if backend == Backend::Phonon {
                writeln!(input, "{prompt}")
            } else {
                input.write_all(prompt.as_bytes())
            }
        };
        let output = child.wait_with_output().map_err(|e| format!("curl wait failed: {e}"))?;
        written.map_err(|e| format!("could not send the transcription prompt: {e}"))?;
        output
    } else {
        command.output().map_err(|e| format!("failed to run curl: {e}"))?
    };
    if !output.status.success() {
        return Err(format!("curl exited with {:?}: {}", output.status, String::from_utf8_lossy(&output.stderr).trim()));
    }
    if backend == Backend::Qwen {
        qwen_text(&output.stdout)
    } else {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

fn qwen_text(body: &[u8]) -> Result<String, String> {
    let json: serde_json::Value = serde_json::from_slice(body)
        .map_err(|_| "invalid JSON transcription response".to_owned())?;
    json.get("text").and_then(serde_json::Value::as_str)
        .map(|s| s.trim().to_owned())
        .ok_or_else(|| "missing text in transcription response".to_owned())
}

#[cfg(test)]
mod tests {
    use super::qwen_text;

    #[test]
    fn qwen_extracts_only_transcription_text() {
        let body = br#"{"type":"transcript.text.done","text":" \"Code\"\n\u010cesky ","usage":{"output_tokens":5}}"#;
        assert_eq!(qwen_text(body).unwrap(), "\"Code\"\nČesky");
        assert_eq!(qwen_text(br#"{"text":""}"#).unwrap(), "");
        assert!(qwen_text(br#"{"error":{"text":"not a transcript"}}"#).is_err());
        assert!(qwen_text(br#"{"text":null}"#).is_err());
        assert!(qwen_text(b"truncated").is_err());
    }
}

fn transcribe_whisper(cfg: &Config, wav_path: &PathBuf, prompt: Option<&str>) -> Option<String> {
    let mut command = Command::new(&cfg.whisper_bin);
    command
        .arg("-m").arg(&cfg.whisper_model)
        .arg("-f").arg(wav_path)
        .arg("-nt") // no timestamps
        .arg("-np"); // no progress
    if let Some(prompt) = prompt {
        command.args(["--prompt", prompt]);
    }
    if let Some(ld_path) = &cfg.whisper_ld_library_path {
        command.env("LD_LIBRARY_PATH", ld_path);
    }
    let output = match command.output() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("vtd: whisper-cli failed to run: {e}");
            return None;
        }
    };

    if !output.status.success() {
        eprintln!("vtd: whisper-cli exited with {:?}: {}", output.status, String::from_utf8_lossy(&output.stderr));
        return None;
    }

    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Transcribe a 16 kHz mono WAV with the configured backend (Phonon, falling back to
/// whisper.cpp when it is the explicit backend or a build is installed).
pub fn transcribe(cfg: &Config, wav_path: &PathBuf) -> Option<String> {
    if cfg.backend == Backend::Qwen {
        let started = Instant::now();
        return match transcribe_server(&cfg.qwen_socket, wav_path, config::qwen_prompt().as_deref(), Backend::Qwen) {
            Ok(text) if !text.is_empty() => {
                eprintln!("vtd: qwen transcribed in {:?}", started.elapsed());
                Some(text)
            }
            Ok(_) => None,
            Err(error) => {
                eprintln!("vtd: qwen failed: {error} (check vtd-qwen.service)");
                None
            }
        };
    }
    let prompt = config::transcription_prompt();
    let phonon = if cfg.backend == Backend::Phonon {
        let started = Instant::now();
        match transcribe_server(&cfg.phonon_socket, wav_path, prompt.as_deref(), Backend::Phonon) {
            Ok(t) if !t.is_empty() => {
                eprintln!("vtd: phonon transcribed in {:?}", started.elapsed());
                Some(t)
            }
            Ok(_) => {
                eprintln!("vtd: phonon returned empty text");
                None
            }
            Err(e) => {
                eprintln!("vtd: phonon failed: {e}");
                None
            }
        }
    } else {
        None
    };
    // whisper-cli is the explicit backend, or the fallback when the Phonon server is down
    // and a whisper.cpp build happens to be installed.
    match phonon {
        Some(t) => Some(t),
        None if cfg.backend == Backend::Whisper || cfg.whisper_bin.exists() => transcribe_whisper(cfg, wav_path, prompt.as_deref()),
        None => {
            eprintln!("vtd: no transcription (is vtd-phonon.service running? see `vtd status`)");
            None
        }
    }
}

fn process_and_type(cfg: &Config, wav_path: &PathBuf) {
    let Some(text) = transcribe(cfg, wav_path) else { return };
    let text = text.as_str();
    if text.is_empty() {
        eprintln!("vtd: empty transcription, nothing to type");
        return;
    }
    eprintln!("vtd: transcribed: {text:?}");

    let status = Command::new("ydotool")
        .arg("type")
        .arg("--key-delay").arg(cfg.key_delay_ms.to_string())
        .arg("--key-hold").arg(cfg.key_hold_ms.to_string())
        .arg("--")
        .arg(text)
        .status();

    match status {
        Ok(s) if s.success() => {}
        Ok(s) => eprintln!("vtd: ydotool exited with {:?}", s),
        Err(e) => eprintln!("vtd: failed to run ydotool: {e}"),
    }
}
