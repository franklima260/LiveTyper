"""Checks for the measurement and quality calculations used to accept optimizations."""
import importlib.util
from pathlib import Path
import unittest


spec = importlib.util.spec_from_file_location('summary', Path(__file__).parents[1] / 'scripts/performance-summary.py')
summary = importlib.util.module_from_spec(spec)
spec.loader.exec_module(summary)


class PerformanceMetrics(unittest.TestCase):
    def test_word_timing_preserves_omission_and_checked_coverage(self):
        expected = summary.words('the train leaves')
        anchors = [{'text': text, 'end': end} for text, end in [('the', 100), ('train', 200), ('leaves', 300)]]
        result = summary.word_lags(expected, anchors, [(400, 'the', 'train')], 'the train', 600)
        self.assertEqual(result['eligible_words'], 3)
        self.assertEqual(result['visible_lags_ms'], [300, 200])
        self.assertEqual(result['checked_lags_ms'], [300, 400])

    def test_numeric_forms_and_meaningful_negation(self):
        self.assertEqual(summary.words('At 9:30.'), summary.words('at nine thirty'))
        self.assertNotEqual(summary.words("You can't."), summary.words('You can.'))
        self.assertEqual(summary.edits(summary.words("You can't"), summary.words('You can')), 1)

    def test_word_errors_include_omissions_and_duplicates(self):
        expected = summary.words('bring the final copy')
        self.assertEqual(summary.edits(expected, summary.words('bring the copy')), 1)
        self.assertEqual(summary.edits(expected, summary.words('bring the the final copy')), 1)
        self.assertEqual(summary.edits([], summary.words('invented words')), 2)

    def test_resources_use_process_cpu_and_new_gpu_clients(self):
        a = {'time': 10, 'cpu_ticks': 100, 'rss_kib': 1000, 'threads': {}, 'gpu': {}}
        b = {'time': 12, 'cpu_ticks': 250, 'rss_kib': 1200, 'threads': {}, 'gpu': {'7': {'drm-engine-render': '500000000 ns', 'drm-engine-capacity-video': '2'}}}
        result = summary.resources([a, b], 100)
        self.assertEqual(result['cpu_s'], 1.5)
        self.assertEqual(result['one_core_percent'], 75)
        self.assertEqual(result['gpu_engine_s'], .5)
        self.assertEqual(result['rss_peak_kib'], 1200)

    def test_gpu_counter_comparison_subtracts_previous_work(self):
        a = {'time': 10, 'cpu_ticks': 0, 'rss_kib': 1000, 'threads': {}, 'gpu': {'7': {'drm-engine-render': '400000000 ns'}}}
        b = {'time': 12, 'cpu_ticks': 0, 'rss_kib': 1000, 'threads': {}, 'gpu': {'7': {'drm-engine-render': '500000000 ns'}}}
        self.assertAlmostEqual(summary.resources([a, b], 100)['gpu_engine_s'], .1)


if __name__ == '__main__':
    unittest.main()
