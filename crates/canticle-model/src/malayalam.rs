//! Malayalam typed in English letters ("Manglish"), and back again for search.
//!
//! [`to_malayalam`] turns phonetic Latin into Malayalam script, one word at a time, with
//! a longest-match tokenizer over the table below and a few spelling rules on top:
//!
//! - Vowels: `a aa/A i ii/ee/I u uu/oo/U e E ai o O au/ou`. A vowel after a consonant
//!   becomes its vowel sign (`ka` → ക, `kaa` → കാ). `E` and `O` are always long.
//!   Plain `e` and `o` are long inside a word (`yeshu` → യേശു, `eesho` → ഈശോ) and short
//!   at the start of a word or before a doubled consonant (`ente` → എന്റെ, `ponnu` →
//!   പൊന്നു); a final `e` is short too (`pithaave` → പിതാവെ, `pithaavE` → പിതാവേ).
//! - Consonants join through the virama: `pr` → പ്ര, `kk` → ക്ക, `sth` → സ്ത.
//! - Dental and retroflex: `th` ത, `t` ട, `d` ദ, `dh` ധ; capitals for the retroflex
//!   rest: `T` ട, `Th` ഠ, `D` ഡ, `Dh` ഢ, `N` ണ, `L` ള, `S`/`Sh` ഷ, `R`/`rr` റ.
//! - Clusters: `tth` ത്ത, `cch` ച്ച, `ng` ങ്ങ, `nk` ങ്ക, `nj` ഞ, `nch` ഞ്ച, `nt` ന്റ,
//!   `nth` ന്ത, `nd` ണ്ട, `ndh` ന്ധ, `zh` ഴ, `ksh` ക്ഷ, `x` ക്സ.
//! - Word endings: `n l r N L` after a vowel become chillu letters (`avan` → അവൻ);
//!   `r` before another consonant does too (`kartthaav` → കർത്താവ്). `m` after a vowel
//!   becomes the anusvara ം at the end of a word or before most consonants
//!   (`daivam` → ദൈവം); type `M` for ം anywhere. Any other final consonant takes the
//!   virama (`kartthaav` → കർത്താവ്).
//! - `ru` after a consonant is the vowel sign ൃ (`krupa` → കൃപ, `hrudayam` → ഹൃദയം).
//! - `_` adds a virama and stops the rules above: `n_d` → ന്ദ, `avan_` → അവന്,
//!   `sun_daram` → സുന്ദരം; `saMgeetham` → സംഗീതം keeps `ng` apart.
//! - Ordinary capitalisation is ignored: a capital first letter followed by a lowercase
//!   one is read as lowercase (`Thiru` → തിരു, `Ente` → എന്റെ), and a word in all
//!   capitals is read as lowercase throughout. Capitals elsewhere keep their meaning
//!   (`kaNNu` → കണ്ണു); a one-letter word keeps its capital (`E` → ഏ), and a leading
//!   `_` keeps a first capital too (`_Tha` → ഠ).
//!
//! Anything that isn't an ASCII letter or `_` (spaces, digits, punctuation, Malayalam
//! already typed) is copied through unchanged.
//!
//! [`to_latin`] goes the other way, and [`search_key`] reduces either script to a loose
//! Latin form so "yeshu" finds യേശു and "sthothram" finds സ്തോത്രം.

const VIRAMA: char = '\u{0D4D}';
const ANUSVARA: &str = "\u{0D02}";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Vowel {
    Fixed {
        independent: &'static str,
        sign: &'static str,
    },
    /// Plain `e` or `o`: long or short depends on where it is.
    Mid {
        short: Pair,
        long: Pair,
        /// Short at the end of a word (`e`); `o` stays long there.
        final_short: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Pair {
    independent: &'static str,
    sign: &'static str,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Class {
    Plain,
    /// `m`: may become the anusvara.
    M,
    /// `r`: may become a chillu before a consonant, or ൃ before `u`.
    R,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Consonant {
    text: &'static str,
    chillu: Option<&'static str>,
    class: Class,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Token {
    Vowel(Vowel),
    Consonant(Consonant),
    Anusvara,
    Virama,
}

const fn fixed(independent: &'static str, sign: &'static str) -> Token {
    Token::Vowel(Vowel::Fixed { independent, sign })
}

const fn plain(text: &'static str) -> Token {
    Token::Consonant(Consonant {
        text,
        chillu: None,
        class: Class::Plain,
    })
}

const fn chillu(text: &'static str, chillu: &'static str, class: Class) -> Token {
    Token::Consonant(Consonant {
        text,
        chillu: Some(chillu),
        class,
    })
}

const SHORT_E: Pair = Pair {
    independent: "\u{0D0E}",
    sign: "\u{0D46}",
};
const LONG_E: Pair = Pair {
    independent: "\u{0D0F}",
    sign: "\u{0D47}",
};
const SHORT_O: Pair = Pair {
    independent: "\u{0D12}",
    sign: "\u{0D4A}",
};
const LONG_O: Pair = Pair {
    independent: "\u{0D13}",
    sign: "\u{0D4B}",
};

/// The scheme, longest patterns first within each length. Matching is case-sensitive;
/// letters with no capital meaning are lowercased before matching (see `fold`).
const TABLE: &[(&str, Token)] = &[
    // three letters
    ("tth", plain("\u{0D24}\u{0D4D}\u{0D24}")), // ത്ത
    ("cch", plain("\u{0D1A}\u{0D4D}\u{0D1A}")), // ച്ച
    ("chh", plain("\u{0D1B}")),                 // ഛ
    ("nch", plain("\u{0D1E}\u{0D4D}\u{0D1A}")), // ഞ്ച
    ("nth", plain("\u{0D28}\u{0D4D}\u{0D24}")), // ന്ത
    ("ndh", plain("\u{0D28}\u{0D4D}\u{0D27}")), // ന്ധ
    ("ksh", plain("\u{0D15}\u{0D4D}\u{0D37}")), // ക്ഷ
    // two letters: vowels
    ("aa", fixed("\u{0D06}", "\u{0D3E}")),
    ("ii", fixed("\u{0D08}", "\u{0D40}")),
    ("ee", fixed("\u{0D08}", "\u{0D40}")),
    ("uu", fixed("\u{0D0A}", "\u{0D42}")),
    ("oo", fixed("\u{0D0A}", "\u{0D42}")),
    ("ai", fixed("\u{0D10}", "\u{0D48}")),
    ("au", fixed("\u{0D14}", "\u{0D4C}")),
    ("ou", fixed("\u{0D14}", "\u{0D4C}")),
    // two letters: consonants
    ("kh", plain("\u{0D16}")),                 // ഖ
    ("gh", plain("\u{0D18}")),                 // ഘ
    ("ng", plain("\u{0D19}\u{0D4D}\u{0D19}")), // ങ്ങ
    ("nk", plain("\u{0D19}\u{0D4D}\u{0D15}")), // ങ്ക
    ("ch", plain("\u{0D1A}")),                 // ച
    ("jh", plain("\u{0D1D}")),                 // ഝ
    ("nj", plain("\u{0D1E}")),                 // ഞ
    ("Th", plain("\u{0D20}")),                 // ഠ
    ("Dh", plain("\u{0D22}")),                 // ഢ
    ("nd", plain("\u{0D23}\u{0D4D}\u{0D1F}")), // ണ്ട
    ("nt", plain("\u{0D28}\u{0D4D}\u{0D31}")), // ന്റ
    ("th", plain("\u{0D24}")),                 // ത
    ("dh", plain("\u{0D27}")),                 // ധ
    ("ph", plain("\u{0D2B}")),                 // ഫ
    ("bh", plain("\u{0D2D}")),                 // ഭ
    ("rr", plain("\u{0D31}")),                 // റ
    ("zh", plain("\u{0D34}")),                 // ഴ
    ("sh", plain("\u{0D36}")),                 // ശ
    ("Sh", plain("\u{0D37}")),                 // ഷ
    // one letter: vowels
    ("a", fixed("\u{0D05}", "")),
    ("A", fixed("\u{0D06}", "\u{0D3E}")),
    ("i", fixed("\u{0D07}", "\u{0D3F}")),
    ("I", fixed("\u{0D08}", "\u{0D40}")),
    ("u", fixed("\u{0D09}", "\u{0D41}")),
    ("U", fixed("\u{0D0A}", "\u{0D42}")),
    (
        "e",
        Token::Vowel(Vowel::Mid {
            short: SHORT_E,
            long: LONG_E,
            final_short: true,
        }),
    ),
    ("E", fixed("\u{0D0F}", "\u{0D47}")),
    (
        "o",
        Token::Vowel(Vowel::Mid {
            short: SHORT_O,
            long: LONG_O,
            final_short: false,
        }),
    ),
    ("O", fixed("\u{0D13}", "\u{0D4B}")),
    // one letter: consonants
    ("k", plain("\u{0D15}")),                            // ക
    ("c", plain("\u{0D15}")),                            // ക
    ("q", plain("\u{0D15}")),                            // ക
    ("g", plain("\u{0D17}")),                            // ഗ
    ("j", plain("\u{0D1C}")),                            // ജ
    ("t", plain("\u{0D1F}")),                            // ട
    ("T", plain("\u{0D1F}")),                            // ട
    ("D", plain("\u{0D21}")),                            // ഡ
    ("N", chillu("\u{0D23}", "\u{0D7A}", Class::Plain)), // ണ ൺ
    ("d", plain("\u{0D26}")),                            // ദ
    ("n", chillu("\u{0D28}", "\u{0D7B}", Class::Plain)), // ന ൻ
    ("p", plain("\u{0D2A}")),                            // പ
    ("f", plain("\u{0D2B}")),                            // ഫ
    ("b", plain("\u{0D2C}")),                            // ബ
    (
        "m",
        Token::Consonant(Consonant {
            text: "\u{0D2E}",
            chillu: None,
            class: Class::M,
        }),
    ), // മ
    ("y", plain("\u{0D2F}")),                            // യ
    ("r", chillu("\u{0D30}", "\u{0D7C}", Class::R)),     // ര ർ
    ("R", plain("\u{0D31}")),                            // റ
    ("l", chillu("\u{0D32}", "\u{0D7D}", Class::Plain)), // ല ൽ
    ("L", chillu("\u{0D33}", "\u{0D7E}", Class::Plain)), // ള ൾ
    ("v", plain("\u{0D35}")),                            // വ
    ("w", plain("\u{0D35}")),                            // വ
    ("S", plain("\u{0D37}")),                            // ഷ
    ("s", plain("\u{0D38}")),                            // സ
    ("h", plain("\u{0D39}")),                            // ഹ
    ("x", plain("\u{0D15}\u{0D4D}\u{0D38}")),            // ക്സ
    ("z", plain("\u{0D38}")),                            // സ
    ("M", Token::Anusvara),
    ("_", Token::Virama),
];

/// Letters whose capital means something different in the scheme.
fn fold(c: char) -> char {
    if c.is_ascii_uppercase() && !"AIUEOTDNLRSM".contains(c) {
        c.to_ascii_lowercase()
    } else {
        c
    }
}

/// Characters a phonetic word is made of.
pub fn is_phonetic_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

/// A word's letters ready for matching. Sentence and title case are ordinary
/// capitalisation, not the scheme: the first letter of a longer word is read as
/// lowercase when the next one is lowercase ("Thiru" → തിരു, "Nanni" → നന്നി), and a
/// word in all capitals is read as lowercase throughout. Capitals elsewhere keep their
/// meaning ("kaNNu" → കണ്ണു, "LLa" → ള്ള); a leading `_` keeps the first one too
/// ("_Tha" → ഠ).
fn letters(word: &str) -> Vec<char> {
    let mut chars: Vec<char> = word.chars().collect();
    let count = chars.iter().filter(|c| c.is_ascii_alphabetic()).count();
    if count > 1 {
        if chars.iter().all(|c| !c.is_ascii_lowercase()) {
            chars.iter_mut().for_each(|c| *c = c.to_ascii_lowercase());
        } else if chars.get(1).is_some_and(|c| c.is_ascii_lowercase()) {
            chars[0] = chars[0].to_ascii_lowercase();
        }
    }
    chars.into_iter().map(fold).collect()
}

fn tokenize(word: &str) -> Vec<Token> {
    let chars = letters(word);
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let mut matched = None;
        for len in (1..=3).rev() {
            if at + len > chars.len() {
                continue;
            }
            let piece: String = chars[at..at + len].iter().collect();
            if let Some((_, token)) = TABLE.iter().find(|(pattern, _)| *pattern == piece) {
                matched = Some((*token, len));
                break;
            }
        }
        match matched {
            Some((token, len)) => {
                tokens.push(token);
                at += len;
            }
            // Every ASCII letter is in the table; skip anything else defensively.
            None => at += 1,
        }
    }
    tokens
}

/// `m` stays a full consonant before these; elsewhere it becomes the anusvara.
fn keeps_m(next: &Consonant) -> bool {
    [
        "\u{0D2E}", "\u{0D2A}", "\u{0D2C}", "\u{0D2F}", "\u{0D30}", "\u{0D32}", "\u{0D35}",
    ]
    .contains(&next.text)
}

/// A doubled consonant (or a cluster that sounds doubled) shortens the e/o before it.
fn doubled(tokens: &[Token], at: usize) -> bool {
    match (tokens.get(at), tokens.get(at + 1)) {
        (Some(Token::Consonant(a)), Some(Token::Consonant(b))) if a.text == b.text => true,
        (Some(Token::Consonant(a)), _) => {
            let mut chars = a.text.chars();
            matches!((chars.next(), chars.next(), chars.next()), (Some(x), Some(VIRAMA), Some(y)) if x == y)
        }
        _ => false,
    }
}

fn render(tokens: &[Token], out: &mut String) {
    // A bare consonant waiting for a vowel sign, a virama or the end of the word.
    let mut pending = false;
    // The last token written was a vowel (so chillu and anusvara rules apply).
    let mut after_vowel = false;
    let mut skip_next = false;
    for (at, token) in tokens.iter().enumerate() {
        if std::mem::take(&mut skip_next) {
            continue;
        }
        let next = tokens.get(at + 1);
        match *token {
            Token::Vowel(vowel) => {
                let pair = match vowel {
                    Vowel::Fixed { independent, sign } => Pair { independent, sign },
                    Vowel::Mid {
                        short,
                        long,
                        final_short,
                    } => {
                        if !pending || (final_short && next.is_none()) || doubled(tokens, at + 1) {
                            short
                        } else {
                            long
                        }
                    }
                };
                out.push_str(if pending { pair.sign } else { pair.independent });
                pending = false;
                after_vowel = true;
            }
            Token::Consonant(consonant) => {
                let next_consonant = match next {
                    Some(Token::Consonant(c)) => Some(c),
                    _ => None,
                };
                if consonant.class == Class::R
                    && pending
                    && next == Some(&fixed("\u{0D09}", "\u{0D41}"))
                {
                    out.push('\u{0D43}'); // ൃ
                    pending = false;
                    after_vowel = true;
                    skip_next = true;
                    continue;
                }
                if after_vowel {
                    if consonant.class == Class::M
                        && (next.is_none() || next_consonant.is_some_and(|c| !keeps_m(c)))
                    {
                        out.push_str(ANUSVARA);
                        after_vowel = false;
                        continue;
                    }
                    let r_before_consonant = consonant.class == Class::R
                        && next_consonant.is_some_and(|c| c.text != "\u{0D2F}");
                    if let Some(chillu) = consonant.chillu {
                        if next.is_none() || r_before_consonant {
                            out.push_str(chillu);
                            after_vowel = false;
                            continue;
                        }
                    }
                }
                if pending {
                    out.push(VIRAMA);
                }
                out.push_str(consonant.text);
                pending = true;
                after_vowel = false;
            }
            Token::Anusvara => {
                if pending {
                    out.push(VIRAMA);
                }
                out.push_str(ANUSVARA);
                pending = false;
                after_vowel = false;
            }
            Token::Virama => {
                if pending {
                    out.push(VIRAMA);
                }
                pending = false;
                after_vowel = false;
            }
        }
    }
    if pending {
        out.push(VIRAMA);
    }
}

/// Converts phonetic Latin to Malayalam script. Words are runs of ASCII letters and `_`;
/// everything else is copied through.
pub fn to_malayalam(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    let mut word = String::new();
    for c in text.chars() {
        if is_phonetic_letter(c) {
            word.push(c);
        } else {
            if !word.is_empty() {
                render(&tokenize(&word), &mut out);
                word.clear();
            }
            out.push(c);
        }
    }
    if !word.is_empty() {
        render(&tokenize(&word), &mut out);
    }
    out
}

pub(crate) fn consonant_latin(c: char) -> Option<&'static str> {
    Some(match c {
        'ക' => "k",
        'ഖ' => "kh",
        'ഗ' => "g",
        'ഘ' => "gh",
        'ങ' => "ng",
        'ച' => "ch",
        'ഛ' => "chh",
        'ജ' => "j",
        'ഝ' => "jh",
        'ഞ' => "nj",
        'ട' => "t",
        'ഠ' => "th",
        'ഡ' => "d",
        'ഢ' => "dh",
        'ണ' => "n",
        'ത' | 'ഥ' => "th",
        'ദ' => "d",
        'ധ' => "dh",
        'ന' => "n",
        'പ' => "p",
        'ഫ' => "ph",
        'ബ' => "b",
        'ഭ' => "bh",
        'മ' => "m",
        'യ' => "y",
        'ര' | 'റ' => "r",
        'ല' | 'ള' => "l",
        'ഴ' => "zh",
        'വ' => "v",
        'ശ' | 'ഷ' => "sh",
        'സ' => "s",
        'ഹ' => "h",
        _ => return None,
    })
}

pub(crate) fn sign_latin(c: char) -> Option<&'static str> {
    Some(match c {
        'ാ' => "aa",
        'ി' => "i",
        'ീ' => "ee",
        'ു' => "u",
        'ൂ' => "oo",
        'ൃ' => "ru",
        'െ' | 'േ' => "e",
        'ൈ' => "ai",
        'ൊ' | 'ോ' => "o",
        'ൌ' | 'ൗ' => "au",
        '്' => "",
        _ => return None,
    })
}

pub(crate) fn other_latin(c: char) -> Option<&'static str> {
    Some(match c {
        'അ' => "a",
        'ആ' => "aa",
        'ഇ' => "i",
        'ഈ' => "ee",
        'ഉ' => "u",
        'ഊ' => "oo",
        'ഋ' => "ru",
        'എ' | 'ഏ' => "e",
        'ഐ' => "ai",
        'ഒ' | 'ഓ' => "o",
        'ഔ' => "au",
        'ൺ' | 'ൻ' => "n",
        'ർ' => "r",
        'ൽ' | 'ൾ' => "l",
        'ൿ' => "k",
        'ം' => "m",
        'ഃ' => "h",
        '\u{200C}' | '\u{200D}' => "",
        _ => return None,
    })
}

/// Malayalam script back to a plain Latin spelling (lowercase, no capitals scheme).
/// Other characters are copied through.
pub fn to_latin(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        // Clusters whose sound isn't the sum of their letters.
        if chars.get(at + 1) == Some(&VIRAMA) {
            let cluster = match (c, chars.get(at + 2)) {
                ('ന', Some('റ')) => Some("nt"),
                ('റ', Some('റ')) => Some("tt"),
                ('ങ', Some('ങ')) => Some("ng"),
                ('ഞ', Some('ഞ')) => Some("nj"),
                ('ണ', Some('ട')) => Some("nd"),
                _ => None,
            };
            if let Some(cluster) = cluster {
                out.push_str(cluster);
                at += 3;
                match chars.get(at).and_then(|&c| sign_latin(c)) {
                    Some(sign) => {
                        out.push_str(sign);
                        at += 1;
                    }
                    None => out.push('a'),
                }
                continue;
            }
        }
        if let Some(base) = consonant_latin(c) {
            out.push_str(base);
            match chars.get(at + 1).and_then(|&c| sign_latin(c)) {
                Some(sign) => {
                    out.push_str(sign);
                    at += 2;
                }
                None => {
                    out.push('a');
                    at += 1;
                }
            }
        } else if let Some(latin) = other_latin(c).or_else(|| sign_latin(c)) {
            out.push_str(latin);
            at += 1;
        } else {
            out.extend(c.to_lowercase());
            at += 1;
        }
    }
    out
}

/// A loose Latin form of `text` in either script, for "does the title contain the
/// query" searches that ignore long vowels, aspiration, doubling and dental/retroflex.
pub fn search_key(text: &str) -> String {
    let latin = to_latin(text).to_lowercase();
    let mut key = latin;
    for (from, to) in [
        ("chh", "c"),
        ("ch", "c"),
        ("sh", "s"),
        ("zh", "z"),
        ("th", "t"),
        ("dh", "d"),
        ("kh", "k"),
        ("gh", "g"),
        ("jh", "j"),
        ("ph", "p"),
        ("bh", "b"),
        ("f", "p"),
        ("w", "v"),
        ("q", "k"),
        ("x", "ks"),
        ("aa", "a"),
        ("ee", "i"),
        ("ii", "i"),
        ("oo", "u"),
        ("uu", "u"),
        ("ou", "au"),
    ] {
        key = key.replace(from, to);
    }
    let mut out = String::with_capacity(key.len());
    let mut last = None;
    for c in key.chars() {
        let c = if c.is_alphanumeric() { c } else { ' ' };
        if Some(c) == last {
            continue;
        }
        if c == ' ' && (out.is_empty()) {
            continue;
        }
        out.push(c);
        last = Some(c);
    }
    out.trim_end().to_owned()
}

/// Whether `haystack` (a title in any script) loosely contains `query`.
pub fn loosely_contains(haystack: &str, query: &str) -> bool {
    let query = search_key(query);
    !query.is_empty() && search_key(haystack).contains(&query)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ml(latin: &str) -> String {
        to_malayalam(latin)
    }

    #[test]
    fn worship_words() {
        for (latin, script) in [
            ("yeshu", "യേശു"),
            ("sthothram", "സ്തോത്രം"),
            ("daivam", "ദൈവം"),
            ("kartthav", "കർത്തവ്"),
            ("kartthaav", "കർത്താവ്"),
            ("karthaav", "കർതാവ്"),
            ("krupa", "കൃപ"),
            ("hrudayam", "ഹൃദയം"),
            ("ente", "എന്റെ"),
            ("ninte", "നിന്റെ"),
            ("avan", "അവൻ"),
            ("avar", "അവർ"),
            ("ningaL", "നിങ്ങൾ"),
            ("amma", "അമ്മ"),
            ("santhosham", "സന്തോശം"),
            ("santhoSham", "സന്തോഷം"),
            ("sneham", "സ്നേഹം"),
            ("eesho", "ഈശോ"),
            ("prarthana", "പ്രർതന"),
            ("mazha", "മഴ"),
            ("vazhi", "വഴി"),
            ("njaan", "ഞാൻ"),
            ("undu", "ഉണ്ടു"),
            ("anchu", "അഞ്ചു"),
            ("sankaTam", "സങ്കടം"),
            ("ponnu", "പൊന്നു"),
            ("poyi", "പോയി"),
            ("ellaam", "എല്ലാം"),
            ("oru", "ഒരു"),
            ("kaaRRu", "കാറ്റു"),
            ("rakshakan", "രക്ഷകൻ"),
            ("aaraadhana", "ആരാധന"),
            ("sambhavam", "സംഭവം"),
            ("pithaave", "പിതാവെ"),
            ("pithaavE", "പിതാവേ"),
        ] {
            assert_eq!(ml(latin), script, "{latin}");
        }
    }

    #[test]
    fn vowels_standalone_and_as_signs() {
        assert_eq!(ml("a aa i ii u uu ai au"), "അ ആ ഇ ഈ ഉ ഊ ഐ ഔ");
        assert_eq!(ml("A I U E O"), "ആ ഈ ഊ ഏ ഓ");
        assert_eq!(ml("ka kaa ki kee ku koo kai kau"), "ക കാ കി കീ കു കൂ കൈ കൌ");
        assert_eq!(ml("kE kO"), "കേ കോ");
        // e/o: short at the start, end, or before a doubled consonant; long inside.
        assert_eq!(ml("e o"), "എ ഒ");
        assert_eq!(ml("ke ko"), "കെ കോ");
        assert_eq!(ml("kevi kovi"), "കേവി കോവി");
        assert_eq!(ml("kettu kottu"), "കെട്ടു കൊട്ടു");
        assert_eq!(ml("thengaa"), "തെങ്ങാ");
    }

    #[test]
    fn consonant_variants() {
        assert_eq!(ml("tha ta _Ta _Tha da dha _Da _Dha"), "ത ട ട ഠ ദ ധ ഡ ഢ");
        assert_eq!(ml("na _Na la _La ra _Ra rra"), "ന ണ ല ള ര റ റ");
        assert_eq!(ml("sha _Sha _Sa sa zha"), "ശ ഷ ഷ സ ഴ");
        assert_eq!(ml("ka kha ga gha cha chha ja jha nja"), "ക ഖ ഗ ഘ ച ഛ ജ ഝ ഞ");
        assert_eq!(ml("pa pha fa ba bha ma ya va wa ha"), "പ ഫ ഫ ബ ഭ മ യ വ വ ഹ");
        assert_eq!(ml("tta ttha ththa ccha chcha"), "ട്ട ത്ത ത്ത ച്ച ച്ച");
        assert_eq!(
            ml("nga nka nja ncha nta ntha nda ndha"),
            "ങ്ങ ങ്ക ഞ ഞ്ച ന്റ ന്ത ണ്ട ന്ധ"
        );
        assert_eq!(ml("ksha xa"), "ക്ഷ ക്സ");
    }

    #[test]
    fn conjuncts_through_virama() {
        assert_eq!(ml("kka"), "ക്ക");
        assert_eq!(ml("pra"), "പ്ര");
        assert_eq!(ml("sthree"), "സ്ത്രീ");
        assert_eq!(ml("nna"), "ന്ന");
        assert_eq!(ml("LLa"), "ള്ള");
        assert_eq!(ml("ryaa"), "ര്യാ");
    }

    #[test]
    fn chillu_letters_at_word_end() {
        assert_eq!(ml("kan kaN kal kaL kar"), "കൻ കൺ കൽ കൾ കർ");
        // Only after a vowel; after a consonant the word ends in a virama.
        assert_eq!(ml("kann"), "കന്ന്");
        assert_eq!(ml("n"), "ന്");
        // r before a consonant is a chillu, except before y.
        assert_eq!(ml("dharmam"), "ധർമം");
        assert_eq!(ml("aarya"), "ആര്യ");
    }

    #[test]
    fn anusvara_rules() {
        assert_eq!(ml("daivam"), "ദൈവം");
        assert_eq!(ml("samsaaram"), "സംസാരം");
        assert_eq!(ml("amma"), "അമ്മ");
        assert_eq!(ml("kampu"), "കമ്പു");
        assert_eq!(ml("ma"), "മ");
        assert_eq!(ml("saMgeetham"), "സംഗീതം");
        assert_eq!(ml("kaMm"), "കംമ്");
    }

    #[test]
    fn underscore_forces_a_virama() {
        assert_eq!(ml("an_dam"), "അന്ദം");
        assert_eq!(ml("avan_"), "അവന്");
        assert_eq!(ml("_"), "");
    }

    #[test]
    fn non_letters_pass_through() {
        assert_eq!(ml("yeshu, daivam!\n123"), "യേശു, ദൈവം!\n123");
        assert_eq!(ml("യേശു yeshu"), "യേശു യേശു");
        assert_eq!(ml(""), "");
    }

    #[test]
    fn capitals_without_a_meaning_fold_to_lowercase() {
        assert_eq!(ml("Yeshu"), "യേശു");
        assert_eq!(ml("Krupa"), ml("krupa"));
        assert_eq!(ml("YeShu"), "യേഷു");
    }

    #[test]
    fn capitalised_words_read_as_lowercase_at_the_first_letter() {
        for (latin, script) in [
            ("Ente", "എന്റെ"),
            ("Avan", "അവൻ"),
            ("Daivam", "ദൈവം"),
            ("Sthothram", "സ്തോത്രം"),
            ("Rakshakan", "രക്ഷകൻ"),
            ("Nanni", "നന്നി"),
            ("Thiru", "തിരു"),
            ("Oru", "ഒരു"),
            ("Ithu", "ഇതു"),
            ("Eesho", "ഈശോ"),
            ("Yeshu Daivam", "യേശു ദൈവം"),
        ] {
            assert_eq!(ml(latin), script, "{latin}");
        }
        // All capitals: the whole word is ordinary letters.
        assert_eq!(ml("ENTE"), "എന്റെ");
        assert_eq!(ml("DAIVAM"), "ദൈവം");
        // Capitals inside a word keep their meaning.
        assert_eq!(ml("kaNNu"), "കണ്ണു");
        assert_eq!(ml("KaNNu"), "കണ്ണു");
        assert_eq!(ml("ningaL"), "നിങ്ങൾ");
        assert_eq!(ml("LLa"), "ള്ള");
        // A one-letter word keeps its capital, and so does a word after `_`.
        assert_eq!(ml("E O"), "ഏ ഓ");
        assert_eq!(ml("_Thalam _Nanni"), "ഠലം ണന്നി");
    }

    #[test]
    fn workarounds_for_clusters() {
        assert_eq!(ml("saMgeetham"), "സംഗീതം");
        assert_eq!(ml("sun_daram"), "സുന്ദരം");
    }

    #[test]
    fn deterministic() {
        for word in ["yeshu", "sthothram", "kartthav", "x_y_z"] {
            assert_eq!(ml(word), ml(word));
        }
    }

    #[test]
    fn back_to_latin() {
        assert_eq!(to_latin("യേശു"), "yeshu");
        assert_eq!(to_latin("സ്തോത്രം"), "sthothram");
        assert_eq!(to_latin("ദൈവം"), "daivam");
        assert_eq!(to_latin("എന്റെ"), "ente");
        assert_eq!(to_latin("നിങ്ങൾ"), "ningal");
        assert_eq!(to_latin("ഉണ്ട്"), "und");
        assert_eq!(to_latin("കർത്താവ്"), "karththaav");
        assert_eq!(to_latin("Amazing Grace"), "amazing grace");
    }

    #[test]
    fn loose_search_across_scripts() {
        assert!(loosely_contains("യേശു എൻ ദൈവം", "yeshu"));
        assert!(loosely_contains("യേശു എൻ ദൈവം", "daivam"));
        assert!(loosely_contains("സ്തോത്രം പാടും", "sthothram"));
        assert!(loosely_contains("സ്തോത്രം പാടും", "stothram"));
        assert!(loosely_contains("കർത്താവ് നല്ലവൻ", "karthav"));
        assert!(loosely_contains("എന്റെ യേശു", "ente"));
        assert!(loosely_contains("Amazing Grace", "amazing"));
        assert!(loosely_contains("Amazing Grace", "AMAZING GR"));
        // A Malayalam query against a Malayalam title.
        assert!(loosely_contains("യേശു എൻ ദൈവം", "ദൈവം"));
        assert!(!loosely_contains("യേശു എൻ ദൈവം", "krupa"));
        assert!(!loosely_contains("anything", ""));
        assert!(!loosely_contains("anything", "  "));
    }

    #[test]
    fn typed_words_find_their_own_script() {
        for word in [
            "yeshu",
            "sthothram",
            "daivam",
            "kartthaav",
            "krupa",
            "ente",
            "sneham",
        ] {
            assert!(
                loosely_contains(&to_malayalam(word), word),
                "{word} → {}",
                to_malayalam(word)
            );
        }
    }
}
