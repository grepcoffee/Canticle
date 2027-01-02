# Bible search by words and story name

## Today
- Scripture drawer: book grid + chapter/verse numbers, then **Insert as item** (local)
  or **Look up** / **Present** (YouVersion).
- Cue window: typed reference only (`cue_pad::parse_reference`).
- Smart listening (`canticle_ai::scripture`) matches spoken references and verse text
  from a transcript. It returns one best guess, tuned for speech, so it is not a search.
- There is no word search or story-name search.

## Feature
A search box at the top of the Scripture drawer. While it has text, the results take the
book grid's place (the chapter/verse row and its buttons stay below):
1. a typed reference ("John 3:16"),
2. stories whose name has every word typed (English, Malayalam, Malayalam in English
   letters). The pickers hold one chapter, so a story over several chapters picks its
   first chapter and the label shows the whole range,
3. verses containing every word typed, phrase and whole-word matches first.

Choosing a result only fills book, chapter and verses, exactly like choosing them by
hand. Nothing is inserted or shown until the operator presses the usual button.

## Translations
- The selected local Bible is searched. If it has no match, the other installed Bibles
  are searched and each hit is labelled; choosing one switches to that Bible.
- YouVersion versions are online only and the API we use has no search. The drawer says
  so, searches the local Bibles for words, and keeps the online version selected, so a
  choice just fills the reference for **Look up**. Story names work with no local Bible
  at all; typed references need one (the pickers already cover that case).

## Structure
- `canticle_model::bible_search`: pure, no UI or disk (`BibleIndex`, `find_stories`), so
  a remote/iPad screen can call the same code.
- `canticle-app/src/bible_find.rs`: one worker thread that loads and indexes Bibles and
  answers the newest query, plus the drawer widgets. The UI thread never loads or scans.
- The index is an in-memory list of folded verse text (about 31,000 rows per Bible; a
  linear scan is a few milliseconds). No database, no new dependency.
- The drawer's Bible menu re-read every `.fsb` file on every frame, which would make
  typing lag; cache the names by file modification time.

## Credit
The story list and its word-splitting rules are adapted from WorshipBeam's `stories.rs`
(GPL-3.0). No Bible text is included.

## Not in scope
Word search in the Cue window or on a remote page; stemming (a typed word matches the
start of a verse word, so "shepherd" finds "shepherds"); words spread across verses.
