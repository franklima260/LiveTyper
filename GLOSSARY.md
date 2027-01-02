# LiveTyper

LiveTyper is a local dictation app for Windows and Linux. You speak, and it types your words into any text box. It shows each word while you speak.

## Language

**Dictation**:
One session in which the user speaks and the app changes the speech into text for a text box.
_Avoid_: Text to speech, voice typing, transcription

**Talk Key**:
The key combination that the user holds down to speak during a Dictation.
_Avoid_: Hotkey, push-to-talk button, shortcut

**Scratch Pad**:
The app's own read-only window that shows the Draft during a Dictation.
_Avoid_: Overlay, preview window, popup

**Draft**:
The text of the current Dictation, as the Scratch Pad shows it before it goes into the Target Text Box.
_Avoid_: Preview, transcript, partial result

**Recast**:
A new decode of the audio of a Dictation with more context, whose result corrects the Draft. Recasts repeat while the user speaks, and one last Recast runs when the user releases the Talk Key.
_Avoid_: Final pass, re-decode, second pass

**Unchecked Word**:
A word in the Draft that came from the live decode and that no Recast has checked yet. The Scratch Pad shows Unchecked Words differently from the other words of the Draft.
_Avoid_: Tentative word, partial, grey text

**Word List**:
The user's own names and jargon, one per line in a text file, that the Recast listens for. On Linux it is the Spellcheck app's list. The tray menu calls it "my words".
_Avoid_: Custom dictionary, vocabulary, glossary

**Fix a Word**:
The panel where the user corrects a word of a Dictation with the keyboard, before or after it goes into the Target Text Box.
_Avoid_: Editor, correction window, review

**Automatic Fix**:
A rule that the user made in Fix a Word: each time LiveTyper hears one text, it types another. It compares the text only, never the sound.
_Avoid_: Replacement rule, autocorrect, snippet

**Follow-up Dictation**:
A Dictation that the user starts while the last Dictation still finishes, or soon after it, into the same Target Text Box. Its text continues the text of the last Dictation.
_Avoid_: Restrike, second Dictation

**Target Text Box**:
The text box that has the focus when the user releases the Talk Key, and that receives the final Draft.
_Avoid_: Target field, input, focused window

**Text Trace**:
An optional record, in memory only, of how the last Dictations became the pasted text: the live words, each Recast, the paste and what the Target Text Box showed afterwards. It is for debugging, and the user exports only the parts they choose.
_Avoid_: Debug log, transcript log, text log

**Minimum Device**:
The weakest PC on which the app must work in real time: an x86-64 laptop from 2020 or newer, with 4 CPU cores, 8 GB RAM and integrated graphics only.
_Avoid_: Low-end PC, target hardware
