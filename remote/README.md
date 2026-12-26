# Remote dictation over Tailscale SSH

Hold Right Alt to see a live draft on Omarchy. The client captures with PipeWire and streams 16 kHz mono PCM over the existing Tailscale SSH connection; Ubuntu runs Qwen with its own glossary and returns draft updates. On release the popup closes and VTD types the final text if the original window still has focus and the session is unlocked. Otherwise, or if typing fails, it puts the text on the clipboard and shows a notification. No local model is used.

One recording can last 10 minutes. At the limit the microphone stops and a notification asks you to release the key; everything said until then is inserted. Locking the screen also stops the microphone and copies the text.

The gateway accepts one bounded request at a time through the same restricted SSH key and checks both pinned Tailscale endpoints. There is no new listener. Legacy WAV requests still work, and the client retries with a WAV if the live connection fails before insertion. Ubuntu does not save audio; the client removes the capture from its private runtime directory when done. If transcription still fails after retries, it keeps up to five recordings there (RAM, gone when the service stops) and `vtd retry` transcribes them to the clipboard. Neither side logs transcript text.

Keep the real SSH configuration, IP addresses, key material, glossary, and recordings outside this repository. The settings below use placeholders for deployment-specific values.

## Setup

1. On Ubuntu, verify the existing Qwen Unix socket is healthy. Install `server.txt` as `~/.local/lib/vtd-remote/server.py` with mode `0600`. The forced command runs with `/usr/bin/python3 -I -S` and uses `/run/user/<uid>/vtd-qwen/asr.sock` and `~/.config/vtd/qwen-prompt.txt`. It does not accept a client prompt or select a model.
2. Generate a dedicated Ed25519 key on the Surface (`~/.ssh/vtd-remote-ed25519`). Install **only its public key** in the Ubuntu user’s `authorized_keys` with `restrict,from="SURFACE_TAIL_IP/32",command="/usr/bin/python3 -I -S /ABSOLUTE/PATH/server.py SURFACE_TAIL_IP UBUNTU_TAIL_IP"` before the key type. The key must not also be authorized without those restrictions. Do not copy the Surface private key to Ubuntu.
3. On the Surface, create `~/.config/vtd/remote-ssh.conf` for host `vtd-transcription`. Set `HostName` to Ubuntu’s Tailscale IPv4, `BindAddress` to the Surface Tailscale IPv4, `User` to the Ubuntu service user, `IdentityFile` to the dedicated key, and `IdentitiesOnly yes`, `IdentityAgent none`, `BatchMode yes`, `StrictHostKeyChecking yes`, `ConnectTimeout 5`, and `ClearAllForwardings yes`. Set `UserKnownHostsFile` to a dedicated file with Ubuntu’s host public key verified through an independent trusted path. Use `ssh -F ~/.config/vtd/remote-ssh.conf -T vtd-transcription vtd-transcribe < sample.wav` to smoke-test before enabling hotkeys.
4. Install `client.txt` as `~/.local/lib/vtd-remote/client.py` with mode `0600`, `typer.txt` beside it as `typer.py`, `../src/preview.py` as `preview.py`, and `vtd-remote-client.service` under `~/.config/systemd/user/`. The non-focusing Wayland preview needs `gtk4`, `gtk4-layer-shell`, `python-gobject`, and `python-cairo`, in addition to Python, OpenSSH and PipeWire. From the graphical session confirm `WAYLAND_DISPLAY` and `HYPRLAND_INSTANCE_SIGNATURE` are in the user service environment, then run `systemctl --user daemon-reload` and `systemctl --user enable --now vtd-remote-client.service`. When upgrading, replace the gateway first (the older client still works), then install the client and renderer and restart only `vtd-remote-client.service`.
5. Install `vtd-remote.lua` under `~/.config/hypr/` and load it with `require("hypr.vtd-remote")` after Omarchy’s bindings, then reload Hyprland. The adapter handles only the physical Right Alt key via Hyprland 0.56's keyboard event API; do not activate it over another Right Alt dictation binding. It does not record while the session is locked. Test in an empty editor first. The client journal reports recording duration, signal peak and empty backend results, without logging speech or transcripts.

If the mic's two channels interfere when mixed, set `VTD_REMOTE_CAPTURE_CHANNEL=left` or `right` in a user service drop-in and restart the client. VTD then selects that channel from stereo capture before sending mono audio. The default is `mono` (PipeWire's normal mix).

The gateway tries Ubuntu's glossary first and retries an empty draft or finalized segment once with a neutral prompt. It starts decoding after two seconds, keeps each decode within a 12-second window, prefers quieter cuts, and sends a final transcript after capture ends.

Install the `vtd` binary on the client too and run `vtd config` there to change typing speed,
microphone, channel and preview for that machine, and to test typing in the current terminal.
The defaults are a 3 ms gap and a 2 ms hold.

The client types through its own Wayland virtual keyboard (`typer.txt`) instead of `wtype`.
`wtype` numbers keys in the order characters first appear, so an app or input method that still
has the normal layout loaded shows wrong letters (`k` as `s`, `b` as `d`). VTD keeps ASCII on its
US key positions, so such an app still gets the right text.

Rollback: remove only the dedicated public-key entry on Ubuntu to revoke remote access. Disable the Surface client unit and remove the added Lua include, reload Hyprland, then remove its dedicated key and SSH config if no longer needed. Ubuntu’s local VTD and Qwen setup do not need to be removed or restarted.
