# Multi-keyboard validation

The keyboard watcher now opens all physical keyboard interfaces advertising the configured trigger, excludes virtual input injection, and rescans once per second. `VTD_KEYBOARD_DEVICE` remains a single-device override.

## Automated checks

Built offline in rootless `docker.io/library/rust:1-bookworm` (image ID `088dd1e971d84149aa63e827761d18af35257bcd7441a9f44378f6f4e8575f3c`), with read-only source/root filesystem, no network, dropped capabilities, no-new-privileges, bounded CPU/memory/PIDs and RAM-only build output.

- The previous single-device selection policy failed the new multi-interface/reconnect/capability assertions.
- `cargo test --offline --locked`: 12 passed, including five keyboard tests.
- Socket-backed nonblocking event readers deliver trigger pulses from both devices, ignore other keys, retain the laptop reader when the external reader closes, and accept a replacement reader.
- Discovery fixtures cover the laptop, both Keychron keyboard interfaces, changed event numbers, an empty inventory, capability filtering and virtual-device exclusion.
- Bounded batches prevent one busy reader starving others.
- `cargo build --offline --locked --release` and the built binary's `--help` succeeded inside the container.
- Rustfmt and Clippy were unavailable in the existing image; neither is claimed as passed.

## Local activation

The installed binary is SHA256 `5c08e4a415d1d8f2fffb4c005ad9fc8d2f5c16de99d7b6d37d92929245376aaa`, matched to the container-built artifact. The existing CLI symlink resolves to `target/release/vtd`. After restarting only `vtd.service`, the service was active and its open descriptors included the laptop `/dev/input/event2` and Keychron `/dev/input/event19` and `/dev/input/event23`. Existing backend, microphone and Whisper fallback environment values were unchanged. No speech service restart or model download was needed.

The previous binary is retained at `target/release/vtd.before-multi-keyboard`. To roll back, stop `vtd.service`, copy that binary over `target/release/vtd`, and start the service. Source changes would need separate reversal.

## Verification limits

The owner confirmed that the installed update works well after testing. A real USB unplug/replug was not separately verified. No private audio or transcribed text was inspected. Existing pulse-based recording/debounce behavior is unchanged; this update addresses device selection and reconnects, not recording semantics.
