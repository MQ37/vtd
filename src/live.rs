use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BYTES_PER_SECOND: usize = 32_000;
const UPDATE: usize = 2 * BYTES_PER_SECOND;
const SEGMENT: usize = 12 * BYTES_PER_SECOND;
const LIMIT: usize = 600 * BYTES_PER_SECOND;
const MINIMUM: usize = BYTES_PER_SECOND * 3 / 10;
const NEUTRAL: &str = "Transcribe the speech faithfully.";

#[derive(Default)]
struct Input {
    ready: Condvar,
    data: Mutex<Audio>,
}

#[derive(Default)]
struct Audio {
    pcm: Vec<u8>,
    done: bool,
}

impl Input {
    fn append(&self, pcm: &[u8]) {
        let mut data = self.data.lock().unwrap();
        let remaining = LIMIT - data.pcm.len();
        data.pcm.extend_from_slice(&pcm[..pcm.len().min(remaining)]);
        self.ready.notify_one();
    }

    fn finish(&self) {
        self.data.lock().unwrap().done = true;
        self.ready.notify_one();
    }
}

fn amplitude(pcm: &[u8]) -> impl Iterator<Item = u32> + '_ {
    pcm.chunks_exact(2)
        .map(|pair| u32::from(i16::from_le_bytes([pair[0], pair[1]]).unsigned_abs()))
}

fn segment_cut(pcm: &[u8]) -> usize {
    const BLOCK: usize = BYTES_PER_SECOND / 20;
    // Search backwards so equal-energy candidates prefer the latest cut.
    (SEGMENT - UPDATE..SEGMENT).step_by(BLOCK).rev()
        .min_by_key(|&at| amplitude(&pcm[at - BLOCK..at + BLOCK]).sum::<u32>())
        .unwrap()
}

fn append_text(text: &mut String, segment: &str) {
    if !segment.is_empty() {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(segment);
    }
}

fn decode_live(
    input: &Input,
    mut decode: impl FnMut(&[u8], bool) -> Result<String, String>,
    mut preview: impl FnMut(&str, &str),
) -> Result<String, String> {
    let mut pcm = Vec::new();
    let mut committed = String::new();
    let mut start = 0;
    let mut next = UPDATE;
    loop {
        let data = input.ready.wait_while(input.data.lock().unwrap(), |data| {
            !data.done && data.pcm.len() < next
        }).unwrap();
        let available = data.pcm.len() & !1;
        if available < MINIMUM || available == start {
            return Ok(committed);
        }
        let full = available - start >= SEGMENT;
        let end = if full { start + segment_cut(&data.pcm[start..start + SEGMENT]) } else { available };
        let final_segment = full || data.done;
        let last = data.done && !full;
        pcm.clear();
        pcm.extend_from_slice(&data.pcm[start..end]);
        drop(data);

        let text = if amplitude(&pcm).any(|sample| sample >= 64) {
            decode(&pcm, final_segment)
        } else {
            Ok(String::new())
        };
        if final_segment {
            append_text(&mut committed, text?.trim());
            start = end;
            next = start + UPDATE;
            if last {
                return Ok(committed);
            }
            preview(&committed, "");
        } else {
            if let Ok(text) = text {
                preview(&committed, text.trim());
            }
            // Wake at the segment bound even if audio arrived during inference.
            next = (end + UPDATE).min(start + SEGMENT);
        }
    }
}

struct Wav {
    path: PathBuf,
    file: File,
}

impl Wav {
    fn open() -> io::Result<Self> {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?;
        let id = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();
        let path = PathBuf::from(dir).join(format!("vtd-live-{}-{id}.wav", std::process::id()));
        let file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        Ok(Self { path, file })
    }

    fn write(&mut self, pcm: &[u8]) -> io::Result<()> {
        use std::io::Seek;
        let len = pcm.len() as u32;
        self.file.rewind()?;
        self.file.write_all(b"RIFF")?;
        self.file.write_all(&(36 + len).to_le_bytes())?;
        self.file.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data")?;
        self.file.write_all(&len.to_le_bytes())?;
        self.file.write_all(pcm)?;
        self.file.set_len(44 + u64::from(len))
    }
}

impl Drop for Wav {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

struct Preview {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl Preview {
    fn start() -> io::Result<Self> {
        let mut command = Command::new("/usr/bin/python3");
        command.args(["-I", "-c", include_str!("preview.py")]);
        if std::env::var("VTD_PREVIEW_LAYER_SHELL").as_deref() == Ok("1") {
            command
                .arg("--layer-shell")
                .env("GDK_BACKEND", "wayland")
                .env("LD_PRELOAD", "libgtk4-layer-shell.so.0");
        } else {
            command.env("GDK_BACKEND", "x11");
        }
        let mut child = command
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        let stdin = child.stdin.take().filter(|stdin| {
            unsafe extern "C" {
                fn fcntl(fd: i32, cmd: i32, ...) -> i32;
            }
            // Linux F_SETFL/O_NONBLOCK. A stalled popup must not block ASR.
            unsafe { fcntl(stdin.as_raw_fd(), 4, 0x800_i32) == 0 }
        });
        Ok(Self { child, stdin })
    }

    fn update(&mut self, committed: &str, draft: &str) {
        let mut line = [draft, committed].into_iter()
            .flat_map(|text| text.split_whitespace().rev()).take(42)
            .collect::<Vec<_>>();
        line.reverse();
        let mut text: String = line.join(" ").chars().take(350).collect();
        text.push('\n');
        if let Some(stdin) = &mut self.stdin {
            // Under PIPE_BUF: the whole line is written or the draft is dropped.
            if let Err(error) = stdin.write(text.as_bytes()) {
                if error.kind() != io::ErrorKind::WouldBlock {
                    self.stdin.take();
                }
            }
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) struct Recording {
    pub(crate) recorder: Child,
    capture: JoinHandle<io::Result<()>>,
    decode: JoinHandle<Result<String, String>>,
}

impl Recording {
    pub(crate) fn start(mut command: Command, socket: PathBuf, prompt: Option<String>) -> io::Result<Self> {
        let mut wav = Wav::open()?;
        let mut recorder = command.args(["--raw", "--format", "s16", "--sample-count"])
            .arg((LIMIT / 2).to_string()).arg("-")
            .stdout(Stdio::piped()).spawn()?;
        let mut stdout = recorder.stdout.take().unwrap();
        let input = Arc::new(Input::default());
        let source = Arc::clone(&input);
        let capture = thread::spawn(move || {
            let result = (|| {
                let mut buf = [0; 8192];
                loop {
                    let n = stdout.read(&mut buf)?;
                    if n == 0 { return Ok(()); }
                    source.append(&buf[..n]);
                }
            })();
            source.finish();
            result
        });
        let decode = thread::spawn(move || {
            let mut preview = Preview::start().ok();
            let mut transcribe = |pcm: &[u8], final_segment| {
                wav.write(pcm).map_err(|e| e.to_string())?;
                super::daemon::transcribe_qwen_clip(&socket, &wav.path, prompt.as_deref().unwrap_or(NEUTRAL), final_segment)
            };
            let mut result = decode_live(&input, &mut transcribe, |committed, draft| {
                if let Some(preview) = &mut preview {
                    preview.update(committed, draft);
                }
            });
            for delay in [0, 3, 6] {
                if result.is_ok() { break; }
                // No text has reached the app: decode the whole recording again, segment by segment.
                drop(input.ready.wait_while(input.data.lock().unwrap(), |data| !data.done).unwrap());
                thread::sleep(Duration::from_secs(delay));
                result = decode_live(&input, &mut transcribe, |_, _| {});
            }
            result
        });
        Ok(Self { recorder, capture, decode })
    }

    pub(crate) fn finish(self, stop: impl FnOnce(Child)) -> Result<String, String> {
        stop(self.recorder);
        let capture = self.capture.join();
        let decode = self.decode.join();
        capture.map_err(|_| "live audio reader stopped unexpectedly".to_owned())?
            .map_err(|e| e.to_string())?;
        decode.map_err(|_| "live decoder stopped unexpectedly".to_owned())?
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
