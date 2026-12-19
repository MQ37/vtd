"""Emulator test server: the real gateway (remote/http/gateway.txt) in front of a fake Qwen socket.

Usage (inside the test container): python3 -I e2e_server.py GATEWAY_DIR PORT TOKEN_FILE
The fake Qwen answers 'Hello from VTD.' (or $E2E_ANSWER) and appends each request's audio duration to
/tmp/e2e-requests.log, so a test can check what the phone sent. Writing a mode to /tmp/e2e-mode
exercises the app's error states: 'down' hides the Qwen socket (gateway 503), 'slow' stalls 12 s,
'empty' returns an empty transcript (silence).
"""
import http.server
import io
import ipaddress
import json
import os
from pathlib import Path
import runpy
import socketserver
import sys
import tempfile
import threading
import time
import wave

gateway_dir, port, token_file = Path(sys.argv[1]), int(sys.argv[2]), Path(sys.argv[3])
gw = runpy.run_path(str(gateway_dir / 'gateway.txt'))
runtime = Path(tempfile.mkdtemp())
(runtime / 'vtd-qwen').mkdir(mode=0o700)
sock = runtime / 'vtd-qwen/asr.sock'
mode_file = Path('/tmp/e2e-mode')
log = Path('/tmp/e2e-requests.log')


def mode():
    return mode_file.read_text().strip() if mode_file.exists() else ''


class Qwen(http.server.BaseHTTPRequestHandler):
    def address_string(self):
        return 'unix'

    def log_message(self, *a):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers['Content-Length']))
        with wave.open(io.BytesIO(body[body.index(b'RIFF'):]), 'rb') as w:
            seconds = w.getnframes() / w.getframerate()
        with log.open('a') as f:
            f.write(f'{seconds:.2f}s {mode() or "ok"}\n')
        if mode() == 'slow':
            time.sleep(12)  # under the gateway's 20 s decode timeout
        text = '' if mode() == 'empty' else os.environ.get('E2E_ANSWER', 'Hello from VTD.')
        payload = json.dumps({'text': text}).encode()
        self.send_response(200)
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


class Unix(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True


def toggle():
    hidden = sock.with_name('asr.off')
    while True:
        if mode() == 'down' and sock.exists():
            sock.rename(hidden)
        elif mode() != 'down' and hidden.exists():
            hidden.rename(sock)
        time.sleep(0.3)


backend = Unix(str(sock), Qwen)
threading.Thread(target=backend.serve_forever, daemon=True).start()
threading.Thread(target=toggle, daemon=True).start()
engine = gw['Engine'](gateway_dir.parent / 'server.txt', runtime, runtime / 'no-prompt.txt')
peer = [ipaddress.ip_address('127.0.0.1')]  # the emulator's NAT reaches us from container loopback
g = gw['Gateway']('127.0.0.1', port, gw['read_secret'](token_file), engine, peer)
print('e2e gateway ready', flush=True)
g.serve_forever()
