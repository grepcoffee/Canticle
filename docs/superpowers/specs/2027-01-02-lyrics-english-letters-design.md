# Lyrics in English letters (Malayalam and Tamil)

## Problem
People who speak Malayalam or Tamil but cannot read the script cannot sing along unless
someone typed a transliteration into every song.

## What exists
- `malayalam.rs` converts both ways, but its Latin output is a search key: it is never
  displayed, and drops the word-final vowel ("und" for ഉണ്ട്).
- `languages.rs` already models transliterations (`ml-Latn`) and Looks pick languages per
  screen, including for untagged two-box slides.

## Design
A setting on the **Look** (so per screen), next to Languages: `englishLetters`:
`off` (default), `under` (English letters under the script) or `instead`.

- `english_letters::compose_for_look(items, shown, mode, rules)` replaces the
  `compose_for_output` calls. `rules` are the screen's line limit and chord stripping, so
  what is judged is what is drawn. `off` is exactly `compose_for_output` with those applied.
- Applies to text boxes with a line mostly in Malayalam or Tamil script, tagged or not,
  whichever the screen shows: a tagged translation in the script gets letters too.

### The rule: never remove text on a guess
The setting must never take lyric or verse text off the screen because of what it looks
like.

- Only a box **tagged** as the transliteration (`ml-Latn`, `ta-Latn`) takes the script's
  place. It goes under the script (`under`) or replaces it (`instead`).
- One rule decides what `instead` removes: a language's lines wholly in its script go only
  when its tagged boxes carry exactly one line for each of them (counted across all boxes of
  the language on screen, untagged ones included). Otherwise there is no telling which lines
  the letters stand for, so all of them stay beside the transliteration. The count is of the
  lines the screen shows after its line limit: letters cut off do not replace anything.
  Stored letters cover untagged script boxes too. A line the tagged
  box repeats word for word ("Amen") is replaced by that copy and not counted.
- Everything else stays, line by line: another script (a Tamil refrain under `ml-Latn`),
  mixed-script lines, citations and reference boxes.
- Untagged Latin text, in the script's box or its own, might be a hand-typed
  transliteration or might be anything. It stays.
- An untagged Latin **box** may already be the transliteration, so where one is on the slide
  no letters are generated and the screen shows the slide as with the setting off. Guessing
  here is safe: it only withholds letters. Boxes that read as English (`looks_english`) and
  boxes whose every lettered line has a chapter and verse ("John 3:16") do not count, so a
  translation or a reference does not turn the letters off. Any other Latin box does, such as
  a short footer; tagging it with its language brings the letters back. Tagged
  transliterations are used as above.
- Untagged Latin **lines inside the script's box** do not stop the letters, so a
  transliteration typed that way appears next to the generated one. Moving it to its own box,
  or adding it as the song's transliteration language, removes the duplicate.
- A Look's own language choice applies as before.
- `under`: the box's area is split in two; the new box is styled as a transliteration.
- `instead`: the letters take the script's place (and its stored transliteration's area).
- Fit is judged in the renderer's text area (the box less its padding, `text_area`, shared
  code). A padded or backed box is not split with its padding twice: the top box keeps the
  backplate over the whole area and the area inside the padding is shared.
- A reference (chapter and verse on every line) gets no second box under it and is not tagged.
- The renderer draws text at its stored size, so when the two boxes would overflow both are
  shrunk together (estimate, never below 40%), measured after composing, at the size drawn.
  Sizes and line heights are resolved exactly as the renderer resolves them (the run's, else
  the box's, else 100px), by the same code (`text_metrics`).
  Every box composing resizes is fitted, other languages included. When they would not fit
  even at 40%, the screen shows the slide as it does with the setting off.
- A final check on the composed result: every line shown with the setting off is still
  shown, or its letters are; otherwise the screen shows the slide as with the setting off.
  One exception: a screen set to letters only, showing another language for want of them,
  shows the letters once they are written.
- Composed slides are cached (the last 16, keyed by the slide's items, the screen's
  languages and the setting), so repaints do not convert again; any edit misses the cache.
- Nothing is written to the song; it is computed for the screen.
- Applies to any slide text in those scripts, not only items in a song category, so an
  uncategorised imported song is not silently skipped.

## Conversion
Malayalam reuses the letter tables in `malayalam.rs`. Display rules (final "u", ട as "d",
common clusters) and the Tamil table are ported from TransliterationKit (MIT), vendored in
WorshipBeam Desktop. The old-style chillu and chillu-n "nta" rules are adapted from
WorshipBeam's own `columns.js` (GPL-3.0, Copyright (C) 2026 WorshipBeam). Deviations, to match how churches usually write it: Malayalam ത്ത is "th"
(not "tth"); Tamil ச is "s" (ச்ச "ch"), ஞ்ச "nj", ன்ப "nb", ஸ்ரீ "sri". It is a phonetic aid, not a scholarly
romanisation; churches that want a different spelling add a tagged transliteration, which wins.

## Not covered
Other scripts, the stage display, and editing the generated letters in place.
