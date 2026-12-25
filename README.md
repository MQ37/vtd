<p align="center">
  <img src="logo.svg" alt="vtd seal: Templar cross, VOX CLAMANTIS IN DESERTO" width="160">
</p>

# vtd

A tiny, no-UI, push-to-talk voice dictation daemon for Linux, with remote and
Android clients. Hold a key, talk, release — your speech is transcribed on your
own hardware and typed directly into whatever text field is focused, anywhere on
your desktop.

No Electron app, no tray icon, no cloud API calls. Just a background process
that watches one key, a sandboxed local speech server, and a keyboard-injection
call.

- **Fast:** the default [Phonon-2](https://huggingface.co/FermionResearch/Phonon-2)
  engine runs on the CPU and transcribes a typical utterance in roughly 50–150 ms
  (measured on a 16-core Ryzen AI Max+ 395) — no GPU needed.
- **Private:** audio and text never leave hardware you control. The local speech server
  runs in a rootless podman container with **no network**; remote and Android clients
  talk only to your own server over Tailscale.
- **Safe to install:** everything the Phonon backend downloads is pinned and hash-verified;
  see [Security model](#security-model).
- **Wayland-proof:** types through `/dev/uinput` (`ydotool`), so it works on GNOME/mutter,
  KDE, sway and X11 alike.
- **Other devices:** dictate from a second Linux laptop or from an Android phone, with the
  speech model running on your main machine; see [Other devices](#other-devices).

## Quickstart

Requirements: x86-64 Linux with glibc, **rootless [podman](https://podman.io)**, `curl`,
[`ydotool`](https://github.com/ReimuNotMoe/ydotool), PipeWire (`pw-record`), Rust/cargo,
and read access to your keyboard's `/dev/input/eventN` plus `/dev/uinput`
(see [Permissions](#permissions)).

```sh
cargo build --release
./target/release/vtd install
```

That's it. `vtd install` (about 2–3 minutes, ~2 GB of disk, one-time):

1. builds the `vtd-phonon` container image from a digest-pinned base image and a
   sha256-locked set of Python packages;
2. downloads the Phonon-2 model (164 MB) at a pinned revision and verifies every file's sha256;
3. unpacks and warms the model offline;
4. installs and starts two `systemd --user` services: `vtd-phonon` (the speech server)
   and `vtd` (the key watcher).

Hold Right Alt, speak, release — the text is typed wherever your cursor is.

```sh
vtd status                  # image, model, socket and service state
vtd uninstall               # stop and remove the services
vtd uninstall --purge       # ...and delete the Phonon image and downloaded model
```

Logs: `journalctl --user -u vtd-phonon -u vtd -f`.

## Transcribing files

```sh
vtd transcribe meeting.m4a -o meeting.txt   # text goes to the file
vtd transcribe meeting.m4a                  # ...or to stdout
```

Any format `ffmpeg` can read works (it is converted to 16 kHz mono WAV in `$XDG_RUNTIME_DIR`).
It uses the same backend as dictation, so the Phonon server must be running (`vtd status`)
or a whisper.cpp build installed. The exit status is non-zero if nothing was transcribed.

### Heavy mode: maximum accuracy for recordings you care about

```sh
vtd install --heavy                                  # one-time: image + 3.1 GB model, touches no services
vtd transcribe meeting.m4a --heavy -o meeting.txt    # slow and very accurate
```

`--heavy` runs OpenAI's full Whisper `large-v3` (not the turbo) through whisper.cpp **on the GPU**
(Vulkan, so it needs only `/dev/dri`, no ROCm install), with beam search 5 and automatic language
detection. It keeps each word in the language it was spoken, so **Czech and English mixed in one
recording** come out right. Dictation and plain `vtd transcribe` keep using the fast default backend.

Measured on a 41 s Czech/English clip on a Ryzen AI Max+ 395 (Radeon 8060S, 6.0-8.6 % word error rate
against a hand-checked transcript; the other candidates scored 8.6 % to 63 %):

| | time |
|---|---|
| `--heavy` on the GPU | ~7 s (about 5x faster than real time) |
| same model on the CPU | ~52 s with whisper.cpp, ~590 s with PyTorch |

Each file runs in a throwaway podman container with no network, a read-only root filesystem, no
capabilities, read-only model and audio mounts, and only the GPU device passed in. The image pins the
base image by digest and whisper.cpp by release tag and sha256; the model is pinned to a Hugging Face
revision and sha256-verified ([`heavy/Containerfile`](heavy/Containerfile), `src/heavy.rs`). The GPU
needs your user in the `render` group. Without `/dev/dri` it falls back to the CPU and is very slow.
`vtd uninstall --purge` removes the image and model.

## Choosing a backend

| | **Phonon-2** (default) | **Qwen3-ASR** | **whisper.cpp** |
|---|---|---|---|
| Languages | English only | multilingual | ~100 languages |
| Speed (typical utterance) | ~50–150 ms, CPU only | GPU via Vulkan (llama.cpp server) | ~1 s per utterance (process start + model load), GPU optional |
| Accuracy (English, Open ASR Leaderboard avg. WER, per the model card) | 5.21 % | see the model card | 6.58 % (`large-v3-turbo`) |
| Extras | hotword list | free-form context prompt, [live preview](qwen/README.md#live-dictation-preview-opt-in), serves [other devices](#other-devices) | initial prompt |
| Footprint | ~1.2 GB RAM while running, ~2 GB disk | 1.7B Q8_0 GGUF model + llama.cpp container | model file 0.1–3 GB |
| Install | `vtd install` | [manual setup](qwen/README.md) + `vtd install --backend qwen` | `scripts/build-whisper.sh` + `vtd install --backend whisper` |

Use Qwen3-ASR if you have a GPU and dictate in other languages, want a live draft while you
speak, or want to dictate from other devices. See [the offline Qwen backend setup](qwen/README.md).

Use whisper.cpp if you dictate in a language other than English without a Vulkan GPU:

```sh
./scripts/build-whisper.sh                       # auto-detects ROCm/HIP, falls back to CPU
./target/release/vtd install --backend whisper --model large-v3-turbo
```

(Whisper models for `--backend whisper` are fetched from the `ggerganov/whisper.cpp` Hugging Face repo without a
checksum; the pinning described below applies to the Phonon backend and the optional heavy mode.) `--model` accepts any standard ggml model: `tiny`, `tiny.en`, `base`, `base.en`,
`small`, `small.en`, `medium`, `medium.en`, `large-v1`, `large-v2`, `large-v3`,
`large-v3-turbo`.

If you installed Phonon and also have a whisper.cpp build (`VTD_WHISPER_BIN`), vtd falls
back to it when the Phonon server is down.

For recordings you care about, where accuracy matters and speed does not, add the optional
[heavy mode](#heavy-mode-maximum-accuracy-for-recordings-you-care-about): full Whisper `large-v3` on the GPU
via `vtd transcribe FILE --heavy`, handling Czech, English and the two mixed. It is a one-shot file
command and does not replace the dictation backend.

## Security model

Dictation software hears everything you say, so `vtd install` is deliberately paranoid
about what it pulls in and what that code can do.

**What gets downloaded, and how it is pinned**

| What | From | Pinned by |
|---|---|---|
| Base image `python:3.12-slim-trixie` | Docker Hub | multi-arch index digest in [`phonon/Containerfile`](phonon/Containerfile) |
| 40 Python packages (torch CPU, transformers, [`fermion-research`](https://pypi.org/project/fermion-research/) 0.2.15, …) | PyPI and the PyTorch CPU index | exact versions + sha256 of every acceptable wheel in [`phonon/requirements.lock`](phonon/requirements.lock) and [`phonon/requirements-torch.lock`](phonon/requirements-torch.lock); installed with `--require-hashes --only-binary=:all: --no-deps`, so no build scripts run and a substituted file fails the install |
| Phonon-2 model | Hugging Face `FermionResearch/Phonon-2` | commit revision and per-file sha256 in [`phonon/fetch_model.py`](phonon/fetch_model.py) |

**Heavy mode (optional, `vtd install --heavy`)** downloads:

| What | From | Pinned by |
|---|---|---|
| Base image `debian:trixie-slim` | Docker Hub | multi-arch index digest in [`heavy/Containerfile`](heavy/Containerfile) |
| whisper.cpp v1.9.5 source | GitHub release tarball | sha256 checked during the build |
| Build and runtime packages (`cmake`, `libvulkan-dev`, `mesa-vulkan-drivers`, …) | Debian's signed apt repositories | **not** pinned by version or hash: they are whatever Debian ships when you build, unlike Phonon's hash-locked wheels |
| `ggml-large-v3.bin` (3.1 GB) | Hugging Face `ggerganov/whisper.cpp` | commit revision and sha256 in [`src/heavy.rs`](src/heavy.rs), verified before use |

Each `--heavy` run starts a throwaway container with `--network none`, `--read-only`, `--cap-drop all`,
`--security-opt no-new-privileges`, a 16 GB memory and 512-process limit, read-only model and audio
mounts, and only `/dev/dri` passed through for the GPU. The audio never leaves the machine.

**What the speech server can do at runtime**

The `vtd-phonon.service` container runs with `--network none`, `--read-only`, `--cap-drop all`,
`--security-opt no-new-privileges`, your own non-root uid, a 4 GB memory and 512-process limit,
read-only model mounts, and nothing else mounted except one owner-only (`0700`) socket
directory in `$XDG_RUNTIME_DIR`. It cannot reach the network or read your files. The model
is downloaded only during `vtd install`, in a separate short-lived container.

**One thing you should know:** Phonon's inference kernels are closed-source native libraries
(`libphonon2_*.so`, shipped inside the `fermion-research` wheel). Hash pinning fixes the downloaded
bytes; the runtime sandbox is what restricts their network and filesystem access. If that is not
acceptable to you, use the whisper.cpp backend.

**Updating the pins** (maintainers): bump versions in `phonon/requirements.in`, run
`scripts/update-phonon-lock.py` inside a container (instructions in the script), review the diff of
the lock files, bump `IMAGE` in `src/phonon.rs`, and re-run `vtd install`.

## How it works

1. A background thread reads raw `evdev` events from all physical keyboard interfaces,
   watching for a specific key (default: Right Alt).
2. On key-down, `pw-record` starts capturing 16 kHz mono audio from your
   default microphone (or a configured PipeWire source).
3. While the key stays down, short repeated "pulses" from the keyboard are
   treated as "still held" (many keyboards/firmware don't report a clean
   continuous hold, they re-fire make/break events every few hundred ms).
   Once no pulse arrives for ~500 ms, the key is considered released.
4. The recording is POSTed (via `curl`) to the Phonon server on its Unix socket
   (`/v1/audio/transcriptions`, OpenAI-compatible). With the qwen backend it goes to a local
   llama.cpp server on its own Unix socket; with the whisper backend it is passed to
   `whisper-cli` instead.
5. The resulting text is typed into the focused field via `ydotool type` (1 ms
   between keys and a 2 ms key hold by default). If an app drops characters,
   raise both in `vtd config`. The remote Omarchy client types through its own
   Wayland virtual keyboard and has the same two settings.

vtd itself is one Rust binary with zero crates; it shells out to `pw-record`, `curl`, `ydotool`,
`systemctl` and (for `vtd transcribe`) `ffmpeg`.

## Why not `wtype`-based tools?

Tools like [Handy](https://github.com/cjpais/handy) are great, but on GNOME/Wayland their
input-injection layer (`wtype`, which relies on the Wayland virtual-keyboard protocol) simply
doesn't work — mutter doesn't implement that protocol. `vtd` instead injects keystrokes through the
kernel's `/dev/uinput` via `ydotool`, which bypasses the compositor entirely.

## Permissions

`vtd` needs to read your keyboard device and write to `/dev/uinput`. The
simplest fix is adding yourself to the relevant groups and re-logging in:

```sh
sudo usermod -aG input $USER
```

`/dev/uinput` access varies by distro; if `ydotool` reports it can't open the
device, either add a udev rule granting your user/group access, or grant a
one-off ACL to test with: `sudo setfacl -m u:$USER:rw /dev/uinput`.

Rootless podman needs `/etc/subuid` and `/etc/subgid` entries for your user (the default on
most distros).

## Other devices

Both clients need the [Qwen backend](qwen/README.md) on the machine that does the transcription,
and reach it only over Tailscale. Neither keeps recordings or logs transcripts.

- **Another Linux laptop:** hold Right Alt on a lightweight Omarchy laptop; audio streams over a
  restricted Tailscale SSH key to the Qwen machine, a live draft pops up, and the final text is
  typed on release. See [remote dictation over Tailscale SSH](remote/README.md).
- **Android:** a floating bubble appears above the keyboard in any app; tap it, speak, tap again,
  and the text is inserted at the cursor. The phone talks to a small token-authenticated
  [HTTP gateway](remote/http/README.md) that listens only on the server's Tailscale address (or a
  private-CA HTTPS proxy in front of it). The APK is built in podman; see [VTD for Android](android/README.md).

## Configuration

### Settings screen

`vtd config` opens an interactive screen for the machine it runs on: typing speed, push-to-talk
key, microphone, backend, live preview and paths, or the matching subset on a
[remote client](remote/README.md). `t` types a sample into the window with the values on screen and
reports whether every character arrived, so you can find the fastest reliable speed. `s` saves and
restarts dictation.

Settings are stored per machine in a systemd drop-in,
`~/.config/systemd/user/<service>.d/zz-vtd-settings.conf`, which overrides the variables below.
Delete that file and run `systemctl --user daemon-reload` to undo everything.

### Custom transcription prompt

Create `~/.config/vtd/config` (or `$XDG_CONFIG_HOME/vtd/config`) with:

```ini
prompt_file = prompt.txt
```

An absolute path also works; relative paths are resolved next to `config`. Put the prompt in that
UTF-8 file. Both files are read for each transcription, so edits take effect without restarting.
No prompt is used if the setting is absent or the file is blank. Invalid files are skipped with a
warning. Existing Phonon users must rebuild VTD and rerun `vtd install` to get the hotword-capable
backend.

- **Phonon-2:** use up to 25 words or phrases, one per line or comma-separated, e.g.
  `Ada Lovelace, Quillon`. It favors these spellings when the audio is close, but does not
  guarantee them. It treats the file as vocabulary, not instructions.
- **Qwen3-ASR:** put free-form background and exact names in `~/.config/vtd/qwen-prompt.txt`
  (or under `$XDG_CONFIG_HOME/vtd`). When absent, VTD uses `prompt_file`; an empty Qwen file
  disables context. Qwen uses the background as transcription context, not a rewrite rule.
  See [the offline Qwen backend setup](qwen/README.md).
- **Whisper (including `--heavy`):** the file is passed as an initial transcription prompt.
  Use example text that contains your terms and preferred formatting, not chatbot instructions.
  Whisper's local process arguments contain the prompt while it runs; don't put secrets there.

The prompt stays on the machine. Keep personal files outside your source checkout if you publish VTD.

### Environment variables

`vtd install` forwards the following environment variables into the systemd unit
if they are set when you run it (except `VTD_PHONON_SOCKET`, which only applies to a foreground
`vtd run`; the installed server always listens on the default socket):

| Variable | Default | Purpose |
|---|---|---|
| `VTD_BACKEND` | `phonon` | `phonon`, `qwen`, or `whisper` |
| `VTD_QWEN_SOCKET` | `$XDG_RUNTIME_DIR/vtd-qwen/asr.sock` | Unix socket for a local llama.cpp speech server |
| `VTD_LIVE_PREVIEW` | unset | `1` shows a live draft while the key is held (Qwen backend, X11/XWayland); see [live preview](qwen/README.md#live-dictation-preview-opt-in) |
| `VTD_KEYBOARD_DEVICE` | all physical keyboards | Optional single-device override (`/dev/input/eventN` or stable `/dev/input/by-id/…` path) |
| `VTD_TRIGGER_KEY` | `100` (`KEY_RIGHTALT`) | Linux key code to hold |
| `VTD_KEY_DELAY` | `1` | ms between typed keys (`ydotool type --key-delay`; ydotool's own default is 20) |
| `VTD_KEY_HOLD` | `2` | ms each key is held (`ydotool type --key-hold`; ydotool's own default is 20) |
| `VTD_MIC_TARGET` | PipeWire default | PipeWire source target id/name |
| `VTD_PHONON_SOCKET` | `$XDG_RUNTIME_DIR/vtd/phonon.sock` | Unix socket of the Phonon server |
| `VTD_WHISPER_BIN` | `~/.local/share/vtd/whisper.cpp/build/bin/whisper-cli` | whisper-cli (backend, or fallback) |
| `VTD_WHISPER_MODEL` | `~/.local/share/vtd/models/ggml-large-v3-turbo.bin` | ggml model for whisper-cli |
| `VTD_WHISPER_LD_LIBRARY_PATH` | unset | extra `LD_LIBRARY_PATH` for whisper-cli (non-standard ROCm installs) |

Keyboard autodetection watches every physical device with a `kbd` handler and
the configured trigger key in its capability bitmap. Laptop and external
keyboards work together; discovery refreshes once a second, so USB unplugging
and reconnecting need no daemon restart. Virtual input devices (including
ydotool's own injected keyboard) are excluded. Only the configured trigger
events affect recording; other keys are not logged.

Set `VTD_KEYBOARD_DEVICE` only to restrict VTD to one device; prefer a stable
`/dev/input/by-id/…` path over a changing event number. `VTD_TRIGGER_KEY` uses
Linux evdev codes (Right Alt is `100`), not X11/xev keycodes. Every watched
device still needs read permission. Startup logs identify the devices opened.

## Whisper backend on AMD Strix Halo (ROCm/HIP)

This project was built on an **AMD Ryzen AI Max ("Strix Halo") APU with Radeon 8060S graphics
(gfx1151)**, where whisper.cpp's `large-v3-turbo` runs fully offloaded to the integrated GPU via
ROCm/HIP — about a second per utterance. This repo includes the ROCm compatibility patch and build
script that got HIP acceleration working (see [`patches/`](patches/) and
[Known issues](#known-issues)). It should also work on any other AMD GPU ROCm supports, or
CPU-only anywhere `whisper.cpp` runs. Phonon-2 itself has no GPU backend for AMD; it runs on the
CPU, which on this class of machine is faster than the GPU whisper path for dictation-sized clips.

## Known issues

**Old system HIP headers can shadow a newer ROCm install.** On some systems
with more than one HIP/ROCm installation (e.g. a distro-packaged `hip-dev` in
`/usr/include` alongside a newer install elsewhere), the compiler's HIP
driver mode adds your real ROCm include path via low-priority `-idirafter`,
while `/usr/include` is always searched first — so a stale `hip_version.h`
wins and whisper.cpp's HIP compatibility shims pick the wrong preprocessor
branch, breaking the build with errors about `hipblasDatatype_t` or
`hipStreamWaitEvent`. `scripts/build-whisper.sh` works around this with an
explicit `-isystem $ROCM_PATH/include`, which takes priority over
`-idirafter`. `patches/rocm-7.14-hipblas-compat.patch` additionally restores
a default `flags` argument to `hipStreamWaitEvent` that ROCm's HIP runtime
dropped relative to what whisper.cpp's CUDA-compat macro assumes.

**The Phonon server takes ~10–15 s to load after login or restart.** During that window dictation
falls back to whisper.cpp if you have it installed, otherwise vtd logs
`no transcription (is vtd-phonon.service running?)`.

## Licenses and credits

vtd itself is public domain, [The Unlicense](LICENSE).

The Phonon backend downloads third-party software at install time (nothing is bundled in this repo):

- **Phonon-2 weights** — © Fermion Research, [CC-BY-4.0](https://creativecommons.org/licenses/by/4.0/);
  a quantized derivative of NVIDIA's [parakeet-tdt-0.6b-v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3)
  (CC-BY-4.0). The upstream `NOTICE` lists the changes.
- **`fermion-research`** (the engine/CLI) — Apache-2.0 Python code plus compiled inference kernels whose source is not published (see above).
- PyTorch, Transformers, NumPy and the other pinned dependencies under their own licenses.

vtd is not affiliated with Fermion Research or NVIDIA.
