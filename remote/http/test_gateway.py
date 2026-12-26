"""Gateway tests against a fake Qwen server on a Unix socket. Run: python3 -m unittest -v test_gateway"""
import fcntl
import http.client
import http.server
import io
import ipaddress
import json
import os
from pathlib import Path
import runpy
import socket
import socketserver
import tempfile
import threading
import time
import unittest
import wave

HERE = Path(__file__).parent
gw = runpy.run_path(str(HERE / 'gateway.txt'))
TOKEN = b'a' * 40
LOOPBACK = [ipaddress.ip_address('127.0.0.1')]


def wav(seconds=1.0, rate=16000, channels=1, value=1000):
    out = io.BytesIO()
    with wave.open(out, 'wb') as w:
        w.setnchannels(channels)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(int(value).to_bytes(2, 'little', signed=True) * int(seconds * rate) * channels)
    return out.getvalue()


class FakeQwen(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True

    def __init__(self, path, answers, delay=0):
        self.answers = list(answers)
        self.prompts = []
        self.delay = delay
        super().__init__(str(path), self.Handler)

    class Handler(http.server.BaseHTTPRequestHandler):
        def address_string(self):
            return 'unix'

        def log_message(self, *args):
            pass

        def do_POST(self):
            body = self.rfile.read(int(self.headers['Content-Length']))
            prompt = body.split(b'name="prompt"\r\n\r\n')[1].split(b'\r\n--')[0] if b'name="prompt"' in body else b''
            self.server.prompts.append(prompt)
            time.sleep(self.server.delay)
            payload = json.dumps({'text': self.server.answers.pop(0)}).encode()
            self.send_response(200)
            self.send_header('Content-Length', str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)


class GatewayTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.runtime = Path(self.tmp.name) / 'run'
        self.runtime.mkdir(mode=0o700)
        (self.runtime / 'vtd-qwen').mkdir(mode=0o700)
        self.prompt = Path(self.tmp.name) / 'qwen-prompt.txt'
        self.engine = gw['Engine'](HERE.parent / 'server.txt', self.runtime, self.prompt)
        self.backend = None
        self.server = self.start_gateway(LOOPBACK)

    def tearDown(self):
        for s in filter(None, [self.server, self.backend]):
            s.shutdown()
            s.server_close()
        self.tmp.cleanup()

    def start_gateway(self, peers):
        server = gw['Gateway']('127.0.0.1', 0, TOKEN, self.engine, peers)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        return server

    def start_backend(self, answers, delay=0):
        self.backend = FakeQwen(self.runtime / 'vtd-qwen/asr.sock', answers, delay)
        threading.Thread(target=self.backend.serve_forever, daemon=True).start()

    def request(self, method, path, body=None, token=TOKEN, headers=None, server=None):
        conn = http.client.HTTPConnection('127.0.0.1', (server or self.server).server_address[1], timeout=10)
        h = dict(headers or {})
        if token is not None:
            h['Authorization'] = 'Bearer ' + token.decode()
        try:
            conn.request(method, path, body, h)
            r = conn.getresponse()
            return r.status, json.loads(r.read() or b'null'), r
        finally:
            conn.close()

    def test_auth_required_everywhere(self):
        self.start_backend([])
        for token in (None, b'b' * 40, b'a' * 39):
            status, body, r = self.request('GET', '/v1/health', token=token)
            self.assertEqual((status, body), (401, {'error': 'unauthorized'}))
            self.assertEqual(r.getheader('WWW-Authenticate'), 'Bearer')
        status, _, _ = self.request('POST', '/v1/transcribe', wav(), token=None)
        self.assertEqual(status, 401)
        self.assertEqual(self.backend.prompts, [])

    def test_health_reports_backend(self):
        self.assertEqual(self.request('GET', '/v1/health')[:2], (200, {'ok': True, 'backend': False, 'max_seconds': 600}))
        self.start_backend([])
        self.assertEqual(self.request('GET', '/v1/health')[1]['backend'], True)

    def test_transcribe_uses_glossary(self):
        self.prompt.write_bytes(b'  Quillon is a build tool.\n')
        self.start_backend(['Quillon builds it.'])
        status, body, r = self.request('POST', '/v1/transcribe', wav(), headers={'Content-Type': 'audio/wav'})
        self.assertEqual((status, body), (200, {'text': 'Quillon builds it.'}))
        self.assertEqual(r.getheader('Cache-Control'), 'no-store')
        self.assertEqual(self.backend.prompts, [b'Quillon is a build tool.'])

    def test_empty_result_retries_with_neutral_prompt(self):
        self.prompt.write_bytes(b'Glossary')
        self.start_backend(['', 'hello'])
        self.assertEqual(self.request('POST', '/v1/transcribe', wav())[:2], (200, {'text': 'hello'}))
        self.assertEqual(self.backend.prompts, [b'Glossary', b'Transcribe the speech faithfully.'])

    def test_busy_when_decode_lock_held(self):
        self.start_backend(['never'])
        with open(self.runtime / 'vtd-remote.lock', 'wb') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)  # e.g. the SSH gateway decoding
            status, body, r = self.request('POST', '/v1/transcribe', wav())
        self.assertEqual((status, body), (429, {'error': 'busy'}))
        self.assertEqual(r.getheader('Retry-After'), '2')
        self.assertEqual(self.backend.prompts, [])

    def test_ten_minutes_are_decoded_in_short_segments_without_losing_samples(self):
        frames = []

        def decode(audio, path, prompt, timeout):
            with wave.open(io.BytesIO(audio)) as reader:
                frames.append(reader.getnframes())
            return f's{len(frames)}'
        self.engine.speech['transcribe_dictation'] = decode
        status, reply = self.request('POST', '/v1/transcribe', wav(600))[:2]
        self.assertEqual((status, sum(frames)), (200, 600 * 16000))
        self.assertLessEqual(max(frames), 12 * 16000)
        self.assertEqual(reply, {'text': ' '.join(f's{i + 1}' for i in range(len(frames)))})

    def test_backend_down_and_timeout(self):
        self.assertEqual(self.request('POST', '/v1/transcribe', wav())[:2], (503, {'error': 'backend_unavailable'}))
        transcribe = self.engine.speech['transcribe']
        self.engine.speech = dict(self.engine.speech)
        self.engine.speech['transcribe_dictation'] = lambda audio, path, prompt, timeout: transcribe(audio, path, prompt, 0.3)
        self.start_backend(['late'], delay=1)
        self.assertEqual(self.request('POST', '/v1/transcribe', wav())[:2], (504, {'error': 'backend_timeout'}))

    def test_rejects_bad_audio_and_sizes(self):
        self.start_backend([])
        cases = [(b'not a wav', 400), (wav(rate=44100), 400), (wav(channels=2), 400), (wav()[:-10], 400),
                 (wav(seconds=600.01), 400), (b'', 400)]
        for body, code in cases:
            self.assertEqual(self.request('POST', '/v1/transcribe', body)[0], code)
        self.assertEqual(self.request('POST', '/v1/transcribe', None, headers={'Transfer-Encoding': 'chunked'})[0], 411)
        # 413 is decided from Content-Length before any body is read.
        conn = socket.create_connection(self.server.server_address, timeout=5)
        conn.sendall(b'POST /v1/transcribe HTTP/1.1\r\nAuthorization: Bearer ' + TOKEN +
                     b'\r\nContent-Length: 99999999\r\n\r\n')
        self.assertIn(b' 413 ', conn.recv(4096))
        conn.close()
        self.assertEqual(self.backend.prompts, [])

    def test_unknown_path_and_method(self):
        self.assertEqual(self.request('GET', '/', token=None)[0], 404)
        self.assertEqual(self.request('GET', '/v1/transcribe')[0], 405)
        self.assertEqual(self.request('POST', '/v1/health')[0], 405)

    def test_peer_outside_allowlist_gets_no_response(self):
        other = self.start_gateway([ipaddress.ip_address('100.64.0.9')])
        try:
            with self.assertRaises((http.client.RemoteDisconnected, ConnectionResetError)):
                self.request('GET', '/v1/health', server=other)
        finally:
            other.shutdown()
            other.server_close()

    def test_connection_cap(self):
        idle = [socket.create_connection(self.server.server_address, timeout=5) for _ in range(gw['MAX_CONNECTIONS'])]
        time.sleep(0.2)
        try:
            extra = socket.create_connection(self.server.server_address, timeout=5)
            self.assertTrue(extra.recv(100).startswith(b'HTTP/1.0 503'))
            extra.close()
        finally:
            for s in idle:
                s.close()
        time.sleep(0.2)
        self.assertEqual(self.request('GET', '/v1/health')[0], 200)

    def test_slow_upload_is_cut(self):
        handler = self.server.RequestHandlerClass
        old = handler.timeout
        handler.timeout = 0.5
        try:
            conn = socket.create_connection(self.server.server_address, timeout=5)
            conn.sendall(b'POST /v1/transcribe HTTP/1.1\r\nAuthorization: Bearer ' + TOKEN +
                         b'\r\nContent-Length: 1000\r\n\r\nRIFF')
            self.assertEqual(conn.recv(4096), b'')  # closed after the read timeout, no reply
            conn.close()
        finally:
            handler.timeout = old


class ConfigTest(unittest.TestCase):
    def test_listen_must_be_tailnet(self):
        for bad in ('0.0.0.0', '127.0.0.1', '192.168.1.5', '::', '100.128.0.1'):
            with self.assertRaises(ValueError):
                gw['tailnet_address'](bad)
        self.assertEqual(str(gw['tailnet_address']('100.101.102.103')), '100.101.102.103')
        self.assertEqual(str(gw['tailnet_address']('fd7a:115c:a1e0::1')), 'fd7a:115c:a1e0::1')

    def test_token_file_rules(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'token'
            path.write_bytes(b'x' * 40 + b'\n')
            os.chmod(path, 0o644)
            with self.assertRaises(ValueError):
                gw['read_secret'](path)
            os.chmod(path, 0o600)
            self.assertEqual(gw['read_secret'](path), b'x' * 40)
            path.write_bytes(b'short')
            with self.assertRaises(ValueError):
                gw['read_secret'](path)

    def test_unsafe_runtime_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            os.chmod(tmp, 0o755)
            with self.assertRaises(ValueError):
                gw['Engine'](HERE.parent / 'server.txt', tmp, None)


if __name__ == '__main__':
    unittest.main()
