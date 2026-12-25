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

enum Recording {
    Batch(Child, PathBuf),
    Live(crate::live::Recording),
}

enum Msg {
    KeyPulse(Instant),
    Tick,
}

pub fn run(cfg: Config) {
    let live_enabled = cfg.backend == Backend::Qwen
        && std::env::var("VTD_LIVE_PREVIEW").as_deref() == Ok("1");
    if live_enabled {
        eprintln!("vtd: live Qwen preview enabled");
    }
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
            let _ = reader_tx.send(Msg::KeyPulse(Instant::now()));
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

    let mut recording = None;
    let mut ignore_before = Instant::now();
    let mut last_pulse: Option<Instant> = None;

    for msg in rx {
        match msg {
            Msg::KeyPulse(at) => {
                if live_enabled && at < ignore_before {
                    continue;
                }
                last_pulse = Some(at);
                if recording.is_none() {
                    let start = || {
                        if live_enabled {
                            let command = recorder_command(cfg.mic_target.as_deref());
                            match crate::live::Recording::start(command, cfg.qwen_socket.clone(), config::qwen_prompt()) {
                                Ok(live) => return Ok(Recording::Live(live)),
                                Err(error) => eprintln!("vtd: live capture unavailable, using batch: {error}"),
                            }
                        }
                        start_recording(cfg.mic_target.as_deref())
                            .map(|(child, path)| Recording::Batch(child, path))
                    };
                    match start() {
                        Ok(active) => {
                            eprintln!("vtd: recording started");
                            recording = Some((active, Instant::now()));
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
                    if let Some((active, started)) = recording.take() {
                        let duration = started.elapsed();
                        last_pulse = None;
                        match active {
                            Recording::Batch(child, path) => {
                                stop_recording(child);
                                if duration >= MIN_RECORDING {
                                    if let Some(text) = transcribe(&cfg, &path) {
                                        type_text(&cfg, &text);
                                    }
                                }
                                let _ = fs::remove_file(&path);
                            }
                            Recording::Live(live) => match live.finish(stop_recording) {
                                Ok(text) if !text.is_empty() => {
                                    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
                                    if !line.chars().any(char::is_control) {
                                        type_text(&cfg, &line);
                                    }
                                }
                                Ok(_) => {}
                                Err(error) => eprintln!("vtd: live transcription failed: {error}"),
                            },
                        }
                        ignore_before = Instant::now();
                    }
                }
            }
        }
    }
}

fn recorder_command(mic_target: Option<&str>) -> Command {
    let mut cmd = Command::new("pw-record");
    cmd.args(["--rate", "16000", "--channels", "1"]).stderr(Stdio::null());
    if let Some(t) = mic_target {
        cmd.arg("--target").arg(t);
    }
    cmd
}

fn start_recording(mic_target: Option<&str>) -> std::io::Result<(Child, PathBuf)> {
    let path = std::env::temp_dir().join(format!("vtd-{}.wav", std::process::id()));
    let mut cmd = recorder_command(mic_target);
    cmd.arg(&path).stdout(Stdio::null());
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
fn transcribe_server(socket: &PathBuf, wav_path: &PathBuf, prompt: Option<&str>, backend: Backend, timeout: &str) -> Result<String, String> {
    let (model, prompt_field, format) = match backend {
        Backend::Phonon => ("model=phonon-2", "hotwords=<-", "response_format=text"),
        Backend::Qwen => ("model=qwen3-asr", "prompt=<-", "response_format=json"),
        Backend::Whisper => unreachable!("whisper is not a socket backend"),
    };
    let mut command = Command::new("curl");
    command
        .args(["-q", "--noproxy", "*", "-sS", "--fail"])
        .arg("--max-time").arg(timeout)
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
        return Err(format!("curl exited with {:?}", output.status));
    }
    if backend == Backend::Qwen {
        qwen_text(&output.stdout)
    } else {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

pub(crate) fn transcribe_qwen_clip(socket: &PathBuf, path: &PathBuf, prompt: &str, final_segment: bool) -> Result<String, String> {
    const NEUTRAL: &str = "Transcribe the speech faithfully.";
    let timeout = if final_segment { "20" } else { "2" };
    let text = transcribe_server(socket, path, Some(prompt), Backend::Qwen, timeout)?;
    if final_segment && text.is_empty() && prompt != NEUTRAL {
        transcribe_server(socket, path, Some(NEUTRAL), Backend::Qwen, timeout)
    } else {
        Ok(text)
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

    #[test]
    fn typing_tool_receives_literal_transcript_only_on_stdin() {
        let mut tool = std::process::Command::new("/bin/sh");
        tool.args(["-ec", r#"
            [ "$#" -eq 7 ]
            [ "$*" = "type --key-delay 2 --key-hold 5 --file -" ]
            [ "$(cat)" = 'Česky — literal \n and \t' ]
        "#, "vtd-test"]);
        let status = super::run_typing_tool(tool, 2, 5, r"Česky — literal \n and \t").unwrap();
        assert!(status.success());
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
        return match transcribe_server(&cfg.qwen_socket, wav_path, config::qwen_prompt().as_deref(), Backend::Qwen, "30") {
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
        match transcribe_server(&cfg.phonon_socket, wav_path, prompt.as_deref(), Backend::Phonon, "30") {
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

fn type_text(cfg: &Config, text: &str) {
    if text.is_empty() {
        return;
    }

    let status = run_typing_tool(Command::new("ydotool"), cfg.key_delay_ms, cfg.key_hold_ms, text);

    match status {
        Ok(s) if s.success() => {}
        Ok(s) => eprintln!("vtd: ydotool exited with {:?}", s),
        Err(e) => eprintln!("vtd: failed to run ydotool: {e}"),
    }
}

pub fn run_typing_tool(
    mut tool: Command,
    delay: u32,
    hold: u32,
    text: &str,
) -> std::io::Result<std::process::ExitStatus> {
    let mut child = tool.arg("type")
        .arg("--key-delay").arg(delay.to_string())
        .arg("--key-hold").arg(hold.to_string())
        .args(["--file", "-"])
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn()?;
    // Stdin keeps dictation out of process arguments and types backslashes literally.
    let written = child.stdin.take().unwrap().write_all(text.as_bytes());
    let status = child.wait()?;
    written.map(|()| status)
}
