# The Word List biases the Recast and is shared with Spellcheck

The speech models change jargon into common words. Since crate version 0.5.0, transcribe-cpp can raise the score of listed words while Parakeet decodes, so LiveTyper gives each Recast the user's Word List. The Recast makes the final text in the normal case. At 0.6.0 the live model ignores such a list, so it does not get one.

On Linux the Word List is the Spellcheck app's file, `spellcheck/words.txt` in the configuration directory. A word that is jargon to one app is jargon to the other, and a plain text file needs no link between the two programs: LiveTyper works the same when Spellcheck is not installed. Spellcheck is not on Windows, so the file is in LiveTyper's own folder there. Each Dictation reads the file again, so a new word works at once.

## Considered Options

- Replacing words that sound like a listed word, after the decode. Rejected: it also changes correct words. A user of Handy, which has such a step, reported [about 2,170 replacements in 1,500 correct French dictations](https://github.com/cjpais/Handy/issues/2436).
- A separate list for LiveTyper on Linux. Rejected: the user would add each word twice.

## Consequences

- The bonus applies only after the model itself chooses the start of a listed word. A word that it hears as something else from the start stays wrong.
- The size of the bonus is fixed in the runtime.
- The runtime refuses a Recast if a listed word is one of its control tokens, so LiveTyper leaves out lines with `<` or `[`.
