//! A minimal RTF-to-plain-text extractor, scoped to what ProPresenter's own `.pro6`
//! export actually produces: confirmed against real `.pro6` files on this machine (a
//! real 6588-file worship-song library) that their `RVTextElement` text is RTF using
//! modern `\uc0\uN` Unicode escapes (real Malayalam/Hindi lyrics decode correctly as
//! literal Unicode scalar values - verified by hand against one real file's decoded
//! text), not the older byte-oriented `\'XX` + codepage/charset scheme the real FreeShow
//! converter also supports as a fallback for older RTF producers. This extractor
//! handles the modern `\uN`/`\line`/`\par` case plus `\'XX` as a single-byte Windows-1252
//! fallback (not full charset/DBCS detection - an honest, bounded simplification, not a
//! silent gap: anything needing real charset detection will mis-decode those specific
//! runs, not crash or drop content).

/// Extracts plain text from an RTF byte string, decoding `\uN` Unicode escapes and
/// turning `\line`/`\par` into newlines. Font/color table and other `{\*...}`/
/// `{\fonttbl...}`/`{\colortbl...}` destination groups are skipped entirely so their
/// contents (e.g. font names) never leak into the output.
pub fn rtf_to_text(rtf: &str) -> String {
    let chars: Vec<char> = rtf.chars().collect();
    let mut i = 0;
    let mut out = String::new();
    let mut skip_depth: Option<i32> = None; // Some(depth) while inside a skipped destination group
    let mut depth = 0i32;

    while i < chars.len() {
        match chars[i] {
            '{' => {
                depth += 1;
                if skip_depth.is_none() && is_skipped_destination(&chars, i + 1) {
                    skip_depth = Some(depth);
                }
                i += 1;
            }
            '}' => {
                if skip_depth == Some(depth) {
                    skip_depth = None;
                }
                depth -= 1;
                i += 1;
            }
            '\\' => {
                let (consumed, emitted) = parse_control(&chars, i);
                i += consumed;
                if skip_depth.is_none() {
                    if let Some(text) = emitted {
                        out.push_str(&text);
                    }
                }
            }
            '\r' | '\n' => {
                // raw newlines in the RTF source itself are formatting whitespace, not
                // document content - real line breaks are the `\line`/`\par` control words
                i += 1;
            }
            c => {
                if skip_depth.is_none() {
                    out.push(c);
                }
                i += 1;
            }
        }
    }

    out
}

/// Checks whether the control word right after an opening `{` names a destination
/// group whose contents aren't document text (font table, color table, any `\*` group).
fn is_skipped_destination(chars: &[char], start: usize) -> bool {
    let mut j = start;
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
        return matches!(word.as_str(), "fonttbl" | "colortbl" | "stylesheet" | "info" | "generator" | "pgptbl" | "latentstyles");
    }
    false
}

/// Parses one control word/symbol starting at `chars[i]` (which is the `\`), returning
/// how many chars it consumed and any literal text it should emit.
fn parse_control(chars: &[char], i: usize) -> (usize, Option<String>) {
    let j = i + 1;
    if j >= chars.len() {
        return (1, None);
    }

    match chars[j] {
        '\\' | '{' | '}' => (2, Some(chars[j].to_string())),
        '\'' => {
            // \'XX - a single hex-escaped byte, decoded as Windows-1252 (a bounded
            // fallback, not full charset detection - see module doc comment)
            let hex: String = chars.get(j + 1..j + 3).map(|s| s.iter().collect()).unwrap_or_default();
            if hex.len() == 2 {
                if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                    return (4, Some(windows_1252_to_char(byte).to_string()));
                }
            }
            (2, None)
        }
        'u' if chars.get(j + 1).is_some_and(|c| c.is_ascii_digit() || *c == '-') => {
            let num_start = j + 1;
            let mut k = num_start;
            if chars[k] == '-' {
                k += 1;
            }
            while k < chars.len() && chars[k].is_ascii_digit() {
                k += 1;
            }
            let num_str: String = chars[num_start..k].iter().collect();
            let consumed = k - i;
            let Ok(mut code) = num_str.parse::<i32>() else { return (consumed, None) };
            if code < 0 {
                code += 65536; // RTF represents codepoints >32767 as signed 16-bit
            }
            let text = char::from_u32(code as u32).map(|c| c.to_string());
            // a trailing space right after the escape is RTF's own delimiter, not content
            let consumed = if chars.get(k) == Some(&' ') { consumed + 1 } else { consumed };
            (consumed, text)
        }
        _ if chars[j].is_ascii_alphabetic() => {
            let word_start = j;
            let mut k = j;
            while k < chars.len() && chars[k].is_ascii_alphabetic() {
                k += 1;
            }
            let num_start = k;
            while k < chars.len() && (chars[k].is_ascii_digit() || chars[k] == '-') {
                k += 1;
            }
            let word: String = chars[word_start..num_start].iter().collect();
            let mut consumed = k - i;
            if chars.get(k) == Some(&' ') {
                consumed += 1;
            }
            match word.as_str() {
                "line" => (consumed, Some("\n".to_string())),
                "par" => (consumed, Some("\n".to_string())),
                "tab" => (consumed, Some("\t".to_string())),
                _ => (consumed, None),
            }
        }
        _ => (2, None),
    }
}

fn windows_1252_to_char(byte: u8) -> char {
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
        let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).unwrap();
        let rtf = String::from_utf8(bytes).unwrap();
        let text = rtf_to_text(&rtf);
        // ground truth computed independently via a Python reference implementation of
        // this exact algorithm, run directly against this real file's real RTFData
        assert_eq!(text.trim(), "ആകാശം ഭൂമിയിവ നിർമ്മിച്ച ദേവദേവൻ\nസീയോനിൽ നിന്നിവരെ വാഴ്ത്തട്ടെ");
    }
}
