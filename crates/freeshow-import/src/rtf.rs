//! Plain-text extraction for lyrics and ProPresenter's embedded RTF.
//!
//! Supports scoped Unicode fallback counts and Windows-1252 byte escapes.

/// Extracts plain text from RTF, decoding `\uN` Unicode escapes and
/// turning `\line`/`\par` into newlines. Font/color table and other `{\*...}`/
/// `{\fonttbl...}`/`{\colortbl...}` destination groups are skipped entirely so their
/// contents (e.g. font names) never leak into the output.
pub fn rtf_to_text(rtf: &str) -> String {
    let chars: Vec<char> = rtf.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    let mut skip_depth = None;
    let mut fallback_widths = vec![1];
    let mut fallback_remaining = 0;

    while i < chars.len() {
        match chars[i] {
            '{' => {
                fallback_remaining = 0;
                fallback_widths.push(*fallback_widths.last().unwrap());
                if skip_depth.is_none() && is_skipped_destination(&chars, i + 1) {
                    skip_depth = Some(fallback_widths.len());
                }
                i += 1;
            }
            '}' => {
                fallback_remaining = 0;
                if skip_depth == Some(fallback_widths.len()) {
                    skip_depth = None;
                }
                if fallback_widths.len() > 1 {
                    fallback_widths.pop();
                }
                i += 1;
            }
            '\\' => {
                let (consumed, control) = parse_control(&chars, i);
                i += consumed;
                if skip_depth.is_some() {
                    continue;
                }
                if fallback_remaining > 0 {
                    fallback_remaining -= 1;
                    continue;
                }
                match control {
                    Control::Text(c) => out.extend_from_slice(c.encode_utf16(&mut [0; 2])),
                    Control::Unicode(code) => {
                        out.push(code);
                        fallback_remaining = *fallback_widths.last().unwrap();
                    }
                    Control::Fallback(width) => *fallback_widths.last_mut().unwrap() = width,
                    Control::Other => {}
                }
            }
            '\r' | '\n' => i += 1,
            c => {
                if skip_depth.is_none() {
                    if fallback_remaining > 0 {
                        fallback_remaining -= 1;
                    } else {
                        out.extend_from_slice(c.encode_utf16(&mut [0; 2]));
                    }
                }
                i += 1;
            }
        }
    }

    String::from_utf16_lossy(&out)
}

/// Checks whether the control word right after an opening `{` names a destination
/// group whose contents aren't document text (font table, color table, any `\*` group).
fn is_skipped_destination(chars: &[char], start: usize) -> bool {
    let mut j = start;
    while matches!(chars.get(j), Some('\r' | '\n')) {
        j += 1;
    }
    if j < chars.len() && chars[j] == '\\' {
        j += 1;
        if j < chars.len() && chars[j] == '*' {
            return true;
        }
        let word_start = j;
        while j < chars.len() && chars[j].is_ascii_alphabetic() {
            j += 1;
        }
        let word: String = chars[word_start..j].iter().collect();
        return matches!(
            word.as_str(),
            "fonttbl"
                | "colortbl"
                | "stylesheet"
                | "info"
                | "generator"
                | "pgptbl"
                | "latentstyles"
                | "pict"
                | "object"
        );
    }
    false
}

enum Control {
    Text(char),
    Unicode(u16),
    Fallback(usize),
    Other,
}

/// Returns the number of source characters consumed and the effect of the control.
fn parse_control(chars: &[char], i: usize) -> (usize, Control) {
    let j = i + 1;
    let Some(&symbol) = chars.get(j) else {
        return (1, Control::Other);
    };
    match symbol {
        '\\' | '{' | '}' => return (2, Control::Text(symbol)),
        '~' => return (2, Control::Text('\u{a0}')),
        '\'' => {
            if let Some(hex) = chars.get(j + 1..j + 3) {
                if let (Some(high), Some(low)) = (hex[0].to_digit(16), hex[1].to_digit(16)) {
                    return (
                        4,
                        Control::Text(windows_1252_to_char((high * 16 + low) as u8)),
                    );
                }
            }
            return (2, Control::Other);
        }
        _ if !symbol.is_ascii_alphabetic() => return (2, Control::Other),
        _ => {}
    }

    let mut k = j;
    while chars.get(k).is_some_and(char::is_ascii_alphabetic) {
        k += 1;
    }
    let word: String = chars[j..k].iter().collect();
    let number_start = k;
    if chars.get(k) == Some(&'-') {
        k += 1;
    }
    while chars.get(k).is_some_and(char::is_ascii_digit) {
        k += 1;
    }
    let number = || {
        chars[number_start..k]
            .iter()
            .collect::<String>()
            .parse::<i32>()
            .ok()
    };
    let control = match word.as_str() {
        "u" => number()
            .filter(|n| (-32768..=65535).contains(n))
            .map_or(Control::Other, |n| Control::Unicode(n as u16)),
        "uc" => number()
            .and_then(|n| usize::try_from(n).ok())
            .map_or(Control::Other, Control::Fallback),
        "par" | "line" => Control::Text('\n'),
        "tab" => Control::Text('\t'),
        "emdash" => Control::Text('—'),
        "endash" => Control::Text('–'),
        "lquote" => Control::Text('‘'),
        "rquote" => Control::Text('’'),
        "ldblquote" => Control::Text('“'),
        "rdblquote" => Control::Text('”'),
        _ => Control::Other,
    };
    (k - i + usize::from(chars.get(k) == Some(&' ')), control)
}

pub(crate) fn windows_1252_to_char(byte: u8) -> char {
    // The printable ASCII range (and C0 controls) match Unicode directly; only the
    // 0x80-0x9F block differs from Latin-1 in Windows-1252, and 0xA0-0xFF matches
    // Latin-1 (and therefore Unicode) exactly.
    match byte {
        0x80 => '\u{20AC}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8E => '\u{017D}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02DC}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        _ => byte as char,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_control_words_and_font_color_tables() {
        let rtf = r"{\rtf1\ansi\ansicpg1252{\fonttbl\f0\fnil\fcharset0 Arial;}{\colortbl;\red255\green255\blue255;}\pard\tx0\f0\fs200 Hello World}";
        assert_eq!(rtf_to_text(rtf), "Hello World");
    }

    #[test]
    fn line_and_par_become_newlines() {
        let rtf = r"{\rtf1 Line one\line Line two\par Line three}";
        assert_eq!(rtf_to_text(rtf), "Line one\nLine two\nLine three");
    }

    #[test]
    fn decodes_modern_unicode_escapes() {
        // the exact escape sequence found in a real .pro6 file's RTFData, decoding to
        // real Malayalam text (cross-checked independently via a Python reference
        // implementation of the same algorithm against the real sample)
        let rtf = "{\\rtf1\\uc0 \\u3334 \\u3349 \\u3390 \\u3382 \\u3330 }";
        assert_eq!(rtf_to_text(rtf), "ആകാശം");
    }

    #[test]
    fn decodes_negative_unicode_escapes_as_signed_16_bit() {
        // RTF represents codepoints above U+7FFF as negative signed 16-bit values
        let rtf = r"{\rtf1\uc0 \u-1 }"; // -1 + 65536 = 65535 = U+FFFF
        assert_eq!(rtf_to_text(rtf), "\u{FFFF}");
    }

    #[test]
    fn escaped_braces_and_backslash_are_literal() {
        let rtf = r"{\rtf1 a \{b\} c \\ d}";
        assert_eq!(rtf_to_text(rtf), "a {b} c \\ d");
    }

    #[test]
    fn real_sample_rtf_data_decodes_to_the_real_malayalam_lyric() {
        // the exact base64 RTFData from a real .pro6 file on this machine
        let b64 = "e1xydGYxXGFuc2lcYW5zaWNwZzEyNTJcY29jb2FydGYyNzYxClxjb2NvYXRleHRzY2FsaW5nMFxjb2NvYXBsYXRmb3JtMHtcZm9udHRibFxmMFxmbmlsXGZjaGFyc2V0MCBBcmlhbDt9CntcY29sb3J0Ymw7XHJlZDI1NVxncmVlbjI1NVxibHVlMjU1O1xyZWQyNTVcZ3JlZW4yNTVcYmx1ZTI1NTt9CntcKlxleHBhbmRlZGNvbG9ydGJsOztcY3NzcmdiXGMxMDAwMDBcYzEwMDAwMFxjMTAwMDAwO30KXHBhcmRcdHgwXHR4MFx0eDBcdHgwXHR4MFx0eDBcdHgwXHR4MFx0eDIyMFx0eDIyMFx0eDIyMFx0eDcyMFxwYXJkaXJuYXR1cmFsXHFjXHBhcnRpZ2h0ZW5mYWN0b3IwCgpcZjBcZnMyMDAgXGNmMiBcdWMwIFx1MzMzNCBcdTMzNDkgXHUzMzkwIFx1MzM4MiBcdTMzMzAgIFx1MzM3MyBcdTMzOTQgXHUzMzc0IFx1MzM5MSBcdTMzNzUgXHUzMzkxIFx1MzM4MSAgXHUzMzY4IFx1MzM5MSBcdTM0NTIgXHUzMzc0IFx1MzQwNSBcdTMzNzQgXHUzMzkxIFx1MzM1NCBcdTM0MDUgXHUzMzU0ICBcdTMzNjYgXHUzMzk5IFx1MzM4MSBcdTMzNjYgXHUzMzk5IFx1MzM4MSBcdTM0NTEgXGxpbmUgXHUzMzg0IFx1MzM5MiBcdTMzNzUgXHUzNDAzIFx1MzM2OCBcdTMzOTEgXHUzNDUzICBcdTMzNjggXHUzMzkxIFx1MzM2OCBcdTM0MDUgXHUzMzY4IFx1MzM5MSBcdTMzODEgXHUzMzc2IFx1MzM5OCAgXHUzMzgxIFx1MzM5MCBcdTMzODAgXHUzNDA1IFx1MzM2NCBcdTM0MDUgXHUzMzY0IFx1MzM1OSBcdTM0MDUgXHUzMzU5IFx1MzM5OCB9";
        let bytes =
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).unwrap();
        let rtf = String::from_utf8(bytes).unwrap();
        let text = rtf_to_text(&rtf);
        // ground truth computed independently via a Python reference implementation of
        // this exact algorithm, run directly against this real file's real RTFData
        assert_eq!(
            text.trim(),
            "ആകാശം ഭൂമിയിവ നിർമ്മിച്ച ദേവദേവൻ\nസീയോനിൽ നിന്നിവരെ വാഴ്ത്തട്ടെ"
        );
    }
}
