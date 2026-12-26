import io
from pathlib import Path
import queue
import tempfile
import runpy
import socket
import threading
import unittest
import wave
from unittest.mock import patch

ROOT = Path(__file__).parent
server = runpy.run_path(str(ROOT / 'server.txt'))
client = runpy.run_path(str(ROOT / 'client.txt'))
typer = runpy.run_path(str(ROOT / 'typer.txt'))
RATE = 32000
SPEECH = b'\x00\x10' * 16000


class LiveTest(unittest.TestCase):
    def test_draft_arrives_before_eof_and_finish_revises_it(self):
        events = queue.Queue()
        requests = []

        def decode(wav, final):
            with wave.open(io.BytesIO(wav)) as reader:
                requests.append((reader.getnframes(), final))
            return 'cloud code' if not final else 'Claude Code'

        writer, reader = socket.socketpair()
        with writer, reader, reader.makefile('rb') as stream:
            worker = threading.Thread(target=server['stream_dictation'], args=(stream, decode, events.put), daemon=True)
            worker.start()
            writer.sendall(SPEECH * 2)
            self.assertEqual(events.get(timeout=2), ('draft', 'cloud code'))
            writer.sendall(SPEECH)
            writer.shutdown(socket.SHUT_WR)
            self.assertEqual(events.get(timeout=2), ('final', 'Claude Code'))
            worker.join(timeout=2)
            self.assertFalse(worker.is_alive())
        self.assertEqual(requests, [(32000, False), (48000, True)])

    def test_empty_glossary_decode_retries_with_neutral_prompt(self):
        transcribe = server['transcribe_dictation']
        prompts = []

        def backend(_audio, _path, prompt, timeout):
            self.assertEqual(timeout, 2)
            prompts.append(prompt)
            return '' if prompt == b'glossary' else 'spoken words'

        with patch.dict(transcribe.__globals__, transcribe=backend):
            self.assertEqual(transcribe(SPEECH, None, b'glossary', timeout=2), 'spoken words')
        self.assertEqual(prompts, [b'glossary', server['NEUTRAL_PROMPT']])

    def test_long_capture_is_decoded_in_bounded_segments_without_losing_samples(self):
        samples = []
        events = []

        def decode(wav, final):
            with wave.open(io.BytesIO(wav)) as reader:
                if final:
                    samples.append(reader.getnframes())
            return 'phrase' if final else 'draft'

        server['stream_dictation'](io.BytesIO(SPEECH * 30), decode, events.append)
        self.assertEqual(sum(samples), 30 * 16000)
        self.assertLessEqual(max(samples), 12 * 16000)
        self.assertEqual(events[-1], ('final', 'phrase phrase phrase'))

    def test_silence_and_truncation(self):
        events = []
        def unexpected(*_):
            self.fail('empty or invalid audio reached Qwen')
        server['stream_dictation'](io.BytesIO(bytes(3 * RATE)), unexpected, events.append)
        self.assertEqual(events[-1], ('final', ''))
        with self.assertRaises(ValueError):
            server['stream_dictation'](io.BytesIO(b'\x01'), unexpected, events.append)

    def test_preview_events_are_never_committed(self):
        rendered = []
        last = client['receive_transcript'](io.BytesIO(b'["draft","cloud code"]\n["final","Claude Code"]\n'), rendered.append)
        self.assertEqual(rendered, ['cloud code'])
        self.assertEqual(last, 'Claude Code')
        for invalid in (b'["draft","only"]\n', b'["final","a"]\n["final","b"]\n', b'["final","a\\u001b"]\n'):
            with self.assertRaises(ValueError):
                client['receive_transcript'](io.BytesIO(invalid), lambda _: None)

    def test_legacy_wav_dispatch_preserves_the_original_bytes(self):
        wav = server['clip_wav'](SPEECH)
        received = []
        server['receive_request'](io.BytesIO(wav), lambda _: self.fail('unexpected live request'),
                                  received.append)
        self.assertEqual(received, [wav])

    def test_surface_typing_uses_a_gap_and_never_appends_enter(self):
        with tempfile.TemporaryDirectory() as tmp:
            tool = Path(tmp) / 'typer-test'
            tool.write_text('''#!/bin/sh
[ "$#" -eq 2 ] && [ "$1" = 3 ] && [ "$2" = 2 ] || exit 1
cat > "${0}.input"
printf '%s' 'Česky and English' | cmp - "${0}.input"
''')
            tool.chmod(0o700)
            client['type_transcript']('Česky\nand English', [tool])

    def test_typed_ascii_sits_on_us_key_positions_even_when_the_app_has_a_stale_layout(self):
        ascii_keys = typer['ASCII']
        self.assertEqual(set(ascii_keys), set(map(chr, range(32, 127))))
        self.assertEqual([ascii_keys[c] for c in 'kbIS['], [(37, 0), (48, 0), (23, 1), (31, 1), (26, 0)])

    def test_text_with_many_non_ascii_characters_is_split_without_loss(self):
        text = 'a' + ''.join(map(chr, range(0x400, 0x4a0))) + 'z'
        parts = list(typer['segments'](text))
        self.assertEqual(''.join(part for part, _ in parts), text)
        self.assertTrue(all(len(set(extra.values())) == len(extra) for _, extra in parts))

    def test_accents_never_use_keys_that_desktops_bind(self):
        mute_volume_power, function_keys, brightness = range(113, 117), range(183, 195), (224, 225)
        self.assertTrue(set(typer['SPARE']).isdisjoint(
            {*mute_volume_power, *function_keys, *brightness, *(code for code, _ in typer['ASCII'].values())}))

    def test_long_recording_is_retried_in_clips_without_losing_samples(self):
        pcm = SPEECH * 150
        parts = list(client['clips'](pcm))
        self.assertEqual(b''.join(parts), pcm)
        self.assertTrue(all(0 < len(part) <= client['CLIP'] and len(part) % 2 == 0 for part in parts))

    def test_text_that_cannot_be_typed_goes_to_the_clipboard(self):
        deliver, copied, typed = client['deliver'], [], []

        def failing(_):
            raise OSError
        env = {'copy_transcript': lambda text, _: copied.append(text), 'notify': lambda _: None}
        with patch.dict(deliver.__globals__, env, still_focused=lambda w: w == 'here', type_transcript=typed.append):
            deliver('one', 'here')
            deliver('two', 'elsewhere')
            deliver('three', None)
        with patch.dict(deliver.__globals__, env, still_focused=lambda _: True, type_transcript=failing):
            deliver('four', 'here')
        self.assertEqual((typed, copied), (['one'], ['two', 'three', 'four']))

    def test_ten_minutes_of_live_audio_is_accepted_whole(self):
        frames = []

        def decode(wav, final):
            if final:
                with wave.open(io.BytesIO(wav)) as reader:
                    frames.append(reader.getnframes())
            return 'x'
        sent = io.BytesIO()
        server['stream_dictation'](io.BytesIO(SPEECH * client['MAX_SECONDS']), decode,
                                   lambda event: sent.write(__import__('json').dumps(event).encode() + b'\n'))
        self.assertEqual(sum(frames), client['MAX_SECONDS'] * 16000)
        sent.seek(0)
        text = client['receive_transcript'](sent, lambda _: None)
        self.assertEqual(len(text.split()), len(frames))

    def test_left_and_right_channels_preserve_sample_bytes(self):
        stereo = b'\x12\x34\x56\x78' * 3
        self.assertEqual(client['mono_pcm'](stereo, 'left'), b'\x12\x34' * 3)
        self.assertEqual(client['mono_pcm'](stereo, 'right'), b'\x56\x78' * 3)
        with self.assertRaises(ValueError):
            client['mono_pcm'](stereo[:-1], 'left')


if __name__ == '__main__':
    unittest.main()
