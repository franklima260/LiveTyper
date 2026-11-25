# Scratch Pad microphone meter research

Desktop meters make quiet input easier to read with a display range, smoothing and a separate peak marker. Those are independent choices. A display floor is the lowest level the scale can show. A noise floor is the background level measured for a particular mic, gain and room. A gate suppresses a signal or reading based on a threshold. Smoothing changes how a reading moves over time. Digital silence is a block of zero-valued samples, which has zero linear RMS and a level of −∞ dBFS. A missing capture block carries no level measurement. [OBS mixer guide](https://obsproject.com/kb/audio-mixer-guide#indicators) · [OBS noise gate](https://obsproject.com/kb/noise-gate-filter) · [W3C audio source statistics](https://www.w3.org/TR/webrtc-stats/#dom-rtcaudiosourcestats-audiolevel)

## Comparable implementations

- **GNOME Settings** requests a 25 Hz PulseAudio peak-detection stream, equivalent to one peak sample every 40 ms. The widget uses the latest available peak sample and applies an exponential moving average, with 30% of the new reading and 70% of the previous display. It skips updates when a read returns no sample and explicitly clears the display on stream suspension or removal. Its widget has no fixed RMS gate. [GNOME level bar source](https://raw.githubusercontent.com/GNOME/gnome-control-center/main/panels/sound/cc-level-bar.c)
- **OBS Studio** documents a sample-peak bar with configurable fall-off down to its −60 dBFS display floor, a 20-second peak marker and a separate 300 ms RMS indicator. Its optional noise gate alters the source audio and has separate opening and closing thresholds. OBS advises setting the closing threshold above the background level and the opening threshold just below the voice level. The mixer scale and the gate have different jobs. [OBS mixer guide](https://obsproject.com/kb/audio-mixer-guide#indicators) · [OBS technical details](https://obsproject.com/kb/audio-mixer-technical-details) · [OBS noise gate](https://obsproject.com/kb/noise-gate-filter)
- **Audacity’s documented Meter Toolbars** offer a configurable lower end of the dB scale, a choice of gradient or RMS display and a separate refresh-rate setting. The recording meter supports input monitoring without recording. [Audacity Meter Toolbars](https://manual.audacityteam.org/man/meter_toolbar.html#Options) · [Audacity Interface Preferences](https://manual.audacityteam.org/man/interface_preferences.html#Display)
- **WebRTC** specifies a linear RMS-based local audio level, with zero representing silence and the averaging interval left to implementations. Source energy and sample duration can produce RMS over a chosen interval. The WebRTC library’s `AudioLevel` uses maximum absolute sample values, publishes every 11 input frames (about 110 ms for 10 ms frames), and carries forward one quarter of the peak between reports. Its source documents the resulting difference from the W3C energy formula. [W3C audio source statistics](https://www.w3.org/TR/webrtc-stats/#dom-rtcaudiosourcestats-audiolevel) · [WebRTC implementation](https://webrtc.googlesource.com/src/+/refs/heads/main/audio/audio_level.cc#62) · [WebRTC header](https://webrtc.googlesource.com/src/+/refs/heads/main/audio/audio_level.h)
- **EBU Tech 3341** sets ungated 400 ms and 3 s windows for momentary and short-term broadcast loudness. Its integrated loudness calculation excludes low-level blocks using absolute and relative gates. The −70 LUFS absolute threshold applies to integrated programme loudness and uses a different measure from microphone sample peak or RMS dBFS. [EBU Tech 3341, sections 2.2–2.3](https://tech.ebu.ch/docs/tech/tech3341.pdf#page=5)

## What the evidence says about LiveTyper

The Linux experiment gated each resampled block at −42 dBFS RMS before measuring its peak. The −60 dBFS peak scale, ten-segment quantization and 250 ms quiet-marker reset are separate display decisions. A block can contain a visible sample peak while its average energy falls below the gate. The live-microphone test began with a peak injected directly into the widget, then verified clearing during real room noise. It bypassed the gate on the way up and did not test a return to speech. The user subsequently reported that the meter stopped responding. The reported take has no amplitude trace to establish the cause. The prior build, which can still show room noise, was restored. [Meter implementation](../../src/meter.rs) · [Microphone capture](../../src/audio.rs)

The closest comparison is GNOME’s input-level indicator. Its short peak reports and display smoothing are a precedent for reducing jitter while retaining quiet input. OBS provides a precedent for an empty display below a fixed scale and for a separately timed peak marker. These sources give no basis for a universal −42 dBFS speech threshold. The meaningful comparison for the Scratch Pad is how each display responds to an actual quiet room, soft speech, brief peaks and pauses on the same microphone, with capture availability tracked separately from the measured level.

## Recorded-speech verification

The selected Linux design keeps the −60 dBFS display scale and applies time-based smoothing to peaks, with a 20 ms rise and 140 ms fall time constant. It clears the marker when the bar falls below its first segment, and clears both on capture closure. A display frame without a new capture batch leaves the current reading in place.

For validation we fed the public AMI-827 recording directly through the WAV capture test hook into the GTK Scratch Pad. This gives known input levels without speaker, room, or microphone calibration assumptions. The −27 dBFS peak copy starts with a first-second peak near −41 dBFS, quieter than the −40 dBFS test background. A cutoff that blanks that background would also hide the soft onset. The meter displays a stable low reading for such background and empties during digital silence.

To reproduce the test, restore the [pinned corpus](../../tests/fixtures/PERFORMANCE-CORPUS.md). Assemble a 16 kHz mono PCM16 WAV from the following sequence, using the first 80,000 samples of `ami-827.wav` for each speech segment:

1. One second of seeded uniform PCM background (Python `random.Random(260)`, integers from −327 to 327).
2. Five seconds of recorded speech scaled to a −12 dBFS peak.
3. 1.5 seconds of digital zero.
4. The same five seconds of recorded speech scaled to a −27 dBFS peak.
5. 1.5 seconds of digital zero.

On Plasma, prepare the fixture and run the ignored test with the release build environment from the [performance report](../performance.md#reproduction).

```sh
python scripts/performance.py meter-fixture target/performance/corpus target/performance/meter-recorded-speech.wav
LIVETYPER_TEST_AUDIO="$PWD/target/performance/meter-recorded-speech.wav" cargo test --release --locked --bin livetyper scratch_pad_responds_to_recorded_speech_and_pauses -- --ignored --nocapture
```

The fixture SHA-256 is `fa8c394059bd1f260b6f485aff45000fb77d38f2f33dd35325f7bbd96140ce35`.
Both speech samples raised the bar within 40 ms of their fixture segment start. Both
digital pauses cleared the bar and marker. The deterministic unit test also exercises
the approximately 43 ms capture cadence. A subsequent live Dictation confirmed that
the meter felt better on the test laptop.
