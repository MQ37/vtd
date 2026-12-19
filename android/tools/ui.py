"""Tiny adb/uiautomator driver for the emulator test (runs inside the emulator container).

  python3 -I ui.py tap REGEX        tap the first node whose text/content-desc/hint matches
  python3 -I ui.py text REGEX       print the text of the first matching node
  python3 -I ui.py has REGEX        exit 0 if a node matches
  python3 -I ui.py dump             list visible nodes
  python3 -I ui.py bubble|cancel    print "x y" of the VTD bubble or its ✕ (exit 1 if hidden)

uiautomator cannot see accessibility overlays, so the bubble is found through the window manager.
"""
import re
import subprocess
import sys
import time
import xml.etree.ElementTree as ET


def adb(*args):
    return subprocess.run(('adb',) + args, check=True, capture_output=True).stdout


def nodes():
    for _ in range(3):
        try:
            adb('shell', 'uiautomator', 'dump', '/data/local/tmp/ui.xml')
            root = ET.fromstring(adb('exec-out', 'cat', '/data/local/tmp/ui.xml'))
            break
        except (subprocess.CalledProcessError, ET.ParseError):
            time.sleep(1)
    else:
        raise SystemExit('uiautomator dump failed')
    for n in root.iter('node'):
        b = [int(v) for v in re.findall(r'\d+', n.get('bounds', ''))]
        yield n, ((b[0] + b[2]) // 2, (b[1] + b[3]) // 2) if len(b) == 4 else None


def find(pattern):
    rx = re.compile(pattern)
    for n, c in nodes():
        if any(rx.search(n.get(k) or '') for k in ('text', 'content-desc', 'hint', 'resource-id')):
            return n, c
    return None, None


def overlay(which):
    m = re.search(rb'VTD bubble, frame=\[Rect\((\d+), (\d+) - (\d+), (\d+)\)\]', adb('shell', 'dumpsys', 'window', 'windows'))
    if not m:
        raise SystemExit(1)
    l, t, r, b = map(int, m.groups())
    density = int(adb('shell', 'wm', 'density').split()[-1]) / 160
    box, gap = round(68 * density), round(24 * density)  # bubble window: 52 dp + 2 x 8 dp ring
    right = l > 0
    if which == 'bubble':
        x = r - box // 2 if right else l + box // 2
    else:
        x = l + gap if right else r - gap
    print(x, (t + b) // 2)


def main():
    cmd, arg = sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else ''
    if cmd in ('bubble', 'cancel'):
        return overlay(cmd)
    if cmd == 'dump':
        for n, c in nodes():
            label = n.get('text') or n.get('content-desc') or n.get('hint')
            if label:
                print(c, n.get('class'), repr(label)[:80])
        return
    n, c = find(arg)
    if n is None:
        raise SystemExit(f'no node matches {arg!r}')
    if cmd == 'tap':
        adb('shell', 'input', 'tap', str(c[0]), str(c[1]))
    elif cmd == 'text':
        print(n.get('text'))


main()
