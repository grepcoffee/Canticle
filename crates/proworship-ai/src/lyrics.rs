//! Text-based sung/spoken lyrics matching, ported from the TF-IDF `LyricsSearchDetector`
//! built and validated in the real FreeShow Electron app earlier this session (see
//! `src/frontend/ai/lyrics/LyricsSearchDetector.ts` in that repo). Same algorithm,
//! including the two real bugs that testing caught there and are already fixed here from
//! the start: lines must be joined with a space (not concatenated raw, which merges
//! words across line breaks), and common connector words are stopword-filtered so a
//! handful of coincidental matches can't push unrelated speech over the match threshold
//! in a small library.

use proworship_model::Show;
use std::collections::HashMap;

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "if", "of", "to", "in", "on", "at", "by", "for", "with",
    "about", "as", "is", "are", "was", "were", "be", "been", "being", "i", "you", "he", "she",
    "it", "we", "they", "me", "him", "her", "us", "them", "my", "your", "his", "its", "our",
    "their", "this", "that", "these", "those", "do", "does", "did", "have", "has", "had", "will",
    "would", "shall", "should", "can", "could", "may", "might", "must", "not", "no", "so", "up",
    "out", "into", "just",
];

pub fn tokenize(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let cleaned: String = lower
        .chars()
        .map(|c| {
            if matches!(c, '\'' | '’' | '`' | '-' | '_') {
                ' '
            } else {
                c
            }
        })
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect();

    cleaned
        .split_whitespace()
        .filter(|w| w.chars().count() > 1 && !STOPWORDS.contains(w))
        .map(str::to_string)
        .collect()
}

struct SlideEntry {
    show_id: String,
    slide_id: String,
    show_name: String,
    group: String,
}

pub struct LyricsCache {
    slide_pool: Vec<SlideEntry>,
    vocab: HashMap<String, usize>,
    word_idf: Vec<f32>,
    word_postings: Vec<Vec<usize>>, // word id -> slide indices
    slide_tokens: Vec<Vec<usize>>,  // slide index -> word ids
}

#[derive(Debug, Clone, PartialEq)]
pub struct LyricsMatch {
    pub show_id: String,
    pub slide_id: String,
    pub show_name: String,
    pub group: String,
    pub confidence: u32,
}

/// Slide text extraction matching the fixed FreeShow behavior: join each item's lines
/// with a space (not FreeShow's own `getItemText`, which concatenates with no separator -
/// that was the first real bug this session's testing caught), then join items with a space.
fn slide_text(show: &Show, slide_id: &str) -> Option<String> {
    let slide = show.slides.get(slide_id)?;
    let text = slide
        .items
        .iter()
        .filter_map(|item| {
            let lines = item.lines.as_ref()?;
            Some(
                lines
                    .iter()
                    .map(|line| {
                        line.text
                            .iter()
                            .map(|r| r.value.as_str())
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    Some(text.trim().to_string())
}

impl LyricsCache {
    /// Builds the cache from every show tagged with FreeShow's reserved "song" category
    /// id (see `CreateShow.svelte` in the real app).
    pub fn build(shows: &[(String, Show)]) -> Self {
        let mut slide_pool = Vec::new();
        let mut slide_token_lists: Vec<Vec<usize>> = Vec::new();
        let mut vocab: HashMap<String, usize> = HashMap::new();
        let mut doc_freq: Vec<u32> = Vec::new();

        for (show_id, show) in shows {
            if show.category.as_deref() != Some("song") {
                continue;
            }
            let Some((layout_id, layout)) = show
                .layouts
                .get_key_value(&show.settings.active_layout)
                .or_else(|| show.layouts.iter().next())
            else {
                continue;
            };
            let _ = layout_id;

            for slide_data in &layout.slides {
                let Some(slide) = show.slides.get(&slide_data.id) else {
                    continue;
                };
                let Some(text) = slide_text(show, &slide_data.id) else {
                    continue;
                };
                if text.is_empty() {
                    continue;
                }
                let tokens = tokenize(&text);
                if tokens.is_empty() {
                    continue;
                }

                let token_ids: Vec<usize> = tokens
                    .iter()
                    .map(|t| {
                        *vocab.entry(t.clone()).or_insert_with(|| {
                            doc_freq.push(0);
                            doc_freq.len() - 1
                        })
                    })
                    .collect();

                let unique: std::collections::HashSet<usize> = token_ids.iter().copied().collect();
                for id in unique {
                    doc_freq[id] += 1;
                }

                slide_pool.push(SlideEntry {
                    show_id: show_id.clone(),
                    slide_id: slide_data.id.clone(),
                    show_name: show.name.clone(),
                    group: slide.group.clone().unwrap_or_default(),
                });
                slide_token_lists.push(token_ids);
            }
        }

        let total_slides = slide_pool.len() as f32;
        let word_idf: Vec<f32> = doc_freq
            .iter()
            .map(|&df| ((total_slides + 1.0) / (df as f32 + 1.0)).ln() + 1.0)
            .collect();

        let mut word_postings: Vec<Vec<usize>> = vec![Vec::new(); vocab.len()];
        for (slide_idx, tokens) in slide_token_lists.iter().enumerate() {
            let unique: std::collections::HashSet<usize> = tokens.iter().copied().collect();
            for word_id in unique {
                word_postings[word_id].push(slide_idx);
            }
        }

        Self {
            slide_pool,
            vocab,
            word_idf,
            word_postings,
            slide_tokens: slide_token_lists,
        }
    }

    fn longest_run(&self, slide_idx: usize, query_word_ids: &[Option<usize>]) -> usize {
        let tokens = &self.slide_tokens[slide_idx];
        let mut max_run = 0;
        for i in 0..tokens.len() {
            for j in 0..query_word_ids.len() {
                if query_word_ids[j].is_none() || Some(tokens[i]) != query_word_ids[j] {
                    continue;
                }
                let mut run = 1;
                while i + run < tokens.len()
                    && j + run < query_word_ids.len()
                    && query_word_ids[j + run] == Some(tokens[i + run])
                {
                    run += 1;
                }
                max_run = max_run.max(run);
            }
        }
        max_run
    }

    pub fn search(&self, transcript: &str, current_show_id: Option<&str>) -> Option<LyricsMatch> {
        if self.slide_pool.is_empty() {
            return None;
        }

        let all_tokens = tokenize(transcript);
        let tokens: Vec<&str> = all_tokens
            .iter()
            .rev()
            .take(40)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if tokens.len() < 4 {
            return None;
        }

        let query_word_ids: Vec<Option<usize>> =
            tokens.iter().map(|t| self.vocab.get(*t).copied()).collect();

        let mut high_value: Vec<(usize, f32)> = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            let Some(&word_id) = self.vocab.get(*token) else {
                continue;
            };
            let idf = self.word_idf[word_id];
            if idf <= 0.3 {
                continue;
            }
            let distance_from_end = (tokens.len() - 1 - index) as f32;
            high_value.push((word_id, idf * 0.98_f32.powf(distance_from_end)));
        }
        if high_value.len() < 3 {
            return None;
        }

        let mut candidate_score: HashMap<usize, f32> = HashMap::new();
        let mut candidate_match_count: HashMap<usize, u32> = HashMap::new();
        for &(word_id, weight) in &high_value {
            for &slide_idx in &self.word_postings[word_id] {
                *candidate_score.entry(slide_idx).or_insert(0.0) += weight;
                *candidate_match_count.entry(slide_idx).or_insert(0) += 1;
            }
        }
        if candidate_score.is_empty() {
            return None;
        }

        let total_weight: f32 = high_value.iter().map(|&(_, w)| w).sum();

        let mut best: Option<(usize, f32)> = None;
        let mut second: Option<(usize, f32)> = None;

        for (&slide_idx, &raw_score) in &candidate_score {
            if candidate_match_count.get(&slide_idx).copied().unwrap_or(0) < 3 {
                continue;
            }
            let mut score_ratio = if total_weight > 0.0 {
                (raw_score / total_weight).min(1.0)
            } else {
                0.0
            };

            let run = self.longest_run(slide_idx, &query_word_ids);
            if run >= 3 {
                score_ratio *= 1.3;
            } else if run < 2 && tokens.len() <= 5 {
                score_ratio *= 0.6;
            }

            if let Some(current) = current_show_id {
                if self.slide_pool[slide_idx].show_id == current {
                    score_ratio *= 1.2;
                }
            }

            match best {
                Some((_, best_score)) if score_ratio <= best_score => {
                    if second.is_none_or(|(_, s)| score_ratio > s) {
                        second = Some((slide_idx, score_ratio));
                    }
                }
                _ => {
                    second = best;
                    best = Some((slide_idx, score_ratio));
                }
            }
        }

        let (best_idx, best_score) = best?;
        let mut confidence = (best_score * 100.0).round() as i32;

        if let Some((second_idx, second_score)) = second {
            if self.slide_pool[second_idx].show_id != self.slide_pool[best_idx].show_id
                && second_score / best_score > 0.8
            {
                confidence = (confidence as f32 * 0.7).round() as i32;
            }
        }

        let confidence = confidence.clamp(1, 98) as u32;
        if confidence < 55 {
            return None;
        }

        let entry = &self.slide_pool[best_idx];
        Some(LyricsMatch {
            show_id: entry.show_id.clone(),
            slide_id: entry.slide_id.clone(),
            show_name: entry.show_name.clone(),
            group: entry.group.clone(),
            confidence,
        })
    }
}
