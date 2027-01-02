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

- `english_letters::compose_for_look(items, shown, mode)` replaces the
  `compose_for_output` calls. `off` is exactly `compose_for_output`.
- Applies to text boxes mostly in Malayalam or Tamil script, tagged or not.
- A stored or hand-typed transliteration always wins: a `-Latn` box, a Latin box beside the
  script (already inferred as a transliteration), or Latin lines inside the same box.
- `under`: the box's area is split in two; the new box is styled as a transliteration.
- `instead`: the letters take the script's place (and its stored transliteration's area).
- The renderer draws text at its stored size, so when the two boxes would overflow both are
  shrunk together (estimate, never below 40%).
- Nothing is written to the song; it is computed for the screen.
- Applies to any slide text in those scripts, not only items in a song category, so an
  uncategorised imported song is not silently skipped.

## Conversion
Malayalam reuses the letter tables in `malayalam.rs`. Display rules (final "u", ട as "d",
common clusters) and the Tamil table are ported from TransliterationKit (MIT), vendored in
WorshipBeam Desktop. Deviations, to match how churches usually write it: Malayalam ത്ത is "th"
(not "tth"); Tamil ச is "s" (ச்ச "ch"), ஞ்ச "nj", ன்ப "nb", ஸ்ரீ "sri". It is a phonetic aid, not a scholarly
romanisation; churches that want a different spelling type their own, which wins.

## Not covered
Other scripts, the stage display, and editing the generated letters in place.
