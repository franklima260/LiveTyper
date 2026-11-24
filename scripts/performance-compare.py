#!/usr/bin/env python3
"""Compare compact summary files. Flags text changes and latency regressions for review."""
import argparse
from collections import defaultdict
import json
import statistics


def groups(paths, key):
    output = defaultdict(list)
    for path in paths:
        for run in json.load(open(path)):
            for item in run[key]:
                output[item['name']].append(item)
    return output


def distribution(rows, key):
    values = [r[key] for r in rows if r.get(key) is not None and r[key] >= 0]
    return {'median': statistics.median(values), 'min': min(values), 'max': max(values), 'n': len(values)} if values else None


def compare(baseline, candidate):
    base_clips, new_clips = groups(baseline, 'clips'), groups(candidate, 'clips')
    report = {'clips': [], 'stages': [], 'requires_review': []}
    for name, before in base_clips.items():
        after = new_clips.get(name, [])
        if not after:
            report['requires_review'].append(f'{name}: missing candidate measurements')
            continue
        row = {'name': name, 'baseline_texts': sorted({r['text'] for r in before}), 'candidate_texts': sorted({r['text'] for r in after})}
        for key in ['word_errors', 'release_to_final_ms', 'first_visible_ms', 'visible_word_p95_ms', 'checked_word_p95_ms', 'checked_revisions_before_release', 'recasts']:
            b, a = distribution(before, key), distribution(after, key)
            row[key] = {'baseline': b, 'candidate': a}
            if key.endswith('_ms') and b and a and a['median'] - b['median'] > max(100, b['median'] * .1):
                report['requires_review'].append(f'{name}: {key} increased beyond 10% and 100 ms')
            if key.endswith('_ms') and b and a and a['max'] - b['max'] > max(100, b['max'] * .1):
                report['requires_review'].append(f'{name}: {key} tail increased beyond 10% and 100 ms')
            if key in ['word_errors', 'checked_revisions_before_release'] and b and a and a['median'] > b['median']:
                report['requires_review'].append(f'{name}: {key} increased')
        if set(row['candidate_texts']) - set(row['baseline_texts']):
            report['requires_review'].append(f'{name}: changed output text; inspect paired word/number errors')
        report['clips'].append(row)
    base_stages, new_stages = groups(baseline, 'stages'), groups(candidate, 'stages')
    for name, before in base_stages.items():
        after = new_stages.get(name, [])
        if not after:
            continue
        row = {'name': name}
        for key in ['cpu_s', 'wall_s', 'one_core_percent', 'rss_peak_kib', 'gpu_reported_total_peak_kib', 'gpu_engine_s']:
            b, a = distribution(before, key), distribution(after, key)
            row[key] = {'baseline': b, 'candidate': a, 'reduction_percent': 100 * (1 - a['median'] / b['median']) if b and a and b['median'] else None}
        report['stages'].append(row)
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline', nargs='+', required=True)
    parser.add_argument('--candidate', nargs='+', required=True)
    args = parser.parse_args()
    print(json.dumps(compare(args.baseline, args.candidate), indent=2))
