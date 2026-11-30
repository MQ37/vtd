use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const EVENT_SIZE: usize = 24; // 64-bit Linux input_event
const O_NONBLOCK: i32 = 0x800;

/// Physical keyboard interfaces advertising the configured trigger. Do not
/// watch virtual injection devices: that could trigger dictation recursively.
pub fn autodetect(trigger_key: u16) -> io::Result<Vec<PathBuf>> {
    let contents = std::fs::read_to_string("/proc/bus/input/devices")?;
    Ok(select_devices(&contents, trigger_key))
}

fn select_devices(contents: &str, trigger_key: u16) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for block in contents.split("\n\n") {
        let lines: Vec<_> = block.lines().collect();
        if lines.iter().any(|l| l.starts_with("S: Sysfs=/devices/virtual/")) {
            continue;
        }
        let handlers = lines.iter().find_map(|l| l.strip_prefix("H: Handlers="));
        let keys = lines.iter().find_map(|l| l.strip_prefix("B: KEY="));
        let Some(handlers) = handlers else { continue };
        if !handlers.split_whitespace().any(|h| h == "kbd") {
            continue;
        }
        let has_trigger = keys.and_then(|bits| {
            bits.split_whitespace().rev().nth(usize::from(trigger_key) / 64)
                .and_then(|word| u64::from_str_radix(word, 16).ok())
        }).is_some_and(|word| word & (1u64 << (trigger_key % 64)) != 0);
        if !has_trigger {
            continue;
        }
        if let Some(event) = handlers.split_whitespace().find(|h| {
            h.strip_prefix("event").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        }) {
            let path = PathBuf::from("/dev/input").join(event);
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

#[derive(Default)]
struct Watcher {
    devices: BTreeMap<PathBuf, File>,
}

impl Watcher {
    fn reconcile(&mut self, paths: &[PathBuf]) {
        self.devices.retain(|path, _| paths.contains(path));
        for path in paths {
            if self.devices.contains_key(path) {
                continue;
            }
            match OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path) {
                Ok(file) => {
                    eprintln!("vtd: watching keyboard {:?}", path);
                    self.devices.insert(path.clone(), file);
                }
                Err(error) => eprintln!("vtd: cannot open keyboard {:?}: {error}", path),
            }
        }
    }

    fn poll(&mut self, trigger_key: u16, mut pulse: impl FnMut()) {
        self.devices.retain(|path, file| {
            match read_events(file, trigger_key, &mut pulse) {
                Ok(()) => true,
                Err(error) => {
                    eprintln!("vtd: keyboard disconnected {:?}: {error}", path);
                    false
                }
            }
        });
    }
}

// A bounded batch prevents a noisy device starving other keyboards or rescan.
fn read_events(reader: &mut impl Read, trigger_key: u16, mut pulse: impl FnMut()) -> io::Result<()> {
    let mut buf = [0u8; EVENT_SIZE];
    for _ in 0..64 {
        match reader.read(&mut buf) {
            Ok(EVENT_SIZE) => {
                let ev_type = u16::from_ne_bytes([buf[16], buf[17]]);
                let code = u16::from_ne_bytes([buf[18], buf[19]]);
                if ev_type == 1 && code == trigger_key {
                    pulse();
                }
            }
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Reconcile once a second so USB disconnects/reconnects need no restart.
/// An explicit override preserves the existing single-device behavior.
pub fn watch(device: Option<PathBuf>, trigger_key: u16, mut pulse: impl FnMut()) {
    let mut watcher = Watcher::default();
    let mut rescan = Instant::now();
    loop {
        if Instant::now() >= rescan {
            let paths = match &device {
                Some(path) => Ok(vec![path.clone()]),
                None => autodetect(trigger_key),
            };
            match paths {
                Ok(paths) => watcher.reconcile(&paths),
                Err(error) => eprintln!("vtd: keyboard discovery failed: {error}"),
            }
            rescan = Instant::now() + Duration::from_secs(1);
        }
        watcher.poll(trigger_key, &mut pulse);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICES: &str = "N: Name=\"AT Translated Set 2 keyboard\"\nS: Sysfs=/devices/platform/i8042/input/input2\nH: Handlers=sysrq kbd event2 leds\nB: KEY=1000000000 0\n\nN: Name=\"Keychron Keychron Q3\"\nS: Sysfs=/devices/pci/usb/input31\nH: Handlers=sysrq kbd event19 leds\nB: KEY=1000000000 0\n\nN: Name=\"Keychron Keychron Q3 Keyboard\"\nS: Sysfs=/devices/pci/usb/input35\nH: Handlers=sysrq kbd event23 leds\nB: KEY=1000000000 0\n\nN: Name=\"ydotoold virtual device\"\nS: Sysfs=/devices/virtual/input/input20\nH: Handlers=sysrq kbd event16\nB: KEY=1000000000 0\n\nN: Name=\"Keychron System Control\"\nS: Sysfs=/devices/pci/usb/input33\nH: Handlers=kbd event21\nB: KEY=c000 0\n";

    #[test]
    fn discovers_laptop_and_both_external_keyboard_interfaces() {
        assert_eq!(select_devices(DEVICES, 100), vec![
            PathBuf::from("/dev/input/event2"),
            PathBuf::from("/dev/input/event19"),
            PathBuf::from("/dev/input/event23"),
        ]);
    }

    #[test]
    fn discovery_updates_after_unplug_and_reconnect() {
        let laptop = DEVICES.split("\n\n").next().unwrap();
        assert_eq!(select_devices(laptop, 100), vec![PathBuf::from("/dev/input/event2")]);
        let reconnected = DEVICES.replace("event19", "event27");
        assert!(select_devices(&reconnected, 100).contains(&PathBuf::from("/dev/input/event27")));
        assert!(select_devices("", 100).is_empty());
    }

    #[test]
    fn requires_trigger_capability_and_excludes_virtual_devices() {
        assert!(select_devices(DEVICES, 99).is_empty());
        let virtual_only = DEVICES.split("\n\n").nth(3).unwrap();
        assert!(select_devices(virtual_only, 100).is_empty());
    }
    fn event(code: u16, value: i32) -> [u8; EVENT_SIZE] {
        let mut bytes = [0u8; EVENT_SIZE];
        bytes[16..18].copy_from_slice(&1u16.to_ne_bytes());
        bytes[18..20].copy_from_slice(&code.to_ne_bytes());
        bytes[20..24].copy_from_slice(&value.to_ne_bytes());
        bytes
    }

    fn attach(watcher: &mut Watcher, path: &str) -> std::os::unix::net::UnixStream {
        use std::os::fd::OwnedFd;
        let (reader, writer) = std::os::unix::net::UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        watcher.devices.insert(PathBuf::from(path), File::from(OwnedFd::from(reader)));
        writer
    }

    #[test]
    fn both_readers_deliver_trigger_events_and_survive_external_disconnect() {
        use std::io::Write;
        let mut watcher = Watcher::default();
        let mut laptop = attach(&mut watcher, "laptop");
        let mut external = attach(&mut watcher, "external");
        laptop.write_all(&event(100, 1)).unwrap();
        external.write_all(&event(100, 0)).unwrap();
        external.write_all(&event(30, 1)).unwrap();
        let mut pulses = 0;
        watcher.poll(100, || pulses += 1);
        assert_eq!(pulses, 2);
        assert_eq!(watcher.devices.len(), 2);
        drop(external);
        laptop.write_all(&event(100, 0)).unwrap();
        watcher.poll(100, || pulses += 1);
        assert_eq!(pulses, 3);
        assert_eq!(watcher.devices.len(), 1);
        let mut reconnected = attach(&mut watcher, "external-new-event-number");
        reconnected.write_all(&event(100, 1)).unwrap();
        watcher.poll(100, || pulses += 1);
        assert_eq!(pulses, 4);
        watcher.reconcile(&[PathBuf::from("laptop")]);
        assert_eq!(watcher.devices.len(), 1);
    }

    #[test]
    fn batches_are_bounded_and_non_trigger_keys_do_not_fire() {
        use std::io::Write;
        let (mut reader, mut writer) = std::os::unix::net::UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        let mut bytes = Vec::new();
        for _ in 0..65 { bytes.extend_from_slice(&event(100, 1)); }
        writer.write_all(&bytes).unwrap();
        let mut pulses = 0;
        read_events(&mut reader, 100, || pulses += 1).unwrap();
        assert_eq!(pulses, 64);
        read_events(&mut reader, 100, || pulses += 1).unwrap();
        assert_eq!(pulses, 65);
        writer.write_all(&event(30, 1)).unwrap();
        read_events(&mut reader, 100, || pulses += 1).unwrap();
        assert_eq!(pulses, 65);
    }

}
