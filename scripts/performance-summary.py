#!/usr/bin/env python3
"""Summarize raw benchmark observations; preserve per-clip text for paired review."""
import json
import difflib
import hashlib
from pathlib import Path
import re
import sys


ONES = 'zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen'.split()
TENS = 'zero ten twenty thirty forty fifty sixty seventy eighty ninety'.split()


def words(text):
    out = []
    for w in re.findall(r"[\w’']+", text.lower()):
        w = w.replace("'", '').replace('’', '')
        if w.isdecimal() and int(w) < 100:
            n = int(w)
            if n == 0 and len(w) > 1:
                continue
            out.extend([ONES[n]] if n < 20 else [TENS[n // 10]] + ([ONES[n % 10]] if n % 10 else []))
        else:
            out.append(w)
    return out


def edits(reference, actual):
    prev = list(range(len(actual) + 1))
    for i, rw in enumerate(reference):
        row = [i + 1]
        for j, hw in enumerate(actual):
            row.append(min(prev[j] + (rw != hw), prev[j + 1] + 1, row[j] + 1))
        prev = row
    return prev[-1]


def matching_positions(expected, actual):
    """Align matching words without treating a substituted word as correct."""
    return [(i + n, j + n)
            for i, j, length in difflib.SequenceMatcher(None, expected, actual, autojunk=False).get_matching_blocks()
            for n in range(length)]


def word_lags(expected, timed_words, drafts, final_text, final_ms):
    """Approximate per-word freshness using shared offline timing anchors.

    Only matching reference words with an anchor are eligible. Report coverage so
    omissions cannot appear as faster output. Repeated phrases remain approximate.
    """
    anchors, ends = [], []
    for word in timed_words:
        expanded = words(word['text'])
        anchors.extend(expanded)
        ends.extend([word['end']] * len(expanded))
    reference_end = {i: ends[j] for i, j in matching_positions(expected, anchors)}
    seen, checked = {}, {}
    for at_ms, fixed, tentative in [*drafts, (final_ms, final_text, '')]:
        fixed_words = words(fixed)
        visible = fixed_words + words(tentative)
        for i, j in matching_positions(expected, visible):
            if i in reference_end:
                seen.setdefault(i, max(0, at_ms - reference_end[i]))
                if j < len(fixed_words):
                    checked.setdefault(i, max(0, at_ms - reference_end[i]))
    return {'eligible_words': len(reference_end), 'reference_words': len(expected),
            'visible_lags_ms': list(seen.values()), 'checked_lags_ms': list(checked.values())}


def percentile(values, fraction):
    values = sorted(values)
    return values[int((len(values) - 1) * fraction)] if values else None


def resources(samples, hz):
    if len(samples) < 2:
        return {}
    a, b = samples[0], samples[-1]
    dt = b['time'] - a['time']
    if dt <= 0:
        return {}
    threads = []
    for tid, end in b['threads'].items():
        if tid in a['threads']:
            start = a['threads'][tid]
            threads.append({'name': end['name'], 'cpu_s': (end['cpu_ticks'] - start['cpu_ticks']) / hz, 'voluntary_per_s': (end['voluntary'] - start['voluntary']) / dt})
    gpu_ns = 0
    for client, info in b['gpu'].items():
        for key, value in info.items():
            if key.startswith('drm-engine-') and not key.startswith('drm-engine-capacity-'):
                gpu_ns += int(value.split()[0]) - int(a['gpu'].get(client, {}).get(key, '0 ns').split()[0])
    cpu = (b['cpu_ticks'] - a['cpu_ticks']) / hz
    def gpu_memory(s):
        return sum(int(value.split()[0]) for client in s['gpu'].values() for key, value in client.items() if key.startswith('drm-total-'))
    return {'wall_s': dt, 'cpu_s': cpu, 'one_core_percent': 100 * cpu / dt, 'rss_start_kib': a['rss_kib'], 'rss_end_kib': b['rss_kib'], 'rss_peak_kib': max(s['rss_kib'] for s in samples), 'gpu_reported_total_start_kib': gpu_memory(a), 'gpu_reported_total_end_kib': gpu_memory(b), 'gpu_reported_total_peak_kib': max(gpu_memory(s) for s in samples), 'gpu_engine_s': gpu_ns / 1e9, 'threads': threads}


def summarize(path, corpus, timing=None):
    raw = json.loads(Path(path).read_text())
    summary = {'file': str(path), 'binary_sha256': raw['binary_sha256'], 'exit_code': raw['exit_code'], 'stages': [], 'clips': []}
    begin = None
    for e in raw['events']:
        fields = e['line'].split('\t')
        if fields[0] == 'BEGIN':
            begin = (fields[1], e)
        elif fields[0] == 'END' and begin:
            samples = [s for s in raw['samples'] if begin[1]['time'] <= s['time'] <= e['time']]
            if 'resources' in begin[1]:
                samples.insert(0, begin[1]['resources'])
            if 'resources' in e:
                samples.append(e['resources'])
            summary['stages'].append({'name': begin[0], **resources(samples, raw['clock_ticks'])})
            begin = None
        elif fields[0] == 'RESULT':
            name = fields[1]
            reference = (Path(corpus) / f'{name}.txt').read_text().strip()
            expected, actual = words(reference), words(fields[9])
            drafts = [x['line'].split('\t') for x in raw['events'] if x['line'].startswith(f'DRAFT\t{name}\t')]
            checked_revisions = 0
            checked_revisions_before_release = 0
            release = next(x['time'] for x in raw['events'] if x['line'] == f'RELEASE\t{name}')
            drafts_before_release = [x['line'].split('\t') for x in raw['events'] if x['line'].startswith(f'DRAFT\t{name}\t') and x['time'] < release]
            previous = []
            for d in drafts:
                current = words(d[3])
                if previous and current[:len(previous)] != previous:
                    checked_revisions += 1
                previous = current
            previous = []
            for d in drafts_before_release:
                current = words(d[3])
                if previous and current[:len(previous)] != previous:
                    checked_revisions_before_release += 1
                previous = current
            summary['clips'].append({'name': name, 'audio_ms': int(fields[2]), 'load_ms': int(fields[3]), 'first_live_ms': int(fields[4]), 'release_to_final_ms': int(fields[5]), 'recasts': int(fields[6]), 'recast_total_ms': int(fields[7]), 'selection': fields[8], 'text': fields[9], 'reference': reference, 'reference_words': len(expected), 'word_errors': edits(expected, actual), 'wer': edits(expected, actual) / max(1, len(expected)), 'draft_events': len(drafts), 'first_visible_ms': next((int(d[2]) for d in drafts if (d[3] + d[4]).strip()), None), 'checked_revisions_including_final': checked_revisions, 'checked_revisions_before_release': checked_revisions_before_release})
            if len(fields) >= 12:
                summary['clips'][-1].update(final_recast_ms=int(fields[10]), preview_cancel_ms=int(fields[11]))
            if len(fields) >= 13:
                summary['clips'][-1]['retained_audio_ms'] = int(fields[12])
            if timing:
                anchors = timing['cases'][name]
                capture = raw.get('configuration', {}).get('BENCH_CAPTURE_48K')
                sidecar = Path(path).parent / 'configuration.json'
                if capture is None and sidecar.exists():
                    configuration = json.loads(sidecar.read_text())
                    capture = configuration.get('engine_environment', configuration).get('BENCH_CAPTURE_48K')
                assert capture == '1', 'Word times require proven 48 kHz capture input'
                assert hashlib.sha256((Path(corpus) / f'{name}.48k.wav').read_bytes()).hexdigest() == anchors['audio_sha256']
                start = next(x['time'] for x in raw['events'] if x['line'] == f'BEGIN\t{name}')
                summary['clips'][-1]['word_timing'] = word_lags(expected, anchors['words'],
                    [(int(d[2]), d[3], d[4]) for d in drafts], fields[9], (e['time'] - start) * 1000)
                for kind in ['visible', 'checked']:
                    summary['clips'][-1][f'{kind}_word_p95_ms'] = percentile(
                        summary['clips'][-1]['word_timing'][f'{kind}_lags_ms'], .95)
    if not summary['stages']:
        # Actual app mode: exclude its first two seconds of startup/settling.
        samples = raw['samples']
        settled = [s for s in samples if s['time'] >= samples[0]['time'] + 2] if samples else []
        summary['stages'].append({'name': 'app-idle-after-settling', **resources(settled, raw['clock_ticks'])})
        summary['startup_first_two_seconds'] = resources([s for s in samples if s['time'] < samples[0]['time'] + 2], raw['clock_ticks']) if samples else {}
        log = Path(path).with_suffix('.app.log')
        if log.exists():
            lines = log.read_text().splitlines()
            start = next((float(line.split()[0]) for line in lines if 'LiveTyper ' in line and line.endswith(' started')), None)
            mic = next((float(line.split()[0]) for line in lines if 'microphone open in' in line), None)
            summary['main_log_to_microphone_ready_ms'] = (mic - start) * 1000 if start and mic else None
    return summary


if __name__ == '__main__':
    args = sys.argv[1:]
    timing = None
    if args[0] == '--word-times':
        timing = json.loads(Path(args[1]).read_text())
        args = args[2:]
    print(json.dumps([summarize(p, args[0], timing) for p in args[1:]], indent=2))
