//! Follow the band through the live song, line by line.

/// One slide of the live song, in play order (repeats appear again).
#[derive(Debug, Clone, PartialEq)]
pub struct FollowSlide {
    /// Position in the show's play order (what `goto_slide` takes).
    pub index: usize,
    /// Group label, e.g. "Chorus".
    pub group: String,
    /// The slide's lyric lines.
    pub lines: Vec<String>,
}

/// The follower decided the band is now on this slide.
#[derive(Debug, Clone, PartialEq)]
pub struct FollowMove {
    pub index: usize,
    /// 0.0..=1.0
    pub confidence: f32,
    /// The line it heard, for the status display.
    pub line: String,
}

const WINDOW_WORDS: usize = 20;
const HEARD_GAP_MS: u64 = 6000;

struct Lyrics {
    slide: FollowSlide,
    words: Vec<Vec<String>>,
}

#[derive(Clone, Copy)]
struct Match {
    slide: usize,
    line: usize,
    confidence: f32,
    end: usize,
}

pub struct SongFollower {
    slides: Vec<Lyrics>,
    current: usize,
    recognized: Option<Match>,
    committed_match: Option<Match>,
    last_move_ms: Option<u64>,
    last_move_end: usize,
    last_words_ms: Option<u64>,
    committed: Vec<String>,
    committed_end: usize,
    interim: Vec<String>,
}

impl SongFollower {
    /// Move only at or above this confidence.
    pub const ADVANCE_THRESHOLD: f32 = 0.6;
    /// After a move, ignore moves for this long so it can't flip back and forth.
    pub const ANTI_FLAP_MS: u64 = 1500;

    pub fn new(slides: Vec<FollowSlide>, current: usize) -> Self {
        Self {
            slides: slides
                .into_iter()
                .map(|slide| {
                    let words = slide.lines.iter().map(|line| normalize(line)).collect();
                    Lyrics { slide, words }
                })
                .collect(),
            current,
            recognized: None,
            committed_match: None,
            last_move_ms: None,
            last_move_end: 0,
            last_words_ms: None,
            committed: Vec::new(),
            committed_end: 0,
            interim: Vec::new(),
        }
    }

    /// The operator moved the slide by hand: follow from there.
    pub fn set_current(&mut self, index: usize) {
        self.current = index;
        self.recognized = None;
        self.committed_match = None;
        self.last_move_ms = None;
        self.last_move_end = 0;
        self.last_words_ms = None;
        self.committed.clear();
        self.committed_end = 0;
        self.interim.clear();
    }

    pub fn current(&self) -> usize {
        self.current
    }

    /// Accept standalone chunks or successive hypotheses of the same phrase.
    /// Callers that know the transcript boundaries can use `hear_interim` and
    /// `commit` to distinguish revisions from intentionally repeated words.
    pub fn hear(&mut self, words: &str, now_ms: u64) -> Option<FollowMove> {
        let words = normalize(words);
        if words == self.interim {
            return None;
        }
        self.expire_words(now_ms);
        if !words.is_empty()
            && !self.interim.is_empty()
            && !looks_like_revision(&self.interim, &words)
        {
            self.commit();
        }
        self.replace_interim(words, now_ms)
    }

    /// Replace the uncommitted tail of the transcript.
    pub fn hear_interim(&mut self, words: &str, now_ms: u64) -> Option<FollowMove> {
        let words = normalize(words);
        if words == self.interim {
            return None;
        }
        self.expire_words(now_ms);
        self.replace_interim(words, now_ms)
    }

    /// Mark the current hypothesis as settled. It remains available as context for
    /// the next chunk, including lines split across multiple speech segments.
    pub fn commit(&mut self) {
        self.committed_end += self.interim.len();
        self.last_move_end = self.last_move_end.min(self.committed_end);
        self.committed_match = self.recognized;
        self.committed.append(&mut self.interim);
        let trim = self.committed.len().saturating_sub(WINDOW_WORDS);
        self.committed.drain(..trim);
    }

    /// Where in the current slide the singers are (line index), if known.
    pub fn current_line(&self) -> Option<usize> {
        self.recognized.map(|m| m.line)
    }

    /// The recognized lyric and its confidence for the live status display.
    pub fn current_line_match(&self) -> Option<(&str, f32)> {
        let m = self.recognized?;
        Some((&self.slides[m.slide].slide.lines[m.line], m.confidence))
    }

    fn expire_words(&mut self, now_ms: u64) {
        if self
            .last_words_ms
            .is_some_and(|then| now_ms.saturating_sub(then) > HEARD_GAP_MS)
        {
            self.committed.clear();
            self.committed_end += self.interim.len();
            self.interim.clear();
        }
    }

    fn replace_interim(&mut self, words: Vec<String>, now_ms: u64) -> Option<FollowMove> {
        let mut common = self
            .interim
            .iter()
            .zip(&words)
            .take_while(|(a, b)| a == b)
            .count();
        if common == self.interim.len() && common == words.len() {
            return None;
        }
        if self
            .recognized
            .is_some_and(|m| m.end > self.committed_end + common)
        {
            // Recover the settled line on this slide if the interim no longer
            // contains the words that identified a later line.
            self.recognized = self
                .committed_match
                .filter(|m| self.slides[m.slide].slide.index == self.current);
            common = 0;
        }
        self.interim = words;
        self.last_words_ms = Some(now_ms);

        let heard: Vec<_> = self
            .committed
            .iter()
            .chain(&self.interim)
            .map(String::as_str)
            .collect();
        let base = self.committed_end - self.committed.len();
        let start = (self.committed.len() + common).max(heard.len().saturating_sub(WINDOW_WORDS));
        let mut movement: Option<FollowMove> = None;
        for last in start..heard.len() {
            let suffix = &heard[(last + 1).saturating_sub(WINDOW_WORDS)..=last];
            let end = base + last + 1;
            let can_move = self
                .last_move_ms
                .is_none_or(|t| now_ms.saturating_sub(t) >= Self::ANTI_FLAP_MS);
            let Some(m) = self.best_match(suffix, end, can_move) else {
                continue;
            };
            let lyric = &self.slides[m.slide].slide;
            if lyric.index != self.current {
                self.current = lyric.index;
                self.last_move_ms = Some(now_ms);
                self.last_move_end = m.end;
                movement = Some(FollowMove {
                    index: self.current,
                    confidence: m.confidence,
                    line: lyric.lines[m.line].clone(),
                });
            }
            if self.recognized.is_none_or(|previous| {
                previous.slide != m.slide
                    || previous.line != m.line
                    || m.confidence >= previous.confidence
                    || previous.end < base
            }) {
                self.recognized = Some(m);
            }
        }
        movement
    }

    fn best_match(&self, heard: &[&str], end: usize, can_move: bool) -> Option<Match> {
        let next = self
            .slides
            .iter()
            .position(|l| l.slide.index > self.current);
        let previous = self.recognized;
        let consumed = previous.map_or(self.last_move_end, |m| self.last_move_end.max(m.end));
        let new_words = end.saturating_sub(consumed);
        let fresh = &heard[heard.len().saturating_sub(new_words)..];
        let finished = previous.is_some_and(|m| m.line + 1 == self.slides[m.slide].words.len());
        let mut best = None;
        let mut best_rank = f32::NEG_INFINITY;
        for (slide, lyrics) in self.slides.iter().enumerate() {
            let index = lyrics.slide.index;
            let is_current = index == self.current;
            let is_next = Some(slide) == next;
            if !is_current && !can_move {
                continue;
            }
            for (line, words) in lyrics.words.iter().enumerate() {
                if words.len() < 3 && !is_current && !is_next {
                    continue;
                }
                if !is_current && new_words < words.len().clamp(2, 3) {
                    continue;
                }
                let Some(confidence) = line_score(words, if is_current { heard } else { fresh })
                else {
                    continue;
                };
                let rank = confidence
                    + if is_current {
                        match previous {
                            Some(m) if m.slide == slide && line < m.line && !finished => -0.08,
                            Some(m)
                                if m.slide == slide
                                    && line <= m.line
                                    && finished
                                    && line_score(words, fresh).is_some() =>
                            {
                                -0.04
                            }
                            Some(m) if m.slide == slide && line == m.line + 1 => 0.055,
                            _ => 0.035,
                        }
                    } else if is_next {
                        if finished && line == 0 {
                            0.02
                        } else {
                            0.0
                        }
                    } else {
                        let distance = self.current.abs_diff(index) as f32;
                        let distance_penalty = 0.04 * distance / (distance + 8.0);
                        -distance_penalty - if index < self.current { 0.05 } else { 0.0 }
                    };

                // Position breaks close calls. The confidence itself measures
                // the words heard, including when the band sings out of order.
                if confidence >= Self::ADVANCE_THRESHOLD && rank > best_rank {
                    best_rank = rank;
                    best = Some(Match {
                        slide,
                        line,
                        confidence,
                        end,
                    });
                }
            }
        }
        best
    }
}

fn normalize(text: &str) -> Vec<String> {
    let mut normalized = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\'' | '’' | '‘' => {}
            c if c.is_alphanumeric() => normalized.extend(c.to_lowercase()),
            _ => normalized.push(' '),
        }
    }
    normalized.split_whitespace().map(str::to_owned).collect()
}

fn looks_like_revision(old: &[String], new: &[String]) -> bool {
    let shared = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let shorter = old.len().min(new.len());
    shared == shorter
        || shared >= 2
        || (shorter >= 3 && old.iter().zip(new).filter(|(a, b)| a == b).count() * 3 >= shorter * 2)
}

/// Score a suffix ending at a newly heard word. The longest common subsequence
/// permits dropped, added and substituted words while preserving lyric order.
fn line_score(words: &[String], heard: &[&str]) -> Option<f32> {
    let (last, prefix) = heard.split_last()?;
    if words.len() < 3 {
        return (words.len() == 2 && heard.ends_with(&[words[0].as_str(), words[1].as_str()]))
            .then_some(1.0);
    }

    let minimum_matches = if words.len() >= 6 { 4 } else { 3 };
    let mut best = 0.0_f32;
    for (last_match, _) in words
        .iter()
        .enumerate()
        .filter(|(_, word)| word.as_str() == *last)
    {
        // Walk backward to score all possible suffixes, with the newest word
        // pinned to its matching lyric token. No old phrase can match on its own.
        let mut row = [0; WINDOW_WORDS];
        let lyric_prefix = &words[last_match.saturating_sub(WINDOW_WORDS - 1)..last_match];
        for lyric in lyric_prefix.iter().rev() {
            let mut diagonal = 0;
            for (i, word) in prefix.iter().rev().enumerate() {
                let saved = row[i + 1];
                row[i + 1] = if lyric == *word {
                    diagonal + 1
                } else {
                    saved.max(row[i])
                };
                diagonal = saved;
            }
        }
        for (i, matches) in row[..heard.len()].iter().enumerate() {
            let matches = matches + 1;
            if matches >= minimum_matches && matches * 2 >= words.len() {
                best = best.max(2.0 * matches as f32 / (words.len() + i + 1) as f32);
            }
        }
    }
    (best > 0.0).then_some(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRACE: [&str; 2] = [
        "Amazing grace, how sweet the sound",
        "That saved a wretch like me",
    ];
    const FOUND: [&str; 2] = [
        "I once was lost, but now am found",
        "Was blind, but now I see",
    ];
    const FEARS: [&str; 2] = [
        "’Twas grace that taught my heart to fear",
        "And grace my fears relieved",
    ];
    const DANGERS: [&str; 2] = [
        "Through many dangers, toils, and snares",
        "I have already come",
    ];
    const HOME: [&str; 2] = [
        "’Tis grace hath brought me safe thus far",
        "And grace will lead me home",
    ];
    const BLESSED: [&str; 2] = [
        "This is my story, this is my song",
        "Praising my Savior all the day long",
    ];

    fn slide(index: usize, group: &str, lines: &[&str]) -> FollowSlide {
        FollowSlide {
            index,
            group: group.into(),
            lines: lines.iter().map(|line| (*line).into()).collect(),
        }
    }

    fn grace(current: usize) -> SongFollower {
        SongFollower::new(
            vec![
                slide(0, "Verse 1", &GRACE),
                slide(1, "Verse 1", &FOUND),
                slide(2, "Verse 2", &FEARS),
                slide(4, "Verse 3", &DANGERS),
            ],
            current,
        )
    }

    #[test]
    fn tracks_lines_then_turns_on_the_incoming_slide() {
        let mut follower = grace(0);
        assert_eq!(follower.current_line(), None);
        assert_eq!(
            follower.hear("AMAZING grace! How sweet the sound.", 1000),
            None
        );
        assert_eq!(follower.current_line(), Some(0));
        assert_eq!(follower.hear(GRACE[1], 3200), None);
        assert_eq!(follower.current_line(), Some(1));
        assert_eq!(follower.current(), 0);

        let first = follower.hear(FOUND[0], 5000).unwrap();
        assert_eq!(first.index, 1);
        assert_eq!(first.line, FOUND[0]);
        assert!(first.confidence >= SongFollower::ADVANCE_THRESHOLD);
        assert_eq!(follower.current_line(), Some(0));
        assert_eq!(follower.hear(FOUND[1], 7000), None);
        assert_eq!(follower.current_line_match(), Some((FOUND[1], 1.0)));
        assert_eq!(follower.hear(FEARS[0], 9000).unwrap().index, 2);
        assert_eq!(follower.hear(DANGERS[0], 11000).unwrap().index, 4);
    }

    #[test]
    fn prefers_the_nearest_upcoming_identical_chorus() {
        let mut follower = SongFollower::new(
            vec![
                slide(0, "Verse 1", &GRACE),
                slide(1, "Chorus", &BLESSED),
                slide(2, "Verse 2", &FEARS),
                slide(5, "Chorus", &BLESSED),
                slide(6, "Chorus", &BLESSED),
                slide(7, "Verse 3", &DANGERS),
            ],
            0,
        );
        assert_eq!(follower.hear(BLESSED[0], 2000).unwrap().index, 1);
        assert_eq!(follower.hear(FEARS[1], 5000).unwrap().index, 2);
        assert_eq!(follower.hear(BLESSED[0], 8000).unwrap().index, 5);
        assert_eq!(follower.hear(BLESSED[1], 10000), None);
        assert_eq!(follower.hear(BLESSED[0], 13000).unwrap().index, 6);
    }

    #[test]
    fn can_return_to_a_chorus_when_only_a_prior_occurrence_exists() {
        let mut follower = SongFollower::new(
            vec![
                slide(0, "Verse", &GRACE),
                slide(1, "Chorus", &BLESSED),
                slide(2, "Bridge", &HOME),
                slide(3, "Verse", &DANGERS),
            ],
            2,
        );
        assert_eq!(follower.hear(HOME[1], 1000), None);
        assert_eq!(follower.hear(BLESSED[0], 4500).unwrap().index, 1);
        assert_eq!(follower.hear(BLESSED[1], 6500), None);
        assert_eq!(follower.hear(DANGERS[0], 9000).unwrap().index, 3);
    }

    #[test]
    fn recognizes_substitutions_and_ad_libs_with_ordered_evidence() {
        let mut follower = grace(0);
        assert_eq!(follower.hear("Oh, yeah, sing it with me", 900), None);
        let movement = follower
            .hear("Through very dangers, oh, trials and snares", 3200)
            .unwrap();
        assert_eq!(movement.index, 4);
        assert_eq!(movement.line, DANGERS[0]);
        assert_eq!(follower.hear("Oh yes hallelujah", 5500), None);
        assert_eq!(follower.current(), 4);
    }

    #[test]
    fn replaces_interim_text_and_follows_a_corrected_hypothesis() {
        let mut follower = grace(0);
        assert_eq!(follower.hear("Through many", 100), None);
        assert_eq!(follower.hear("Through many", 200), None);
        assert_eq!(follower.hear("Through many rumors", 300), None);
        assert_eq!(follower.hear("Through many rumors and boasts", 450), None);
        assert_eq!(follower.current(), 0);

        let corrected = "Through many dangers, toils, and snares";
        assert_eq!(follower.hear(corrected, 500).unwrap().index, 4);
        assert_eq!(follower.hear(corrected, 2200), None);
        assert_eq!(follower.hear(corrected, 9000), None);
        assert_eq!(follower.current_line_match(), Some((DANGERS[0], 1.0)));
    }

    #[test]
    fn committed_segments_keep_context_and_replace_the_interim_tail() {
        let mut follower = grace(0);
        assert_eq!(follower.hear_interim("I once was", 100), None);
        follower.commit();
        assert_eq!(follower.hear_interim("last", 200), None);
        assert_eq!(
            follower
                .hear_interim("lost but now am found", 350)
                .unwrap()
                .index,
            1
        );
        follower.commit();

        assert_eq!(follower.hear_interim("was blind but", 600), None);
        follower.commit();
        assert_eq!(follower.hear_interim("now I see", 800), None);
        assert_eq!(follower.current_line(), Some(1));
    }

    #[test]
    fn cooldown_blocks_conflicting_lines_and_stale_replays() {
        let mut follower = grace(0);
        assert_eq!(follower.hear(DANGERS[0], 2000).unwrap().index, 4);
        assert_eq!(follower.hear(FEARS[0], 3499), None);
        assert_eq!(follower.current(), 4);
        assert_eq!(follower.hear(FEARS[0], 3500), None);
        assert_eq!(follower.hear(FEARS[1], 4500).unwrap().index, 2);
    }

    #[test]
    fn retracting_an_interim_line_restores_the_last_committed_line() {
        let mut follower = grace(0);
        assert_eq!(follower.hear_interim(GRACE[0], 100), None);
        follower.commit();
        assert_eq!(follower.hear_interim(GRACE[1], 200), None);
        assert_eq!(follower.current_line(), Some(1));
        assert_eq!(follower.hear_interim("That Saturday", 300), None);
        assert_eq!(follower.current_line_match(), Some((GRACE[0], 1.0)));
    }

    #[test]
    fn manual_reanchor_clears_audio_history_and_cooldown() {
        let mut follower = grace(0);
        assert_eq!(follower.hear(DANGERS[0], 2000).unwrap().index, 4);
        assert_eq!(follower.hear(FEARS[0], 2300), None);
        follower.set_current(0);
        assert_eq!(follower.current(), 0);
        assert_eq!(follower.current_line(), None);
        assert_eq!(follower.hear("Yes indeed, let us pray", 2400), None);
        assert_eq!(follower.hear(FOUND[0], 2500).unwrap().index, 1);
    }

    #[test]
    fn ordinary_speech_and_scattered_shared_words_do_not_turn_slides() {
        let mut follower = grace(0);
        for (i, words) in [
            "Please open your Bibles and turn to the next chapter",
            "This grace changes the way we share with our neighbors",
            "Now you can see what we have learned",
            "Through a long morning we have heard many stories",
            "Our fears can make us forget to look for hope",
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(follower.hear(words, i as u64 * 1000), None);
        }
        assert_eq!(follower.current(), 0);
        assert_eq!(follower.current_line(), None);
    }

    #[test]
    fn finishing_one_line_does_not_advance_to_its_identical_repeat() {
        let line = ["Holy, holy, holy, Lord God Almighty"];
        let mut follower =
            SongFollower::new(vec![slide(0, "Verse", &line), slide(1, "Verse", &line)], 0);
        assert_eq!(follower.hear_interim("Holy holy holy", 1000), None);
        assert_eq!(follower.hear_interim(line[0], 3000), None);
        follower.commit();
        assert_eq!(follower.hear_interim(line[0], 6000).unwrap().index, 1);
    }
}
