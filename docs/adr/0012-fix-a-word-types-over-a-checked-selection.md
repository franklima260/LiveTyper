# Fix a Word holds the paste, or types over a selection that it checked

The Word List does not fix every word (ADR 0011), so the user must be able to correct one quickly, and teach LiveTyper in the same step. On KDE, keeping the modifier of the Talk Key down after the release holds the paste and opens the Fix a Word panel. A paste already waits until the modifiers are up, so a normal release loses no time.

After the paste, KDE gives no way to change text in another app. LiveTyper selects as many characters backwards as it typed, has the app copy them with Ctrl+Insert, and types over them only if the copy is the dictated text. It tries one character first, so that an app where Shift+Left does something else gets one wrong key and not a hundred. Terminals get no keys at all: the KWin script now also reports the window class for that. In every other case the corrected text goes to the clipboard.

An Automatic Fix ("every time") is off by default and made one by one by the user. It matches whole words by text.

## Considered Options

- Selecting the whole text box, as Spellcheck does. Rejected: it would replace text that LiveTyper did not write, and its formatting.
- Undo in the app, then a new paste. Rejected: apps group typed text into undo steps in different ways, so it can remove too much or too little.
- Fixing words by sound without asking. Rejected in ADR 0011.

## Consequences

- `wl-clipboard-rs` is a new dependency. Klipper can only give back text, so a copied picture would be lost.
- The dictated text goes through the clipboard during a fix after the paste, so the clipboard history of KDE can keep it.
- An Automatic Fix also changes the heard word where it was right.
- GNOME and Windows do not have Fix a Word yet.
