# Split long verses

A long verse on one slide is too small to read from the back. With **Split long verses** on
(the default), a long verse becomes several slides. Short verses are exactly as before.

## How a verse is cut

`canticle_model::verse_split`, ported and modified from WorshipBeam's `verse-split.js` (GPL-3.0).

- Cuts are only at whitespace, and after CJK punctuation or a long dash. Never inside a word,
  so Malayalam and Tamil vowel signs and conjuncts stay with their letters.
- Sentence ends are preferred, then line breaks, semicolons and colons, commas and dashes,
  and last a plain space. Parts are kept about even.
- A fixed budget of 180 characters per part (joiners not counted, full-width CJK counts
  double, `<markup>` tags count nothing), so the same verse splits the same way on every computer. The reference measures
  the rendered text instead; that would make slides depend on the screen and theme at the
  time they were built.
- Each part of a split verse is labelled `John 3:16 (1/2)`.

## Setting

Stored in `proworship-scripture.json` (`splitLongVerses`, default true). The checkbox is in
the Scripture drawer and in Settings › Bible.

## Paths

| Path | What splits |
| --- | --- |
| Scripture drawer, Insert as item | the built show has one slide per part |
| Quick lookup (cue pad) | preview and presented show have the parts |
| Speech, AI match, suggestion queue | first part goes live; Next and Previous step the parts |
| YouVersion online | same splitter and markers; Next and Previous now step the parts |
| Sermon builder | a single verse over 180 characters, or too big for the style, is split |
| Remote, keyboard, clicker, menu, panel buttons | all go through `apply_live_command` |
| Plans | hold shows, so they carry whatever parts the show was built with |

Shows already saved are never re-split. There is no path that puts two translations of a
verse on one slide, so there is nothing to keep aligned across languages.

## Not done

A spoken verse range is split as one block and marked like `John 3:16-18 (1/3)`.
Splitting is by character count, so a very large theme font can still be tight. The marker is
on screen only where the reference is shown (live speech and online slides, or a scripture
theme); otherwise it is in the slide's label.
