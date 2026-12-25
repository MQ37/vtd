//! `vtd config`: interactive settings for this machine.
//!
//! VTD reads its settings from the service environment, so the screen edits one systemd
//! drop-in that sorts after any others. The service file and hand-made drop-ins stay as they are.

use crate::config;
use crate::daemon::run_typing_tool;
use crate::install::{env_line, run_systemctl};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DROP_IN: &str = "zz-vtd-settings.conf";
const LOCAL_UNIT: &str = "vtd.service";
const REMOTE_UNIT: &str = "vtd-remote-client.service";
/// More than 34 different characters: enough to expose an application using the wrong layout.
const SAMPLE: &str = "The quick brown fox jumps over the lazy dog. I SAID: \"KEEP [BOTH] speeds\" - it's 0123456789!";
const CZECH_SAMPLE: &str = " Příliš žluťoučký kůň.";

type Options = &'static [(&'static str, &'static str)];
const ON_OFF: Options = &[("1", "on"), ("0", "off")];
const BACKENDS: Options = &[("phonon", "phonon"), ("qwen", "qwen"), ("whisper", "whisper")];
const CHANNELS: Options = &[("mono", "mono mix"), ("left", "left"), ("right", "right")];
const TRIGGERS: Options = &[
    ("100", "Right Alt"), ("97", "Right Ctrl"), ("54", "Right Shift"), ("126", "Right Super"),
    ("127", "Menu"), ("70", "Scroll Lock"), ("119", "Pause"),
];

enum Kind {
    Ms,
    Choice(Options),
    Trigger,
    Mic,
    Text,
}

struct Setting {
    var: &'static str,
    label: &'static str,
    default: &'static str,
    kind: Kind,
    help: &'static str,
}

const fn setting(var: &'static str, label: &'static str, default: &'static str, kind: Kind, help: &'static str) -> Setting {
    Setting { var, label, default, kind, help }
}

const LOCAL: &[Setting] = &[
    setting("VTD_KEY_DELAY", "Gap between keys (ms)", "1", Kind::Ms, "Raise it if letters go missing. Press t to test."),
    setting("VTD_KEY_HOLD", "Key hold (ms)", "2", Kind::Ms, "How long each key stays down. Raise it if letters go missing."),
    setting("VTD_TRIGGER_KEY", "Push-to-talk key", "100", Kind::Trigger, "Hold to dictate. Enter: type any other Linux key code."),
    setting("VTD_MIC_TARGET", "Microphone", "", Kind::Mic, "Left/Right picks one; default follows the system."),
    setting("VTD_BACKEND", "Speech backend", "phonon", Kind::Choice(BACKENDS), "It must already be set up with vtd install."),
    setting("VTD_LIVE_PREVIEW", "Live preview", "0", Kind::Choice(ON_OFF), "Shows a draft while you speak (qwen only)."),
    setting("VTD_PREVIEW_LAYER_SHELL", "Preview as overlay", "0", Kind::Choice(ON_OFF), "For Hyprland and Sway. Off uses an X11 window (GNOME)."),
    setting("VTD_KEYBOARD_DEVICE", "Only this keyboard", "", Kind::Text, "Default: all keyboards. Otherwise a /dev/input/by-id/ path."),
    setting("VTD_QWEN_SOCKET", "Qwen socket", "", Kind::Text, "Default: the standard socket."),
    setting("VTD_WHISPER_BIN", "whisper-cli path", "", Kind::Text, "Default: the build made by scripts/build-whisper.sh."),
    setting("VTD_WHISPER_MODEL", "Whisper model file", "", Kind::Text, "Default: large-v3-turbo."),
    setting("VTD_WHISPER_LD_LIBRARY_PATH", "Whisper library path", "", Kind::Text, "Only for a non-standard ROCm install."),
];

const REMOTE: &[Setting] = &[
    setting("VTD_KEY_DELAY", "Gap between keys (ms)", "3", Kind::Ms, "Raise it if letters go missing. Press t to test."),
    setting("VTD_KEY_HOLD", "Key hold (ms)", "2", Kind::Ms, "How long each key stays down. Raise it if letters go missing."),
    setting("VTD_MIC_TARGET", "Microphone", "", Kind::Mic, "Left/Right picks one; default follows the system."),
    setting("VTD_REMOTE_CAPTURE_CHANNEL", "Microphone channel", "mono", Kind::Choice(CHANNELS), "Pick one side if the mixed microphones interfere."),
    setting("VTD_LIVE_PREVIEW", "Live preview", "1", Kind::Choice(ON_OFF), "Shows a draft while you speak."),
];

/// Split a list printed by `systemctl show`: space separated, quoted when needed.
fn split_words(line: &str) -> Vec<String> {
    let (mut words, mut word, mut quoted, mut chars) = (Vec::new(), String::new(), false, line.chars());
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' => word.extend(chars.next()),
            ' ' if !quoted => words.push(std::mem::take(&mut word)),
            _ => word.push(c),
        }
    }
    words.push(word);
    words.retain(|word| !word.is_empty());
    words
}

fn parse_environment(show: &str) -> BTreeMap<String, String> {
    let property = |name: &str| show.lines().find_map(|l| l.strip_prefix(name)).map(split_words).unwrap_or_default();
    let mut env: BTreeMap<_, _> = property("Environment=").iter()
        .filter_map(|word| word.split_once('=')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
    for name in property("UnsetEnvironment=") {
        env.remove(&name);
    }
    env
}

fn drop_in(settings: &[Setting], values: &[String]) -> String {
    let mut text = String::from("# Written by `vtd config`; delete this file to undo.\n[Service]\n");
    for (setting, value) in settings.iter().zip(values) {
        if value == setting.default {
            // Also clears a value set by the unit or an earlier drop-in.
            text.push_str(&format!("UnsetEnvironment={}\n", setting.var));
        } else {
            text.push_str(&env_line(setting.var, value));
        }
    }
    text
}

fn microphones() -> Vec<String> {
    let output = Command::new("pactl").args(["list", "short", "sources"]).stderr(Stdio::null()).output();
    let text = output.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.lines().filter_map(|l| l.split('\t').nth(1)).filter(|name| !name.ends_with(".monitor")).map(str::to_owned).collect()
}

fn stty(args: &[&str]) -> String {
    let output = Command::new("stty").args(args).stdin(Stdio::inherit()).output();
    output.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default()
}

struct Terminal(String);

impl Terminal {
    fn open() -> Self {
        let saved = stty(&["-g"]);
        // Reads return after 0.1 s without input.
        stty(&["raw", "-echo", "min", "0", "time", "1"]);
        print!("\x1b[?1049h\x1b[?25l");
        Terminal(saved)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        print!("\x1b[?25h\x1b[?1049l");
        let _ = io::stdout().flush();
        stty(&[&self.0]);
    }
}

struct Screen {
    unit: &'static str,
    settings: &'static [Setting],
    saved: Vec<String>,
    values: Vec<String>,
    mics: Vec<String>,
    row: usize,
    edit: Option<String>,
    message: String,
}

impl Screen {
    fn step(&mut self, forward: bool) {
        let value = &mut self.values[self.row];
        let options: Vec<&str> = match self.settings[self.row].kind {
            Kind::Ms => {
                let ms: u32 = value.parse().unwrap_or(0);
                *value = if forward { (ms + 1).min(200) } else { ms.saturating_sub(1) }.to_string();
                return;
            }
            Kind::Choice(list) => list.iter().map(|(value, _)| *value).collect(),
            Kind::Trigger => TRIGGERS.iter().map(|(value, _)| *value).collect(),
            Kind::Mic => std::iter::once("").chain(self.mics.iter().map(String::as_str)).collect(),
            Kind::Text => return,
        };
        let next = match options.iter().position(|option| option == value) {
            Some(at) if forward => (at + 1) % options.len(),
            Some(at) => (at + options.len() - 1) % options.len(),
            None => 0,
        };
        *value = options[next].to_owned();
    }

    fn finish_edit(&mut self, text: &str) {
        let setting = &self.settings[self.row];
        let text = text.trim();
        let valid = match setting.kind {
            Kind::Ms => text.parse::<u32>().is_ok_and(|ms| ms <= 200),
            Kind::Trigger => text.parse::<u16>().is_ok_and(|key| key > 0),
            Kind::Choice(list) => list.iter().any(|(value, _)| *value == text),
            Kind::Mic | Kind::Text => true,
        };
        if valid {
            self.values[self.row] = text.to_owned();
        } else if text.is_empty() {
            self.values[self.row] = setting.default.to_owned();
        } else {
            self.message = format!("{text:?} is not valid here; kept the old value.");
        }
    }

    fn shown(&self, at: usize) -> String {
        let value = &self.values[at];
        let name = |list: Options| list.iter().find(|(v, _)| v == value).map(|(_, name)| (*name).to_owned());
        match self.settings[at].kind {
            Kind::Choice(list) => name(list).unwrap_or_else(|| value.clone()),
            Kind::Trigger => name(TRIGGERS).unwrap_or_else(|| format!("key code {value}")),
            _ if value.is_empty() => "default".to_owned(),
            _ => value.clone(),
        }
    }

    fn draw(&self) {
        const DIM: &str = "\x1b[2m";
        let width = stty(&["size"]).split(' ').nth(1).and_then(|w| w.parse().ok()).filter(|w| *w > 0).unwrap_or(80);
        let mut body = String::from("\x1b[H");
        let mut line = |style: &str, text: &str| {
            body.push_str(style);
            body.extend(text.chars().take(width));
            body.push_str("\x1b[0m\x1b[K\r\n");
        };
        line("\x1b[1m", &format!(" VTD settings on this machine ({})", self.unit));
        line("", "");
        for (at, setting) in self.settings.iter().enumerate() {
            let selected = at == self.row;
            let value = match &self.edit {
                Some(text) if selected => format!("{text}_"),
                _ => self.shown(at),
            };
            let mark = if selected { ">" } else { " " };
            let changed = if self.values[at] == self.saved[at] { "" } else { " *" };
            line(if selected { "\x1b[1;36m" } else { "" }, &format!(" {mark} {:<24}{value}{changed}", setting.label));
        }
        line("", "");
        line(DIM, &format!("   {}", self.settings[self.row].help));
        if self.edit.is_some() {
            line(DIM, "   Enter keep   Esc cancel   (empty = default)");
        } else {
            line(DIM, "   Up/Down move   Left/Right change   Enter type a value");
            line(DIM, "   t test typing   d default   s save and restart   q quit");
        }
        line("", "");
        for text in self.message.lines() {
            line("", &format!(" {text}"));
        }
        print!("{body}\x1b[J");
        let _ = io::stdout().flush();
    }

    fn milliseconds(&self, var: &str) -> u32 {
        self.settings.iter().zip(&self.values).find(|(s, _)| s.var == var).and_then(|(_, v)| v.parse().ok()).unwrap_or(0)
    }

    /// Types a sample into this very terminal with the values on screen and compares what arrives.
    fn test_typing(&mut self) {
        let (delay, hold) = (self.milliseconds("VTD_KEY_DELAY"), self.milliseconds("VTD_KEY_HOLD"));
        let remote = self.unit == REMOTE_UNIT;
        let sample = if remote { format!("{SAMPLE}{CZECH_SAMPLE}") } else { SAMPLE.to_owned() };
        self.message = "Testing: keep this window focused, hands off the keyboard...".to_owned();
        self.draw();
        std::thread::sleep(Duration::from_millis(400));
        let text = sample.clone();
        let typing = std::thread::spawn(move || {
            if !remote {
                return run_typing_tool(Command::new("ydotool"), delay, hold, &text);
            }
            let mut child = Command::new("/usr/bin/python3").args(["-I", "-S"])
                .arg(config::home_dir().join(".local/lib/vtd-remote/typer.py"))
                .args([delay.to_string(), hold.to_string()])
                .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
            let written = child.stdin.take().unwrap().write_all(text.as_bytes());
            let status = child.wait()?;
            written.map(|()| status)
        });
        let (mut got, mut last) = (Vec::new(), Instant::now());
        while !typing.is_finished() || last.elapsed() < Duration::from_millis(700) {
            let mut buffer = [0; 1024];
            let size = io::stdin().lock().read(&mut buffer).unwrap_or(0);
            got.extend_from_slice(&buffer[..size]);
            if size > 0 || !typing.is_finished() {
                last = Instant::now();
            }
        }
        let got: String = String::from_utf8_lossy(&got).chars().map(|c| if c.is_control() { '?' } else { c }).collect();
        self.message = match typing.join() {
            Ok(Ok(status)) if !status.success() => format!("The typing tool failed ({status})."),
            Ok(Ok(_)) if got == sample => format!("Test passed: all {} characters arrived exactly.", sample.chars().count()),
            Ok(Ok(_)) if got.is_empty() => "Nothing arrived. Was another window focused?".to_owned(),
            Ok(Ok(_)) => format!("Test FAILED. Raise the gap and hold, then test again.\nsent: {sample}\ngot:  {got}"),
            Ok(Err(error)) => format!("The typing tool did not start: {error}"),
            Err(_) => "The typing test crashed.".to_owned(),
        };
    }

    fn save(&mut self) {
        let dir = config::systemd_user_dir().join(format!("{}.d", self.unit));
        let written = fs::create_dir_all(&dir)
            .and_then(|()| fs::write(dir.join(DROP_IN), drop_in(self.settings, &self.values)));
        if let Err(error) = written {
            self.message = format!("Not saved: {error}");
            return;
        }
        self.saved = self.values.clone();
        self.message = if run_systemctl(&["daemon-reload"]) && run_systemctl(&["restart", self.unit]) {
            "Saved. Dictation restarted with the new settings.".to_owned()
        } else {
            format!("Saved, but the service did not restart. See: journalctl --user -u {} -e", self.unit)
        };
    }
}

fn fail(message: &str) -> ! {
    eprintln!("vtd: {message}");
    std::process::exit(1);
}

pub fn run() {
    let dir = config::systemd_user_dir();
    let (unit, settings) = if dir.join(LOCAL_UNIT).is_file() {
        (LOCAL_UNIT, LOCAL)
    } else if dir.join(REMOTE_UNIT).is_file() {
        (REMOTE_UNIT, REMOTE)
    } else {
        fail(&format!("dictation is not installed for this user (no {LOCAL_UNIT} or {REMOTE_UNIT})"));
    };
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        fail("`vtd config` needs a terminal");
    }
    let show = Command::new("systemctl").args(["--user", "show", unit, "-p", "Environment", "-p", "UnsetEnvironment"]).output();
    let env = match show {
        Ok(output) if output.status.success() => parse_environment(&String::from_utf8_lossy(&output.stdout)),
        _ => fail(&format!("could not read the current settings of {unit}")),
    };
    let values: Vec<String> = settings.iter().map(|s| env.get(s.var).map_or(s.default, String::as_str).to_owned()).collect();
    let mut screen = Screen {
        unit, settings, saved: values.clone(), values, mics: microphones(), row: 0, edit: None, message: String::new(),
    };
    let _terminal = Terminal::open();
    let mut quitting = false;
    screen.draw();
    loop {
        let mut buffer = [0; 256];
        let size = match io::stdin().lock().read(&mut buffer) {
            Ok(0) => continue,
            Ok(size) => size,
            Err(_) => return,
        };
        let key = &buffer[..size];
        if let Some(mut text) = screen.edit.take() {
            match key {
                b"\r" | b"\n" => screen.finish_edit(&text),
                b"\x1b" | b"\x03" => {}
                b"\x7f" | b"\x08" => {
                    text.pop();
                    screen.edit = Some(text);
                }
                _ => {
                    if key[0] != 0x1b {
                        text.extend(String::from_utf8_lossy(key).chars().filter(|c| !c.is_control()));
                    }
                    screen.edit = Some(text);
                }
            }
            screen.draw();
            continue;
        }
        screen.message.clear();
        let confirmed = std::mem::take(&mut quitting);
        match key {
            b"\x1b[A" | b"\x1bOA" | b"k" => screen.row = (screen.row + settings.len() - 1) % settings.len(),
            b"\x1b[B" | b"\x1bOB" | b"j" => screen.row = (screen.row + 1) % settings.len(),
            b"\x1b[C" | b"\x1bOC" | b"l" => screen.step(true),
            b"\x1b[D" | b"\x1bOD" | b"h" => screen.step(false),
            b"\r" | b"\n" => screen.edit = Some(screen.values[screen.row].clone()),
            b"d" => screen.values[screen.row] = settings[screen.row].default.to_owned(),
            b"t" => screen.test_typing(),
            b"s" => screen.save(),
            b"q" | b"\x03" | b"\x1b" => {
                if confirmed || screen.values == screen.saved {
                    return;
                }
                quitting = true;
                screen.message = "Changes marked * are not saved: s saves, q again discards them.".to_owned();
            }
            _ => {}
        }
        screen.draw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_quoted_values_and_respects_unset() {
        let env = parse_environment("Environment=VTD_BACKEND=qwen \"VTD_MIC_TARGET=my \\\"best\\\" mic\" VTD_KEY_HOLD=9\nUnsetEnvironment=VTD_KEY_HOLD\n");
        assert_eq!(env["VTD_BACKEND"], "qwen");
        assert_eq!(env["VTD_MIC_TARGET"], "my \"best\" mic");
        assert!(!env.contains_key("VTD_KEY_HOLD"));
    }

    #[test]
    fn drop_in_sets_changes_and_clears_values_back_to_default() {
        let mut values: Vec<String> = REMOTE.iter().map(|s| s.default.to_owned()).collect();
        values[0] = "8".to_owned();
        let text = drop_in(REMOTE, &values);
        assert!(text.contains("\nEnvironment=\"VTD_KEY_DELAY=8\"\n"));
        assert!(text.contains("\nUnsetEnvironment=VTD_REMOTE_CAPTURE_CHANNEL\n"));
        assert!(!text.contains("UnsetEnvironment=VTD_KEY_DELAY"));
    }
}
