use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    Phonon,
    Qwen,
    Whisper,
}

impl Backend {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "phonon" => Some(Self::Phonon),
            "qwen" => Some(Self::Qwen),
            "whisper" => Some(Self::Whisper),
            _ => None,
        }
    }
}

pub struct Config {
    pub backend: Backend,
    pub keyboard_device: Option<PathBuf>,
    pub mic_target: Option<String>,
    pub whisper_bin: PathBuf,
    pub whisper_model: PathBuf,
    pub whisper_ld_library_path: Option<String>,
    pub phonon_socket: PathBuf,
    pub qwen_socket: PathBuf,
    pub trigger_key: u16,
    pub key_delay_ms: u32,
    pub key_hold_ms: u32,
}

/// `VTD_BACKEND` (phonon unless explicitly set); also the default for `vtd install`.
pub fn backend_from_env() -> Backend {
    let Ok(value) = std::env::var("VTD_BACKEND") else { return Backend::Phonon };
    Backend::from_name(&value).unwrap_or_else(|| {
        eprintln!("vtd: unknown VTD_BACKEND {value:?} (expected phonon, qwen, or whisper)");
        std::process::exit(1);
    })
}

impl Config {
    pub fn from_env() -> Self {
        Config {
            backend: backend_from_env(),
            keyboard_device: std::env::var("VTD_KEYBOARD_DEVICE").ok().map(PathBuf::from),
            mic_target: std::env::var("VTD_MIC_TARGET").ok(),
            whisper_bin: std::env::var("VTD_WHISPER_BIN")
                .map(PathBuf::from)
                .unwrap_or_else(|_| data_dir().join("whisper.cpp/build/bin/whisper-cli")),
            whisper_model: std::env::var("VTD_WHISPER_MODEL")
                .map(PathBuf::from)
                .unwrap_or_else(|_| models_dir().join("ggml-large-v3-turbo.bin")),
            whisper_ld_library_path: std::env::var("VTD_WHISPER_LD_LIBRARY_PATH").ok(),
            phonon_socket: std::env::var("VTD_PHONON_SOCKET")
                .map(PathBuf::from)
                .unwrap_or_else(|_| default_phonon_socket()),
            qwen_socket: std::env::var_os("VTD_QWEN_SOCKET").map(PathBuf::from)
                .unwrap_or_else(default_qwen_socket),
            trigger_key: std::env::var("VTD_TRIGGER_KEY")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(KEY_RIGHTALT),
            key_delay_ms: env_u32("VTD_KEY_DELAY", DEFAULT_KEY_DELAY_MS),
            key_hold_ms: env_u32("VTD_KEY_HOLD", DEFAULT_KEY_HOLD_MS),
        }
    }
}

/// Where the sandboxed Phonon server listens: `$XDG_RUNTIME_DIR/vtd/phonon.sock`
/// (RAM-backed, owner-only), matching the systemd unit's `%t/vtd`.
pub fn default_phonon_socket() -> PathBuf {
    runtime_dir().join("vtd/phonon.sock")
}

pub fn default_qwen_socket() -> PathBuf {
    runtime_dir().join("vtd-qwen/asr.sock")
}

fn runtime_dir() -> PathBuf {
    std::env::var("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|_| {
        use std::os::unix::fs::MetadataExt;
        let uid = std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0);
        PathBuf::from(format!("/run/user/{uid}"))
    })
}

/// ydotool's own defaults are 20 ms delay + 20 ms hold per key (~25 chars/s); these are
/// ~4x faster while staying conservative enough for terminals, browsers and Electron apps.
const DEFAULT_KEY_DELAY_MS: u32 = 5;
const DEFAULT_KEY_HOLD_MS: u32 = 5;

fn env_u32(name: &str, default: u32) -> u32 {
    match std::env::var(name) {
        Ok(v) => v.parse().unwrap_or_else(|_| {
            eprintln!("vtd: ignoring invalid {name}={v:?} (expected milliseconds), using {default}");
            default
        }),
        Err(_) => default,
    }
}

/// KEY_RIGHTALT from linux/input-event-codes.h
pub const KEY_RIGHTALT: u16 = 100;

pub fn home_dir() -> PathBuf {
    std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/"))
}

/// XDG data dir for vtd's own files (whisper.cpp checkout + build, models).
pub fn data_dir() -> PathBuf {
    std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home_dir().join(".local/share"))
        .join("vtd")
}

pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}

fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home_dir().join(".config"))
}

pub fn systemd_user_dir() -> PathBuf {
    config_home().join("systemd/user")
}

/// A bad optional configuration must not interrupt dictation.
pub fn transcription_prompt() -> Option<String> {
    let path = config_home().join("vtd/config");
    read_prompt(&path).unwrap_or_else(|err| {
        eprintln!("vtd: ignoring transcription prompt from {path:?}: {err}");
        None
    })
}

/// Keep Qwen's free-form context separate from the existing Phonon/Whisper prompt.
pub fn qwen_prompt() -> Option<String> {
    let path = config_home().join("vtd/qwen-prompt.txt");
    match read_small_text(&path) {
        Ok(text) => {
            let prompt = text.trim();
            (!prompt.is_empty()).then(|| prompt.to_owned())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => transcription_prompt(),
        Err(err) => {
            eprintln!("vtd: ignoring Qwen transcription prompt from {path:?}: {err}");
            None
        }
    }
}

fn read_prompt(config: &Path) -> io::Result<Option<String>> {
    let settings = match read_small_text(config) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut prompt_file = None;
    for (index, line) in settings.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once('=').map(|(key, value)| (key.trim(), value.trim())) {
            Some(("prompt_file", value)) if !value.is_empty() && prompt_file.is_none() => {
                prompt_file = Some(value);
            }
            _ => return Err(io::Error::new(io::ErrorKind::InvalidData,
                format!("expected a single prompt_file setting (line {})", index + 1))),
        }
    }
    let Some(file) = prompt_file else { return Ok(None) };
    let path = config.parent().unwrap_or_else(|| Path::new("")).join(file);
    let text = read_small_text(&path)?;
    let prompt = text.trim();
    Ok((!prompt.is_empty()).then(|| prompt.to_owned()))
}

fn read_small_text(path: &Path) -> io::Result<String> {
    const LIMIT: u64 = 16 * 1024;
    const O_NONBLOCK: i32 = 0x800; // Opening a FIFO must not stall dictation.
    let file = std::fs::OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a regular file"));
    }
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT || text.contains('\0') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected UTF-8 text up to 16 KiB with no NUL bytes"));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_config_is_optional_and_resolves_relative_to_itself() {
        let dir = std::env::temp_dir().join(format!("vtd-prompt-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let config = dir.join("config");
        assert_eq!(read_prompt(&config).unwrap(), None);
        std::fs::write(&config, "# private settings\nprompt_file = custom terms.txt\n").unwrap();
        let prompt_path = dir.join("custom terms.txt");
        std::fs::write(&prompt_path, "  Quillon, Ada Lovelace\n").unwrap();
        assert_eq!(read_prompt(&config).unwrap().as_deref(), Some("Quillon, Ada Lovelace"));
        std::fs::write(&prompt_path, "\n ").unwrap();
        assert_eq!(read_prompt(&config).unwrap(), None);
        std::fs::write(&prompt_path, "a".repeat(16 * 1024 + 1)).unwrap();
        assert!(read_prompt(&config).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
