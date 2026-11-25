# Performance and quality corpus

`performance-corpus.tar.xz` preserves the exact public/generated audio and reference
text used for the resource-efficiency baseline. It contains no private Dictations.
Restore it with:

```sh
python scripts/performance.py restore tests/fixtures/performance-corpus.tar.xz target/performance/corpus
```

The bundle includes the original 16 kHz mono PCM fixtures, deterministic quiet/noisy
and pause variants, warm repetition, silence, and the 48 kHz versions used to exercise
the production resampler. The manifest hashes whole files. Keeping the resampled WAVs
in the bundle avoids requiring the same FFmpeg or speech synthesizer to reproduce them.
The source TTS fixtures were recovered from an earlier LiveTyper test workspace;
their original synthesizer version was not recorded. Their exact waveform is preserved here.

The four `ami-*` excerpts and their reference transcripts are from the **AMI Meeting
Corpus**, credited to the **AMI Project consortium**, via the `edinburghcstr/ami`
Hugging Face dataset's `sdm` test configuration. The original recordings and transcripts
are available under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), as stated
by the [official AMI corpus website](https://groups.inf.ed.ac.uk/ami/corpus/).
See also J. Carletta (2006), *Announcing the AMI Meeting Corpus*, ELRA Newsletter
11(1), pp. 3–5 ([official overview](https://groups.inf.ed.ac.uk/ami/corpus/overview.shtml)).

Modifications to those excerpts: conversion to mono 16-bit PCM at 16 kHz, and a
separate resampled 48 kHz copy for the capture-path benchmark. Dataset row IDs,
meeting/audio identifiers and source intervals are in
`docs/performance/corpus-provenance.json`. Attribution does not imply endorsement.
