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
   letters). A story always fills its whole passage: one that runs over chapters adds an
   end chapter to the pickers ("6 : 9 to chapter 9 verse 17"), and changing the start
   chapter drops it,
3. verses containing every word typed, phrase and whole-word matches first.

Choosing a result only fills book, chapter and verses, exactly like choosing them by
hand. Nothing is inserted or shown until the operator presses the usual button.

## Translations
- The selected local Bible is searched. If it has no match, the other installed Bibles
  are searched and each hit is labelled; choosing one switches to that Bible.
- YouVersion versions are online only and the API we use has no search. The drawer says
  so, searches the local Bibles for words, and keeps the online version selected, so a
  choice just fills the reference for **Look up**. YouVersion ranges stay inside one
  chapter, so a passage over chapters is one request per chapter, shown as one passage
  (the verse count of each such story's first chapter is a small built-in table). Story
  names work with no local Bible
  at all; typed references need one (the pickers already cover that case).

## What gets sent
What is inserted or shown is always what was just picked, from the file as it is now.
- While a hit's Bible is opening, **Insert as item** is disabled with an "Opening…" line
  under it, and the cue window and sermon verse fill refuse. Choosing anything else
  cancels the opening.
- Insert, the cue window, sermon verse fill and Smart's Show read the active Bible's
  file again first. If it can't be read, or now holds a differently named translation,
  nothing is sent and the operator is told.
- Search tells Bibles apart by file, since two files can share an id.
- A Bible menu choice that will not open leaves the current one and says so.

## Structure
- `canticle_model::bible_search`: pure, no UI or disk (`BibleIndex`, `find_stories`), so
  a remote/iPad screen can call the same code.
- `canticle-app/src/bible_find.rs`: one worker thread that reads Bible names, loads the
  Bible a hit asks to switch to, indexes Bibles and answers the newest query, plus the
  drawer widgets. Searching never loads or scans on the UI thread. (Choosing from the
  Bible menu and importing still load there, as before.)
- A Bible that will not open changes nothing and says so. One that arrives after the
  operator chose something else is dropped.
- Names, search indexes and failures are keyed by the file's modification time, so a
  replaced file is read and searched again, and a broken one is not re-read until it
  changes.
- The index is an in-memory list of folded verse text (about 31,000 rows per Bible; a
  linear scan is a few milliseconds). No database, no new dependency.
- The drawer's Bible menu re-read every `.fsb` file on every frame, which would make
  typing lag; the names are cached, and appear once the worker has read them.

## Credit
The story list and its word-splitting rules are adapted from WorshipBeam's `stories.rs`
(GPL-3.0). No Bible text is included.

## Not in scope
Word search in the Cue window or on a remote page; stemming (a typed word matches the
start of a verse word, so "shepherd" finds "shepherds"); words spread across verses.
