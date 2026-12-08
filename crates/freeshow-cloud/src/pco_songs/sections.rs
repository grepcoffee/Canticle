#[derive(PartialEq, Eq)]
pub(super) struct Section {
    pub label: String,
    pub lyrics: String,
    pub repeat: usize,
}

pub(super) fn normalize_line_breaks(text: &str) -> String {
    text.replace("\n\r", "\n")
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

pub(super) fn is_keyword(line: &str) -> bool {
    let upper = line.trim().to_ascii_uppercase();
    if let Some((word, "BREAK" | "BRAKE")) = upper.split_once('_') {
        if !word.is_empty() && word.bytes().all(|c| c.is_ascii_alphabetic()) {
            return true;
        }
    }
    let (first, rest) = upper.split_at(
        upper
            .find(|c: char| c.is_whitespace() || c == '_')
            .unwrap_or(upper.len()),
    );
    if first == "SECTION" {
        return rest.is_empty()
            || rest.trim_start_matches(|c: char| c.is_whitespace() || c == '_') == "HEADING";
    }
    for keyword in ["TRANSPOSE", "REDEFINE"] {
        if let Some(rest) = upper.strip_prefix(keyword) {
            let separated = rest.starts_with(char::is_whitespace);
            let rest = rest.trim_start();
            let rest = if separated {
                rest.strip_prefix("KEY").unwrap_or(rest).trim_start()
            } else {
                rest
            };
            return rest.is_empty()
                || rest.strip_prefix(['+', '-']).is_some_and(|number| {
                    let number = number.trim_start();
                    !number.is_empty() && number.bytes().all(|c| c.is_ascii_digit())
                });
        }
    }
    false
}

fn consume_accidental(text: &str) -> &str {
    text.strip_prefix(['#', 'b', 'B']).unwrap_or(text)
}

pub(super) fn is_chord(token: &str) -> bool {
    let Some(tail) = token.strip_prefix(|c: char| matches!(c.to_ascii_uppercase(), 'A'..='G'))
    else {
        return false;
    };
    let tail = consume_accidental(tail);
    let lower = tail.to_ascii_lowercase();
    let suffix = ["maj", "min", "sus", "add", "aug", "dim", "m"]
        .iter()
        .find(|suffix| lower.starts_with(**suffix))
        .map_or(0, |suffix| suffix.len());
    let bass = tail[suffix..].trim_start_matches(|c: char| c.is_ascii_digit());
    if bass.is_empty() {
        return true;
    }
    bass.strip_prefix('/')
        .and_then(|bass| bass.strip_prefix(|c: char| matches!(c.to_ascii_uppercase(), 'A'..='G')))
        .is_some_and(|bass| consume_accidental(bass).is_empty())
}

// Limit expansion from an imported chart, including a delimiter made up of slashes.
pub(super) const MAX_REPEAT: usize = 100;

pub(super) fn repeat_count(marker: &str) -> Option<usize> {
    let marker = marker
        .strip_prefix('(')
        .and_then(|m| m.strip_suffix(')'))
        .unwrap_or(marker);
    let digits = marker.strip_prefix(['x', 'X', 'х', 'Х'])?;
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let count = digits.bytes().fold(0, |count, digit| {
        (count * 10 + usize::from(digit - b'0')).min(MAX_REPEAT)
    });
    Some(count.max(1))
}

pub(super) fn take_parenthesized_repeat(line: &str) -> (&str, Option<usize>) {
    let trimmed = line.trim_end();
    if trimmed.ends_with(')') {
        if let Some(start) = trimmed.rfind('(') {
            if let Some(count) = repeat_count(&trimmed[start..]) {
                return (trimmed[..start].trim_end(), Some(count));
            }
        }
    }
    (line, None)
}

fn section_heading(line: &str) -> Option<(&str, usize)> {
    let (heading, outer_repeat) = take_parenthesized_repeat(line);
    if let Some(label) = heading
        .strip_prefix('[')
        .and_then(|label| label.strip_suffix(']'))
    {
        let (label, inner_repeat) = take_parenthesized_repeat(label.trim());
        let is_chord_marker = label == "/"
            || label.contains(['|', ']'])
            || is_chord(label)
            || label
                .strip_prefix('#')
                .is_some_and(|suffix| suffix.starts_with(|c: char| c.is_ascii_digit()))
            || repeat_count(label).is_some();
        return (!label.is_empty() && !is_chord_marker)
            .then_some((label, outer_repeat.or(inner_repeat).unwrap_or(1)));
    }

    let (label, suffix) = heading.split_once(':')?;
    let (label, inner_repeat) = take_parenthesized_repeat(label.trim());
    let suffix = suffix.trim();
    let repeat = if suffix.is_empty() {
        None
    } else {
        Some(repeat_count(suffix)?)
    };
    (!label.is_empty()
        && label
            .chars()
            .all(|c| c.is_alphanumeric() || c.is_whitespace() || matches!(c, '_' | '-')))
    .then_some((label, outer_repeat.or(inner_repeat).or(repeat).unwrap_or(1)))
}

pub(super) fn parse_chart(chart: &str) -> Vec<Section> {
    let normalized = normalize_line_breaks(chart);
    let mut sections = Vec::<Section>::new();
    for line in normalized
        .lines()
        .filter(|line| !line.trim().is_empty() && !is_keyword(line))
    {
        if let Some((label, repeat)) = section_heading(line.trim()) {
            sections.push(Section {
                label: label.into(),
                lyrics: String::new(),
                repeat,
            });
        } else if let Some(section) = sections.last_mut() {
            if !section.lyrics.is_empty() {
                section.lyrics.push('\n');
            }
            section.lyrics.push_str(line);
        }
    }
    sections
}

fn without_brackets(label: &str) -> &str {
    let label = label.trim();
    let label = label.strip_prefix('[').unwrap_or(label);
    label.strip_suffix(']').unwrap_or(label)
}

fn normalized_label(label: &str) -> String {
    without_brackets(label)
        .chars()
        .filter(|&c| !c.is_whitespace() && c != '_' && c != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

fn label_forms(label: &str) -> (String, String) {
    let mut full = String::new();
    let mut initials = String::new();
    let mut numbers = String::new();
    let mut in_word = false;
    for c in without_brackets(label).chars() {
        if c.is_ascii_alphabetic() {
            let c = c.to_ascii_lowercase();
            full.push(c);
            if !in_word {
                initials.push(c);
            }
        } else if c.is_ascii_digit() {
            full.push(c);
            numbers.push(c);
        }
        in_word = c.is_ascii_alphabetic();
    }
    initials.push_str(&numbers);
    (full, initials)
}

pub(super) fn find_section(label: &str, sections: &[Section]) -> Option<usize> {
    let search = normalized_label(label);
    if search.is_empty() {
        return None;
    }
    let mut exact = sections
        .iter()
        .enumerate()
        .filter(|(_, section)| normalized_label(&section.label) == search);
    if let Some((index, _)) = exact.next() {
        return exact.next().is_none().then_some(index);
    }

    let (full, initials) = label_forms(label);
    let mut abbreviated = sections.iter().enumerate().filter(|(_, section)| {
        let (candidate, candidate_initials) = label_forms(&section.label);
        [&full, &initials]
            .iter()
            .any(|form| !form.is_empty() && (**form == candidate || **form == candidate_initials))
    });
    if let Some((index, _)) = abbreviated.next() {
        return abbreviated.next().is_none().then_some(index);
    }

    let mut partial = sections.iter().enumerate().filter(|(_, section)| {
        let candidate = normalized_label(&section.label);
        !candidate.is_empty() && (candidate.starts_with(&search) || search.starts_with(&candidate))
    });
    let (index, _) = partial.next()?;
    partial.next().is_none().then_some(index)
}

pub(super) fn merge_chart(chart: &str, mut api_sections: Vec<Section>) -> Option<String> {
    if api_sections.is_empty() {
        return None;
    }
    let chart_sections = parse_chart(chart);
    let is_general = |section: &Section| section.label.eq_ignore_ascii_case("general");
    // PCO's unlabelled chart can still have chords when it supplies only a
    // General section. Keep the chart in that case so the chords survive.
    if chart_sections.is_empty() && api_sections.len() == 1 && is_general(&api_sections[0]) {
        let chart = normalize_line_breaks(chart);
        let (lines, _) = super::lines::section_lines(&chart);
        if lines.iter().any(|line| !line.chords.is_empty()) {
            api_sections[0].lyrics = chart;
        }
    }
    if api_sections
        .iter()
        .chain(&chart_sections)
        .any(|section| !is_general(section))
    {
        api_sections.retain(|section| !is_general(section));
    }
    if api_sections.is_empty() {
        return None;
    }

    let merged: Vec<_> = api_sections
        .iter()
        .map(|section| {
            find_section(&section.label, &chart_sections)
                .map(|index| &chart_sections[index])
                .filter(|chart_section| !chart_section.lyrics.is_empty())
                .unwrap_or(section)
        })
        .chain(
            chart_sections
                .iter()
                .filter(|section| find_section(&section.label, &api_sections).is_none()),
        )
        .collect();
    if merged.iter().copied().eq(&chart_sections) {
        return None;
    }
    let mut combined = String::new();
    for section in merged {
        if is_chord(&section.label) {
            combined.push_str(&section.label);
            combined.push(':');
        } else {
            combined.push('[');
            combined.push_str(&section.label);
            combined.push(']');
        }
        if section.repeat > 1 {
            combined.push_str(&format!(" (x{})", section.repeat));
        }
        combined.push('\n');
        combined.push_str(&section.lyrics);
        combined.push('\n');
    }
    Some(combined)
}

fn decode_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "apos" => Some('\''),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "nbsp" => Some(' '),
        "rsquo" => Some('’'),
        "lsquo" => Some('‘'),
        "rdquo" => Some('”'),
        "ldquo" => Some('“'),
        "mdash" => Some('—'),
        "ndash" => Some('–'),
        _ => {
            let code = entity.strip_prefix('#')?;
            let code = match code.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => code.parse::<u32>().ok()?,
            };
            char::from_u32(code)
        }
    }
}

fn html_to_text(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(start) = rest.find(['<', '&']) {
        text.push_str(&rest[..start]);
        rest = &rest[start..];
        if let Some(tag) = rest.strip_prefix('<').filter(|tag| {
            tag.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!'))
        }) {
            if let Some(end) = tag.find('>') {
                let closing = tag.starts_with('/');
                let name = tag[..end]
                    .trim_start_matches('/')
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or_default();
                if closing && name.eq_ignore_ascii_case("p") {
                    text.push_str("\n\n");
                } else if name.eq_ignore_ascii_case("br")
                    || (closing && name.eq_ignore_ascii_case("div"))
                {
                    text.push('\n');
                }
                rest = &tag[end + 1..];
                continue;
            }
        } else if let Some((entity, remainder)) = rest
            .strip_prefix('&')
            .and_then(|entity| entity.split_once(';'))
        {
            if let Some(value) = decode_entity(entity) {
                text.push(value);
                rest = remainder;
                continue;
            }
        }
        text.push_str(&rest[..1]);
        rest = &rest[1..];
    }
    text.push_str(rest);
    text
}

pub(super) fn lyric_sections(lyrics: &str) -> Vec<Section> {
    let text = normalize_line_breaks(&html_to_text(lyrics));
    let text = text
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if let Some(mark) = trimmed.strip_prefix('[') {
                let equals = mark.trim_start_matches('=');
                if equals.len() < mark.len() {
                    if let Some(rest) = equals.strip_prefix(']') {
                        return rest;
                    }
                }
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n");
    let sections = parse_chart(&text);
    if !sections.is_empty() {
        return sections;
    }

    text.split("\n\n")
        .map(|lyrics| {
            let lyrics = lyrics.trim_matches('\n').trim_end();
            Section {
                label: String::new(),
                lyrics: lyrics.to_owned(),
                repeat: 1,
            }
        })
        .collect()
}
