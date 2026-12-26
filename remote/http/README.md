# HTTP dictation gateway over Tailscale

A small HTTP front for the Qwen Unix socket, used by the [Android app](../../android/README.md). It runs next to the [SSH gateway](../README.md) and reuses it: `gateway.py` loads `server.py` from the same directory for the Qwen request, glossary handling (`~/.config/vtd/qwen-prompt.txt`, read per request) and the neutral-prompt retry after an empty result. Both gateways share one decode lock (`/run/user/<uid>/vtd-remote.lock`), so the machine runs one decode at a time whichever client asks.

Python standard library only. No audio, transcript or token is logged or written anywhere; the journal gets one line per request (method, path, status, duration).

## Protocol

Every request needs `Authorization: Bearer TOKEN`; otherwise `401`.

| Request | Answer |
| --- | --- |
| `GET /v1/health` | `200 {"ok": true, "backend": true, "max_seconds": 600}`; `backend` says whether the Qwen socket accepts connections |
| `POST /v1/transcribe` with a 16 kHz mono 16-bit WAV body (`Content-Length` required) | `200 {"text": "..."}` (may be empty when nothing was heard) |

Errors are JSON `{"error": "..."}`: `400 bad_audio`, `404`, `405`, `408 upload_timeout`, `411 length_required` (chunked uploads are refused), `413 too_large` (decided from `Content-Length` before reading), `429 busy` with `Retry-After: 2` (another decode is running, including one from the SSH gateway), `502 backend_error`, `503 backend_unavailable` (Qwen down), `504 backend_timeout`. A fifth simultaneous connection gets a bare `503`.

## Bounds

- Listens only on a Tailscale address (`100.64.0.0/10` or `fd7a:115c:a1e0::/48`); any other `--listen`, including `0.0.0.0`, is refused. Clients must also come from a tailnet address, or only from `--allow-peer` addresses when given. Uses `IP_FREEBIND` so it can start before `tailscaled` brings the address up. Do not expose it through Funnel, Serve or any tunnel.
- Upload ≤ 10 minutes of audio (≈ 19 MB), 10 s per socket read, 5 minutes for the whole upload; at most 4 connections. Audio is decoded in segments of at most 12 s, because the model skips speech in long files; 20 s per backend attempt, at most two attempts per segment. A reverse proxy in front needs a matching body limit and read timeout.
- The token is compared in constant time (for equal lengths), read once at start from a `0600` file owned by the service user, 32–1024 printable characters.
- Traffic is plain HTTP inside Tailscale's WireGuard tunnel. The app refuses plain HTTP to anything that is not a Tailscale address or `*.ts.net` name.

## Install (on the speech server, as the user that runs `vtd-qwen.service`)

1. Check the Qwen socket is healthy and the SSH gateway is installed as `~/.local/lib/vtd-remote/server.py` (see [the remote setup](../README.md), step 1; only `server.py` is needed, not the SSH key).
2. `install -m 0600 gateway.txt ~/.local/lib/vtd-remote/gateway.py`
3. Create the token without echoing it, e.g. `umask 077; head -c 32 /dev/urandom | base64 | tr -d '/+=' > ~/.config/vtd/http-token`. Keep a copy in your password manager; the phone needs it once.
4. `install -m 0644 vtd-http.service ~/.config/systemd/user/`, replace `SERVER_TAIL_IP` with `tailscale ip -4`, optionally add `--allow-peer PHONE_TAIL_IP`. Port `8765` is a default; change it if taken. `gateway.py` loads `server.py` from its own directory; if the SSH gateway is installed elsewhere (for example a root-owned `/usr/local/lib/vtd-remote/server.py`), add `--server /path/to/server.py`.
5. `systemctl --user daemon-reload && systemctl --user enable --now vtd-http.service`. For it to run without a login session, `loginctl enable-linger` must already be on (as for `vtd-qwen.service`).
6. From another tailnet device: `curl -sS -H "Authorization: Bearer $TOKEN" http://SERVER_TAIL_IP:8765/v1/health`. A local firewall must allow the port on the `tailscale0` interface only. Tailscale ACLs can narrow access to the phone.

Then enter `http://SERVER_TAIL_IP:8765` and the token in the app.

Rollback: `systemctl --user disable --now vtd-http.service`, remove the unit, `gateway.py` and the token. The SSH gateway and Qwen are untouched.

## Tests

`python3 -I test_gateway.py -v` runs everything against a fake Qwen socket (auth, glossary, retry, shared lock → 429, backend down/timeout, size and format limits, peer allowlist, connection cap, slow uploads, listen-address and token-file rules). Any Python 3.10+ works; to keep it off the host, e.g. `podman run --rm --network=none -v "$PWD/..":/src:ro,Z -w /src/http IMAGE python3 -I test_gateway.py -v`. The [Android emulator test](../../android/README.md#build-and-test) also runs this gateway end to end.
