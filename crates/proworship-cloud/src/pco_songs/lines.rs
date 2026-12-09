use std::borrow::Cow;

use super::sections::{is_chord, is_keyword, repeat_count, take_parenthesized_repeat, MAX_REPEAT};

#[derive(Clone)]
pub(super) struct Chord {
    pub pos: usize,
    pub key: String,
}

#[derive(Clone, Default)]
pub(super) struct LyricLine {
    pub text: String,
    pub chords: Vec<Chord>,
}

#[derive(Default)]
struct RepeatMarkers {
    start: Option<usize>,
    end: Option<usize>,
    explicit: Option<usize>,
    hidden: bool,
    delimiter_only: bool,
}

struct SourceLine<'a> {
    text: Cow<'a, str>,
    repeat: RepeatMarkers,
}

fn trailing_chords(line: &str) -> usize {
    let mut prefix = line.trim_end();
    while let Some(before_end) = prefix.strip_suffix(']') {
        let Some(start) = before_end.rfind('[') else {
            break;
        };
        if start + 1 == before_end.len() {
            break;
        }
        prefix = before_end[..start].trim_end();
    }
    prefix.len()
}

fn source_line(line: &str) -> SourceLine<'_> {
    let (line, explicit) = take_parenthesized_repeat(line);
    let trim_start = line.trim_start();
    let leading = trim_start.bytes().take_while(|&c| c == b'/').count();
    let mut text = if leading >= 2 {
        &trim_start[leading..]
    } else {
        line
    };
    let chord_start = trailing_chords(text);
    let prefix = text[..chord_start].trim_end();
    let trailing = prefix.bytes().rev().take_while(|&c| c == b'/').count();
    let end = (trailing >= 2).then(|| trailing.min(MAX_REPEAT));
    let start = (leading >= 2).then(|| leading.min(MAX_REPEAT));
    let mut clean = Cow::Borrowed(text);
    if end.is_some() {
        text = &prefix[..prefix.len() - trailing];
        let chords = clean[chord_start..].trim();
        clean = if chords.is_empty() {
            Cow::Borrowed(text)
        } else {
            Cow::Owned(format!("{}{chords}", text.trim_end()))
        };
    }
    let hidden =
        clean.trim().is_empty() && (start.is_some() || end.is_some() || explicit.is_some());
    SourceLine {
        text: clean,
        repeat: RepeatMarkers {
            start,
            end,
            explicit,
            hidden,
            delimiter_only: hidden && start.is_some() && end.is_none() && explicit.is_none(),
        },
    }
}

fn text_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn inline_brackets(line: &str) -> Option<LyricLine> {
    let mut parsed = LyricLine::default();
    let mut rest = line;
    let mut pos = 0;
    while let Some((before, bracket)) = rest.split_once('[') {
        let Some((key, after)) = bracket.split_once(']') else {
            break;
        };
        parsed.text.push_str(before);
        pos += text_len(before);
        let key = key.trim();
        if !key.is_empty() {
            parsed.chords.push(Chord {
                pos,
                key: key.into(),
            });
        }
        rest = after;
    }
    parsed.text.push_str(rest);
    (!parsed.chords.is_empty()).then_some(parsed)
}

fn is_separator(token: &str) -> bool {
    token.is_empty()
        || ['|', '-', '/']
            .iter()
            .any(|&separator| token.chars().all(|c| c == separator))
}

fn plain_chords(line: &str) -> Option<Vec<Chord>> {
    let mut chords = Vec::new();
    let mut offset = 0;
    for raw in line.split_whitespace() {
        let start = line.len() - line[offset..].trim_start().len();
        offset = start + raw.len();
        let token = raw
            .trim_end_matches(['.', ',', ';', ':'])
            .trim_start_matches('(')
            .trim_end_matches(')');
        if is_separator(token) || repeat_count(token).is_some() {
            continue;
        }
        if !is_chord(token) {
            return None;
        }
        chords.push(Chord {
            pos: text_len(&line[..start]),
            key: token.into(),
        });
    }
    (!chords.is_empty()).then_some(chords)
}

enum Content {
    Empty,
    Inline(LyricLine),
    Chords(Vec<Chord>),
    Progression,
    Text,
}

fn classify(line: &str) -> Content {
    if line.trim().is_empty() {
        return Content::Empty;
    }
    // A labelled progression is instrumental even when followed by a lyric.
    if let Some((label, chords)) = line.trim().split_once(':') {
        if !label.is_empty()
            && label
                .chars()
                .all(|c| c.is_ascii_alphabetic() || "ÁÉÍÓÚÑáéíóúñ_ ".contains(c))
            && plain_chords(chords).is_some_and(|chords| chords.len() >= 2)
        {
            return Content::Progression;
        }
    }
    if let Some(inline) = inline_brackets(line) {
        return Content::Inline(inline);
    }
    if let Some(chords) = plain_chords(line) {
        return Content::Chords(chords);
    }
    Content::Text
}

fn align_chords(mut chords: Vec<Chord>, lyric: &str, baseline: usize) -> LyricLine {
    let text = lyric.trim();
    let indent = text_len(lyric) - text_len(lyric.trim_start());
    let last_pos = text_len(text).saturating_sub(1);
    let mut positions = std::collections::HashSet::new();
    for chord in &mut chords {
        chord.pos = chord.pos.saturating_sub(baseline + indent).min(last_pos);
        if !positions.insert(chord.pos) {
            chord.pos += 1;
            positions.insert(chord.pos);
        }
    }
    LyricLine {
        text: text.into(),
        chords,
    }
}

struct ParsedLine {
    line: LyricLine,
    repeat: RepeatMarkers,
}

fn parse_lines(lyrics: &str) -> Vec<ParsedLine> {
    let classify_source = |line| {
        let source = source_line(line);
        let content = classify(&source.text);
        (source, content)
    };
    let lines: Vec<_> = lyrics
        .lines()
        .filter(|line| !is_keyword(line))
        .map(classify_source)
        .collect();
    let baseline = lines
        .windows(2)
        .filter_map(|pair| match (&pair[0].1, &pair[1].1) {
            (Content::Chords(chords), Content::Text) => Some(chords[0].pos),
            _ => None,
        })
        .min()
        .unwrap_or(0);

    let mut lines = lines.into_iter().peekable();
    let mut parsed = Vec::new();
    while let Some((source, content)) = lines.next() {
        let mut repeat = source.repeat;
        let line = match content {
            Content::Empty => LyricLine::default(),
            Content::Text => LyricLine {
                text: source.text.trim().into(),
                ..Default::default()
            },
            Content::Inline(mut inline) => {
                inline.text = inline.text.trim().into();
                inline
            }
            Content::Chords(chords) if matches!(lines.peek(), Some((_, Content::Text))) => {
                let (lyric, _) = lines.next().expect("peeked lyric line");
                repeat.start = lyric.repeat.start.or(repeat.start);
                repeat.end = lyric.repeat.end.or(repeat.end);
                repeat.explicit = lyric.repeat.explicit.or(repeat.explicit);
                align_chords(chords, &lyric.text, baseline)
            }
            Content::Chords(chords) if chords.len() == 1 => LyricLine {
                chords,
                ..Default::default()
            },
            Content::Progression | Content::Chords(_)
                if repeat.start.is_some() || repeat.end.is_some() =>
            {
                repeat.hidden = true;
                LyricLine::default()
            }
            Content::Progression | Content::Chords(_) => continue,
        };
        parsed.push(ParsedLine { line, repeat });
    }
    parsed
}

struct RepeatBlock {
    start: usize,
    count: usize,
}

// A repeat covering all lyrics is another reference to this slide.
// A repeat within a section duplicates only the lines in its block.
pub(super) fn section_lines(lyrics: &str) -> (Vec<LyricLine>, usize) {
    let mut lines = Vec::new();
    let mut blocks = Vec::new();
    let mut active: Option<RepeatBlock> = None;
    let mut section_repeat = 1;
    for ParsedLine { line, mut repeat } in parse_lines(lyrics) {
        if repeat.delimiter_only && active.is_some() {
            repeat.end = repeat.start.take();
        }
        if let Some(count) = repeat.start {
            active.get_or_insert(RepeatBlock {
                start: lines.len(),
                count,
            });
        }
        let explicit = repeat.explicit.unwrap_or(1);
        if repeat.hidden && repeat.explicit.is_some() && active.is_none() {
            section_repeat = section_repeat.max(explicit);
        }
        if !repeat.hidden {
            let start = lines.len();
            lines.push(line);
            if active.is_none() && repeat.start.is_none() && explicit > 1 {
                blocks.push((start..lines.len(), explicit));
            }
        }
        if repeat.end.is_some() || repeat.explicit.is_some() {
            if let Some(block) = active.take() {
                let count = block.count.max(repeat.end.unwrap_or(1)).max(explicit);
                blocks.push((block.start..lines.len(), count));
            }
        }
    }
    if let Some(block) = active {
        blocks.push((block.start..lines.len(), block.count));
    }

    let first = lines.iter().position(|line| !line.text.is_empty());
    let last = lines.iter().rposition(|line| !line.text.is_empty());
    let (Some(first), Some(last)) = (first, last) else {
        return (Vec::new(), 1);
    };
    // Adjacent marked phrases that cover the entire section follow FreeShow's
    // whole-section repeat rule, using the largest count in the section.
    let mut covered = first;
    for (range, _) in &blocks {
        if range.start > covered
            && lines[covered..range.start]
                .iter()
                .any(|line| !line.text.is_empty())
        {
            break;
        }
        covered = covered.max(range.end);
    }
    if covered > last {
        let count = blocks.iter().map(|(_, count)| *count).max().unwrap_or(1);
        return (lines, section_repeat.max(count));
    }

    for (range, count) in blocks.into_iter().rev() {
        if range.is_empty() || count <= 1 {
            continue;
        }
        let repeated = (1..count)
            .flat_map(|_| lines[range.clone()].iter().cloned())
            .collect::<Vec<_>>();
        lines.splice(range.end..range.end, repeated);
    }
    (lines, section_repeat)
}
