//! Plain-text extraction for lyrics and ProPresenter's embedded RTF.
//!
//! Supports scoped Unicode fallback counts, Cocoa `\uN` escapes, `\'hh` bytes, and
//! font/document charsets (Windows-1252 and Mac Roman).

use std::collections::HashMap;

/// Extracts plain text from RTF, decoding `\uN` Unicode escapes and
/// turning `\line`/`\par` into newlines. Font/color table and other `{\*...}`/
/// `{\fonttbl...}`/`{\colortbl...}` destination groups are skipped entirely so their
/// contents (e.g. font names) never leak into the output.
pub fn rtf_to_text(rtf: &str) -> String {
    let chars: Vec<char> = rtf.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    let mut skip_depth = None;
    let mut skip_fonttbl = false;
    let mut fallback_widths = vec![1];
    let mut fallback_remaining = 0;
    let mut fonts: HashMap<i32, i32> = HashMap::new();
    let mut current_font = 0;
    // The selected font is group state: `}` restores the one from before the `{`.
    let mut outer_fonts = Vec::new();
    let mut defining_font = 0;
    let mut code_page = 1252u32;

    while i < chars.len() {
        match chars[i] {
            '{' => {
                fallback_remaining = 0;
                fallback_widths.push(*fallback_widths.last().unwrap());
                outer_fonts.push(current_font);
                if skip_depth.is_none() && is_skipped_destination(&chars, i + 1) {
                    skip_depth = Some(fallback_widths.len());
                    skip_fonttbl = destination_word(&chars, i + 1) == "fonttbl";
                }
                i += 1;
            }
            '}' => {
                fallback_remaining = 0;
                if skip_depth == Some(fallback_widths.len()) {
                    skip_depth = None;
                    skip_fonttbl = false;
                }
                if fallback_widths.len() > 1 {
                    fallback_widths.pop();
                }
                current_font = outer_fonts.pop().unwrap_or(current_font);
                i += 1;
            }
            '\\' => {
                let (consumed, control) = parse_control(&chars, i);
                i += consumed;
                if skip_fonttbl {
                    match control {
                        Control::Font(index) => defining_font = index,
                        Control::Charset(charset) => {
                            fonts.insert(defining_font, charset);
                        }
                        _ => {}
                    }
                    continue;
                }
                if skip_depth.is_some() {
                    continue;
                }
                if fallback_remaining > 0 {
                    fallback_remaining -= 1;
                    continue;
                }
                match control {
                    Control::Text(c) => {
                        out.extend_from_slice(c.encode_utf16(&mut [0; 2]));
                    }
                    Control::Byte(byte) => {
                        let charset = fonts.get(&current_font).copied().unwrap_or(0);
                        out.extend_from_slice(
                            charset_byte(charset, code_page, byte).encode_utf16(&mut [0; 2]),
                        );
                    }
                    Control::Unicode(code) => {
                        // Cocoa writes soft breaks as U+2028/U+2029.
                        out.push(match code {
                            0x2028 | 0x2029 => u16::from(b'\n'),
                            _ => code,
                        });
                        fallback_remaining = *fallback_widths.last().unwrap();
                    }
                    Control::Fallback(width) => *fallback_widths.last_mut().unwrap() = width,
                    Control::Font(index) => current_font = index,
                    Control::Charset(_) => {}
                    Control::CodePage(page) => {
                        if page > 0 {
                            code_page = page as u32;
                        }
                    }
                    Control::Ansi => code_page = 1252,
                    Control::Mac => code_page = 10000,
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
fn destination_word(chars: &[char], start: usize) -> String {
    let mut j = start;
    while matches!(chars.get(j), Some('\r' | '\n')) {
        j += 1;
    }
    if j < chars.len() && chars[j] == '\\' {
        j += 1;
        if j < chars.len() && chars[j] == '*' {
            return "*".into();
        }
        let word_start = j;
        while j < chars.len() && chars[j].is_ascii_alphabetic() {
            j += 1;
        }
        return chars[word_start..j].iter().collect();
    }
    String::new()
}

fn is_skipped_destination(chars: &[char], start: usize) -> bool {
    matches!(
        destination_word(chars, start).as_str(),
        "*" | "fonttbl"
            | "colortbl"
            | "stylesheet"
            | "info"
            | "generator"
            | "pgptbl"
            | "latentstyles"
            | "pict"
            | "object"
    )
}

enum Control {
    Text(char),
    Byte(u8),
    Unicode(u16),
    Fallback(usize),
    Font(i32),
    Charset(i32),
    CodePage(i32),
    Ansi,
    Mac,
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
        // Cocoa RTF ends a line with a backslash before the newline, not `\par`.
        '\r' | '\n' => return (2, Control::Text('\n')),
        '\'' => {
            if let Some(hex) = chars.get(j + 1..j + 3) {
                if let (Some(high), Some(low)) = (hex[0].to_digit(16), hex[1].to_digit(16)) {
                    return (4, Control::Byte((high * 16 + low) as u8));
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
        "f" => number().map_or(Control::Other, Control::Font),
        "fcharset" => number().map_or(Control::Other, Control::Charset),
        "ansicpg" => number().map_or(Control::Other, Control::CodePage),
        "ansi" => Control::Ansi,
        "mac" => Control::Mac,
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

fn charset_byte(charset: i32, code_page: u32, byte: u8) -> char {
    if byte < 0x80 {
        return byte as char;
    }
    match charset {
        77 => mac_roman_to_char(byte),
        2 => byte as char,
        _ if code_page == 10000 => mac_roman_to_char(byte),
        _ => windows_1252_to_char(byte),
    }
}

fn mac_roman_to_char(byte: u8) -> char {
    const HIGH: [char; 128] = [
        'Ä', 'Å', 'Ç', 'É', 'Ñ', 'Ö', 'Ü', 'á', 'à', 'â', 'ä', 'ã', 'å', 'ç', 'é', 'è', 'ê', 'ë',
        'í', 'ì', 'î', 'ï', 'ñ', 'ó', 'ò', 'ô', 'ö', 'õ', 'ú', 'ù', 'û', 'ü', '†', '°', '¢', '£',
        '§', '•', '¶', 'ß', '®', '©', '™', '´', '¨', '≠', 'Æ', 'Ø', '∞', '±', '≤', '≥', '¥', 'µ',
        '∂', '∑', '∏', 'π', '∫', 'ª', 'º', 'Ω', 'æ', 'ø', '¿', '¡', '¬', '√', 'ƒ', '≈', '∆', '«',
        '»', '…', '\u{a0}', 'À', 'Ã', 'Õ', 'Œ', 'œ', '–', '—', '“', '”', '‘', '’', '÷', '◊', 'ÿ',
        'Ÿ', '⁄', '€', '‹', '›', 'ﬁ', 'ﬂ', '‡', '·', '‚', '„', '‰', 'Â', 'Ê', 'Á', 'Ë', 'È', 'Í',
        'Î', 'Ï', 'Ì', 'Ó', 'Ô', '\u{f8ff}', 'Ò', 'Ú', 'Û', 'Ù', 'ı', 'ˆ', '˜', '¯', '˘', '˙', '˚',
        '¸', '˝', '˛', 'ˇ',
    ];
    HIGH[(byte - 0x80) as usize]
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
    fn cocoa_backslash_newlines_and_separators_become_newlines() {
        for eol in ["\n", "\r", "\r\n"] {
            let rtf = format!(
                "{{\\rtf1\\ansi Amazing grace, how sweet the sound\\{eol}That saved a wretch like me}}"
            );
            assert_eq!(
                rtf_to_text(&rtf),
                "Amazing grace, how sweet the sound\nThat saved a wretch like me"
            );
        }
        let soft = r"{\rtf1\uc0 I once was lost\u8232 but now am found\u8233 Was blind}";
        assert_eq!(
            rtf_to_text(soft),
            "I once was lost\nbut now am found\nWas blind"
        );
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

    #[test]
    fn cocoa_unicode_escapes_keep_malayalam() {
        let rtf = r"{\rtf1\ansi\ansicpg1252\cocoartf2761{\fonttbl\f0\fnil\fcharset0 Malayalam Sangam MN;}\uc0 \u3366 \u3400 \u3381 \u3330 }";
        assert_eq!(rtf_to_text(rtf), "ദൈവം");
    }

    #[test]
    fn hex_escapes_follow_font_charset() {
        let ansi =
            r"{\rtf1\ansi\ansicpg1252{\fonttbl\f0\fcharset0 Arial;}{\colortbl;}\f0 \'93Quote\'94}";
        assert_eq!(rtf_to_text(ansi), "“Quote”");
        let mac = r"{\rtf1\mac{\fonttbl\f0\fcharset77 Courier;}\f0 \'d2Quote\'d3}";
        assert_eq!(rtf_to_text(mac), "“Quote”");
    }

    #[test]
    fn closing_a_group_restores_the_outer_font() {
        let rtf = r"{\rtf1\ansi{\fonttbl{\f0\fcharset0 Arial;}{\f1\fcharset77 Courier;}}\f0 {\f1 \'d2}\'93 {{\f1 }\'94}}";
        assert_eq!(rtf_to_text(rtf), "““ ”");
    }

    #[test]
    fn font_charset_lookup_uses_the_selected_font() {
        let rtf = r"{\rtf1\ansi{\fonttbl{\f0\fcharset0 Arial;}{\f1\fcharset77 Courier;}}\f0 \'93A\'94 \f1 \'d2B\'d3}";
        assert_eq!(rtf_to_text(rtf), "“A” “B”");
    }
}
