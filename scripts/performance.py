#!/usr/bin/env python3
"""Prepare generated-speech corpus and sample a benchmark's process/thread resources.

prepare SOURCE OUTPUT; run OUTPUT.json BINARY [ARG...]
WAV sources must be public/generated, never private dictation recordings.
"""
import array
import hashlib
import json
import os
from pathlib import Path
import random
import shutil
import subprocess
import sys
import threading
import tempfile
import tarfile
import time
import wave


def prepare(source, output, ami=None):
    source, output = Path(source), Path(output)
    output.mkdir(parents=True, exist_ok=True)
    names = ['tts-05s', 'tts-15s', 'tts-30s', 'tts-60s', 'tts-recast-number', 'tts-recast-quiet', 'tts-recast-tail']
    manifest = {}
    for name in names:
        for ext in ['wav', 'txt']:
            src = source / f'{name}.{ext}'
            shutil.copyfile(src, output / src.name)
            manifest[src.name] = hashlib.sha256(src.read_bytes()).hexdigest()
    def load(name):
        with wave.open(str(output / f'{name}.wav')) as w:
            assert (w.getframerate(), w.getnchannels(), w.getsampwidth()) == (16000, 1, 2)
            samples = array.array('h', w.readframes(w.getnframes()))
        if sys.byteorder != 'little':
            samples.byteswap()
        return samples
    def save(name, samples, reference):
        pcm = array.array('h', (max(-32768, min(32767, int(s))) for s in samples))
        if sys.byteorder != 'little':
            pcm.byteswap()
        with wave.open(str(output / f'{name}.wav'), 'wb') as w:
            w.setparams((1, 2, 16000, 0, 'NONE', 'not compressed'))
            w.writeframes(pcm.tobytes())
        (output / f'{name}.txt').write_text(reference)
    def text(name):
        return (output / f'{name}.txt').read_text().strip()
    save('quiet', (s * .15 for s in load('tts-15s')), text('tts-15s'))
    rng = random.Random(260)
    save('noisy', (s + rng.uniform(-1, 1) * 1600 for s in load('tts-30s')), text('tts-30s'))
    save('pauses', list(load('tts-05s')) + [0] * 48000 + list(load('tts-recast-tail')), text('tts-05s') + ' ' + text('tts-recast-tail'))
    save('silence', [0] * 32000, '')
    # Repeated short fixture measures warm behavior separately from the cold start.
    save('warm-short', load('tts-05s'), text('tts-05s'))
    clips = ['tts-05s', 'warm-short', 'tts-15s', 'tts-30s', 'tts-60s', 'tts-recast-number', 'quiet', 'noisy', 'pauses', 'silence']
    if ami:
        # Optional public AMI excerpts already downloaded for earlier testing.
        ami = Path(ami)
        wanted = [827, 2852, 4533, 6016]
        references = {}
        for metadata in ami.glob('rows*.json'):
            for row in json.loads(metadata.read_text()).get('rows', []):
                if row['row_idx'] in wanted:
                    references[row['row_idx']] = row['row']['text']
        for index in wanted:
            name = f'ami-{index}'
            shutil.copyfile(ami / 'clips' / f'ami-{index}-16.wav', output / f'{name}.wav')
            (output / f'{name}.txt').write_text(references[index])
            clips.append(name)
    (output / 'clips.txt').write_text('\n'.join(clips) + '\n')
    for name in clips:
        manifest[f'{name}.wav'] = hashlib.sha256((output / f'{name}.wav').read_bytes()).hexdigest()
        manifest[f'{name}.txt'] = hashlib.sha256((output / f'{name}.txt').read_bytes()).hexdigest()
        upsampled = output / f'{name}.48k.wav'
        subprocess.run(['ffmpeg', '-nostdin', '-v', 'error', '-y', '-i', str(output / f'{name}.wav'), '-ar', '48000', str(upsampled)], check=True)
        manifest[upsampled.name] = hashlib.sha256(upsampled.read_bytes()).hexdigest()
    (output / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    print(f'Prepared {len(clips)} clips in {output}')


def restore(archive, output):
    """Restore the exact corpus, including resampled WAVs, without a TTS dependency."""
    output = Path(output)
    output.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive) as tar:
        members = tar.getmembers()
        assert all(m.isfile() and Path(m.name).name == m.name for m in members), 'Expected flat corpus files'
        tar.extractall(output, members=members, filter='data')
    manifest = json.loads((output / 'manifest.json').read_text())
    pinned = Path(__file__).resolve().parents[1] / 'docs/performance/corpus-manifest.json'
    if pinned.exists():
        assert manifest == json.loads(pinned.read_text()), 'Corpus differs from the pinned baseline'
    for name, expected in manifest.items():
        assert hashlib.sha256((output / name).read_bytes()).hexdigest() == expected, f'Corrupt corpus file: {name}'
    print(f'Restored and verified {len(manifest)} corpus files in {output}')


def supplement(corpus, output):
    """A long digital-silence case and the pinned speech/pause case for scheduling probes."""
    corpus, output = Path(corpus), Path(output)
    output.mkdir(parents=True, exist_ok=True)
    for suffix in ['wav', '48k.wav', 'txt']:
        shutil.copyfile(corpus / f'pauses.{suffix}', output / f'pauses.{suffix}')
    for rate, suffix in [(16000, 'wav'), (48000, '48k.wav')]:
        with wave.open(str(output / f'silence-long.{suffix}'), 'wb') as w:
            w.setparams((1, 2, rate, 0, 'NONE', 'not compressed'))
            w.writeframes(bytes(rate * 30 * 2))
    (output / 'silence-long.txt').write_text('')
    (output / 'clips.txt').write_text('silence-long\npauses\n')
    manifest = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(output.iterdir()) if p.name != 'manifest.json'}
    (output / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')


def reference(binary, models, corpus, output):
    corpus = Path(corpus)
    output = Path(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    result = {'method': 'Full-clip Parakeet word times on the exact resampled capture waveform; approximate speech timing, shared by both builds.', 'cases': {}}
    for name in (corpus / 'clips.txt').read_text().splitlines():
        result['cases'][name] = {'audio_sha256': hashlib.sha256((corpus / f'{name}.48k.wav').read_bytes()).hexdigest(), 'words': []}
    with output.with_suffix('.stderr').open('w') as stderr:
        child = subprocess.Popen([binary, 'reference', models, str(corpus)], stdout=subprocess.PIPE, stderr=stderr, text=True)
        for line in child.stdout:
            fields = line.rstrip('\n').split('\t', 4)
            if fields[0] == 'REF':
                _, name, start, end, text = fields
                result['cases'][name]['words'].append({'start': int(start), 'end': int(end), 'text': text})
        assert child.wait() == 0, 'Word-timing reference decode failed'
    output.write_text(json.dumps(result, indent=2) + '\n')


def snapshot(pid):
    base = Path(f'/proc/{pid}')
    threads = {}
    for p in (base / 'task').iterdir():
        try:
            stat = (p / 'stat').read_text().rsplit(')', 1)[1].split()
            status = dict(line.split(':', 1) for line in (p / 'status').read_text().splitlines() if ':' in line)
            threads[p.name] = {'name': (p / 'comm').read_text().strip(), 'cpu_ticks': int(stat[11]) + int(stat[12]), 'voluntary': int(status['voluntary_ctxt_switches']), 'involuntary': int(status['nonvoluntary_ctxt_switches'])}
        except (FileNotFoundError, ProcessLookupError):
            pass
    stat = (base / 'stat').read_text().rsplit(')', 1)[1].split()
    status = dict(line.split(':', 1) for line in (base / 'status').read_text().splitlines() if ':' in line)
    if 'VmRSS' not in status:
        raise ProcessLookupError(pid)
    gpu = {}
    for fd in (base / 'fdinfo').iterdir():
        try:
            info = dict(line.split(':', 1) for line in fd.read_text().splitlines() if ':' in line)
            # Deduplicate dup() descriptors by DRM client, rather than counting each fd.
            if 'drm-client-id' in info:
                gpu[info['drm-client-id'].strip()] = {k: v.strip() for k, v in info.items() if k.startswith('drm-')}
        except (OSError, ValueError):
            pass
    return {'time': time.monotonic(), 'cpu_ticks': int(stat[11]) + int(stat[12]), 'rss_kib': int(status['VmRSS'].split()[0]), 'threads': threads, 'gpu': gpu}


def run(output, command, duration=None, env=None):
    output = Path(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    with output.with_suffix('.stderr').open('w') as stderr:
        child = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=stderr, text=True, bufsize=1, env=env)
        observations, events = [], []
        def collect():
            while child.poll() is None:
                try:
                    observations.append(snapshot(child.pid))
                except (OSError, ProcessLookupError):
                    pass
                time.sleep(.1)
        sampler = threading.Thread(target=collect)
        sampler.start()
        timer = None
        if duration is not None:
            timer = threading.Timer(duration, child.terminate)
            timer.start()
        for line in child.stdout:
            event = {'time': time.monotonic(), 'line': line.rstrip('\n')}
            if line.startswith(('BEGIN', 'END', 'RELEASE', 'RESULT')):
                try:
                    event['resources'] = snapshot(child.pid)
                except OSError:
                    pass
            events.append(event)
            if line.startswith(('RESULT', 'RESAMPLE', 'BEGIN', 'END')):
                print(line.rstrip(), flush=True)
        code = child.wait()
        sampler.join()
        if timer:
            timer.cancel()
    effective_env = env if env is not None else os.environ
    keys = ['BENCH_CAPTURE_48K', 'BENCH_CAPTURE_BLOCK_MS', 'BENCH_CAPTURE_BLOCK_FRAMES', 'BENCH_LIVE_THREADS', 'BENCH_RECAST_THREADS', 'BENCH_FILTER', 'BENCH_CPU', 'BENCH_TRACE', 'TRANSCRIBE_BACKENDS', 'GGML_VK_VISIBLE_DEVICES']
    configuration = {key: effective_env[key] for key in keys if key in effective_env}
    result = {'command': command, 'configuration': configuration, 'elapsed_s': time.monotonic() - started, 'exit_code': code, 'clock_ticks': os.sysconf('SC_CLK_TCK'), 'binary_sha256': hashlib.sha256(Path(command[0]).read_bytes()).hexdigest(), 'events': events, 'samples': observations}
    output.write_text(json.dumps(result, indent=2) + '\n')
    if code and not (duration is not None and code == -15):
        raise SystemExit(f'Benchmark exited {code}; inspect {output.with_suffix(".stderr")}')


def app(output, binary, microphone, seconds):
    """A separate D-Bus session/config prevents interaction with the installed instance."""
    with tempfile.TemporaryDirectory(prefix='livetyper-bench-') as folder:
        root = Path(folder)
        config = root / 'config' / 'livetyper'
        config.mkdir(parents=True)
        (config / 'settings.toml').write_text(f'talk_key = "Ctrl+Shift+F12"\nmicrophone_open = "{microphone}"\n')
        bus = subprocess.Popen(['dbus-daemon', '--session', '--nofork', '--print-address=1'], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        try:
            address = bus.stdout.readline().strip()
            assert address, 'D-Bus failed to start'
            env = dict(os.environ, DBUS_SESSION_BUS_ADDRESS=address, XDG_CONFIG_HOME=str(root / 'config'), XDG_DATA_HOME=str(root / 'data'))
            run(output, [binary], float(seconds), env)
            log = root / 'data' / 'livetyper' / 'livetyper.log'
            if log.exists():
                shutil.copyfile(log, Path(output).with_suffix('.app.log'))
        finally:
            bus.terminate()
            bus.wait(timeout=5)


def meter_fixture(corpus, output):
    """Prepare the recorded-speech and silence sequence for the Scratch Pad test."""
    with wave.open(str(Path(corpus) / 'ami-827.wav')) as source:
        assert (source.getnchannels(), source.getsampwidth(), source.getframerate()) == (1, 2, 16000)
        speech = array.array('h', source.readframes(80000))
    if sys.byteorder != 'little':
        speech.byteswap()
    assert len(speech) == 80000
    source_peak = max(map(abs, speech))

    def scale(dbfs):
        gain = 32767 * 10 ** (dbfs / 20) / source_peak
        return array.array('h', (round(sample * gain) for sample in speech))

    rng = random.Random(260)
    background = array.array('h', (rng.randint(-327, 327) for _ in range(16000)))
    silence = array.array('h', [0]) * 24000
    fixture = background + scale(-12) + silence + scale(-27) + silence
    if sys.byteorder != 'little':
        fixture.byteswap()
    with wave.open(output, 'wb') as wav:
        wav.setparams((1, 2, 16000, 0, 'NONE', 'not compressed'))
        wav.writeframes(fixture.tobytes())


if __name__ == '__main__':
    if sys.argv[1] == 'prepare':
        prepare(*sys.argv[2:])
    elif sys.argv[1] == 'restore':
        restore(*sys.argv[2:])
    elif sys.argv[1] == 'supplement':
        supplement(*sys.argv[2:])
    elif sys.argv[1] == 'meter-fixture':
        meter_fixture(*sys.argv[2:])
    elif sys.argv[1] == 'reference':
        reference(*sys.argv[2:])
    elif sys.argv[1] == 'run':
        run(sys.argv[2], sys.argv[3:])
    elif sys.argv[1] == 'app':
        app(*sys.argv[2:])
    else:
        raise SystemExit(__doc__)
