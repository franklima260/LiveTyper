#!/usr/bin/env python3
"""KDE desktop replay into an owned GTK test field; abort if that field loses focus.

run BINARY CORPUS MODELS OUTPUT_DIRECTORY
Uses F8 on the readable physical keyboard and the existing test-audio hook.
Does not change the system microphone, clipboard, installed app or its configuration.
"""
import json
import hashlib
import os
from pathlib import Path
import signal
import struct
import subprocess
import sys
import time
import wave
import importlib.util

_spec = importlib.util.spec_from_file_location('performance_summary', Path(__file__).with_name('performance-summary.py'))
_metrics = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_metrics)
_proc_spec = importlib.util.spec_from_file_location('performance_proc', Path(__file__).with_name('performance.py'))
_proc = importlib.util.module_from_spec(_proc_spec)
_proc_spec.loader.exec_module(_proc)


def target(folder):
    import gi
    gi.require_version('Gtk', '4.0')
    from gi.repository import Gtk, GLib
    folder = Path(folder)
    app = Gtk.Application(application_id='io.github.franklima260.LiveTyper.BenchmarkTarget')
    def activate(app):
        window = Gtk.ApplicationWindow(application=app, title='LiveTyper benchmark — generated text only', default_width=640, default_height=240)
        field = Gtk.TextView()
        field.set_wrap_mode(Gtk.WrapMode.WORD_CHAR)
        buffer = field.get_buffer()
        def changed(buf):
            with (folder / 'field.jsonl').open('a') as out:
                out.write(json.dumps({'time': time.monotonic(), 'text': buf.get_text(buf.get_start_iter(), buf.get_end_iter(), True)}) + '\n')
        buffer.connect('changed', changed)
        window.set_child(field)
        window.present()
        field.grab_focus()
        def heartbeat():
            clear = folder / 'clear'
            if clear.exists():
                buffer.set_text('')
                clear.unlink()
            tmp = folder / 'focus.tmp'
            tmp.write_text(json.dumps({'time': time.monotonic(), 'active': window.is_active() and field.has_focus()}))
            tmp.replace(folder / 'focus.json')
            return True
        GLib.timeout_add(25, heartbeat)
    app.connect('activate', activate)
    app.run([sys.argv[0]])


def run(binary, corpus, models, folder):
    folder = Path(folder).resolve()
    folder.mkdir(parents=True, exist_ok=True)
    (folder / 'provenance.json').write_text(json.dumps({'binary_sha256': hashlib.sha256(Path(binary).read_bytes()).hexdigest(), 'fixture_sha256': hashlib.sha256((Path(corpus) / 'tts-05s.wav').read_bytes()).hexdigest()}, indent=2) + '\n')
    config = folder / 'config/livetyper'
    config.mkdir(parents=True, exist_ok=True)
    (config / 'settings.toml').write_text('talk_key = "F8"\nmicrophone_open = "always"\nmodels_dir = ' + json.dumps(str(Path(models).resolve())) + '\n')
    fixture = Path(corpus).resolve() / 'tts-05s.wav'
    reference = fixture.with_suffix('.txt').read_text().strip()
    with wave.open(str(fixture)) as audio:
        hold = audio.getnframes() / audio.getframerate() + .15
    env = dict(os.environ, XDG_CONFIG_HOME=str(folder / 'config'), XDG_DATA_HOME=str(folder / 'data'), LIVETYPER_TEST_AUDIO=str(fixture))
    children = []
    results = []
    keyboard = None
    def focused():
        try:
            state = json.loads((folder / 'focus.json').read_text())
            return state['active'] and time.monotonic() - state['time'] < .3
        except (OSError, ValueError):
            return False
    def key(code, down):
        keyboard.write(struct.pack('@llHHi', 0, 0, 1, code, int(down)))
        keyboard.write(struct.pack('@llHHi', 0, 0, 0, 0, 0))
    def wait(seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if not focused():
                raise RuntimeError('Benchmark target lost focus; aborting insertion replay')
            time.sleep(min(.02, max(0, end - time.monotonic())))
    def events():
        path = folder / 'field.jsonl'
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []
    def clear():
        (folder / 'clear').touch()
        end = time.monotonic() + 2
        while (folder / 'clear').exists():
            if time.monotonic() > end:
                raise RuntimeError('Test field did not clear')
            wait(.03)
        return len(events())
    def process_cost(before):
        measured = _metrics.resources([before, _proc.snapshot(app.pid)], os.sysconf('SC_CLK_TCK'))
        return {key: measured[key] for key in ['cpu_s', 'wall_s', 'gpu_engine_s', 'rss_start_kib', 'rss_end_kib']}
    def finish(name, released, offset, expected, before):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            wait(.05)
            changes = [e for e in events()[offset:] if e['text']]
            after_release = [e for e in changes if e['time'] >= released]
            if after_release and time.monotonic() - changes[-1]['time'] > .4:
                row = {'name': name, 'released': released, 'release_to_first_ms': (after_release[0]['time'] - released) * 1000, 'release_to_last_ms': (changes[-1]['time'] - released) * 1000, 'text': changes[-1]['text'], 'reference': expected}
                row['process_cost'] = process_cost(before)
                results.append(row)
                (folder / 'results.json').write_text(json.dumps(results, indent=2) + '\n')
                print(json.dumps(row), flush=True)
                assert _metrics.words(row['text']) == _metrics.words(expected), f'{name}: inserted words differ from the fixture'
                return
        raise RuntimeError(f'{name}: no insertion within desktop release budget')
    try:
        with (folder / 'app.stderr').open('w') as stderr:
            app = subprocess.Popen([str(Path(binary).resolve())], env=env, stdout=subprocess.DEVNULL, stderr=stderr, start_new_session=True)
            children.append(app)
            field = subprocess.Popen([sys.executable, __file__, 'target', str(folder)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
            children.append(field)
            deadline = time.monotonic() + 10
            log = folder / 'data/livetyper/livetyper.log'
            while not focused() or not log.exists() or 'Talk Key observes' not in log.read_text():
                if time.monotonic() > deadline or any(c.poll() is not None for c in children):
                    raise RuntimeError('Desktop benchmark failed to start or focus')
                time.sleep(.05)
            import re
            device = re.search(r'Talk Key observes (/dev/input/event\d+)', log.read_text())[1]
            with open(device, 'wb', buffering=0) as keyboard:
                for name in ['cold', 'warm-1', 'warm-2', 'warm-3']:
                    offset = clear()
                    before = _proc.snapshot(app.pid)
                    key(66, True)
                    wait(hold)
                    released = time.monotonic()
                    key(66, False)
                    finish(name, released, offset, reference, before)
                for name, duration in [('short-tap', .08), ('cancel', 1.2)]:
                    offset = clear()
                    key(66, True)
                    wait(duration)
                    if name == 'cancel':
                        key(1, True)
                        wait(.03)
                        key(1, False)
                    key(66, False)
                    wait(1.5)
                    assert not any(e['text'] for e in events()[offset:]), f'{name} inserted text'
                    results.append({'name': name, 'text': '', 'passed': True})
                offset = clear()
                before = _proc.snapshot(app.pid)
                key(66, True)
                wait(hold)
                key(66, False)
                wait(.03)
                key(66, True)
                wait(hold)
                released = time.monotonic()
                key(66, False)
                # Ignore the first paste; measure the second paste from its release.
                finish('rapid-follow-up', released, offset, reference + ' ' + reference, before)
    finally:
        # Stop this benchmark's process groups, including an in-flight ydotool client.
        for child in children:
            if child.poll() is None:
                os.killpg(child.pid, signal.SIGTERM)
                try:
                    child.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    os.killpg(child.pid, signal.SIGKILL)
                    child.wait()
        if keyboard is not None:
            # The with-block may already have closed the device on an exception.
            try:
                with open(keyboard.name, 'wb', buffering=0) as keyboard:
                    key(66, False)
                    key(1, False)
            except OSError:
                pass


if __name__ == '__main__':
    if sys.argv[1] == 'target':
        target(sys.argv[2])
    elif sys.argv[1] == 'run':
        run(*sys.argv[2:])
    else:
        raise SystemExit(__doc__)
