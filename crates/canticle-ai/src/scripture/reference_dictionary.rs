// Spoken reference dictionaries from FreeShow's referenceDictionary.ts and mishearings.ts.

pub(super) const CHAPTER_PATTERN: &str =
    "chapter|chapitre|capítulo|capitulo|kapitel|capitolo|hoofdstuk|kapittel";

pub(super) const VERSE_PATTERN: &str = "verses|verse|versets|verset|versículos|versículo|versiculos|versiculo|versetti|versetto|versen|vers";

pub(super) const JOINER_PATTERN: &str = "and|et|y|und|e|en|og";

pub(super) const RANGE_PATTERN: &str = "through|to|jusqu'à|hasta|bis|tot|til|à";

pub(super) const OF_PATTERN: &str = "of|de|du|del|von|van|av|di";

pub(super) const THE_PATTERN: &str = "the|le|la|les|el|der|die|das|den|det|il|de|het";

pub(super) const PSALM_PATTERN: &str = "psalm|psaume|salmo|salme";

pub(super) const BOOK_ORDINAL_PREFIXES: &[(&str, i64)] = &[
    // 1st
    ("first", 1),
    ("premier", 1),
    ("première", 1),
    ("primer", 1),
    ("primero", 1),
    ("primera", 1),
    ("primeiro", 1),
    ("primeira", 1),
    ("erste", 1),
    ("erster", 1),
    ("eerste", 1),
    ("første", 1),
    ("forste", 1),
    ("primo", 1),
    ("prima", 1),
    // 2nd
    ("second", 2),
    ("seconde", 2),
    ("deuxième", 2),
    ("segundo", 2),
    ("segunda", 2),
    ("zweite", 2),
    ("zweiter", 2),
    ("tweede", 2),
    ("andre", 2),
    ("annen", 2),
    // 3rd
    ("third", 3),
    ("troisième", 3),
    ("tercer", 3),
    ("tercero", 3),
    ("tercera", 3),
    ("terceiro", 3),
    ("terceira", 3),
    ("dritte", 3),
    ("dritter", 3),
    ("derde", 3),
    ("tredje", 3),
    ("terzo", 3),
    ("terza", 3),
];

pub(super) const PSALM_NAMES: &[(&str, &str)] = &[
    ("psalms", "Psalm"),
    ("psaumes", "Psaume"),
    ("salmos", "Salmo"),
    ("psalmen", "Psalm"),
    ("salmer", "Salme"),
    ("salmi", "Salmo"),
];

pub(super) const MISHEARINGS: &[(&str, &str)] = &[
    // Phonetic & ASR Mishearings
    ("palm", "psalm"),
    ("palms", "psalms"),
    ("genes", "genesis"),
    ("joan", "jonah"),
    ("ask", "exodus"),
    ("genius", "genesis"),
    ("exit", "exodus"),
    ("josh", "joshua"),
    ("ester", "esther"),
    ("proverb", "proverbs"),
    ("jeremy", "jeremiah"),
    ("lamentation", "lamentations"),
    ("jose", "joseph"),
    ("hose", "hosea"),
    ("jewel", "joel"),
    ("mica", "micah"),
    ("johny", "john"),
    ("romance", "romans"),
    ("corinthian", "corinthians"),
    ("galatian", "galatians"),
    ("ephesian", "ephesians"),
    ("colossian", "colossians"),
    ("collisions", "colossians"),
    ("philman", "philemon"),
    ("philamon", "philemon"),
    ("filman", "philemon"),
    ("hebrew", "hebrews"),
    ("revelations", "revelation"),
    ("revolution", "revelation"),
    ("revolutions", "revelation"),
    // Common Book Abbreviations
    ("mat", "matthew"),
    ("matt", "matthew"),
    ("gen", "genesis"),
    ("ex", "exodus"),
    ("lev", "leviticus"),
    ("num", "numbers"),
    ("deut", "deuteronomy"),
    ("sam", "samuel"),
    ("ps", "psalms"),
    ("psa", "psalms"),
    ("prov", "proverbs"),
    ("eccl", "ecclesiastes"),
    ("isa", "isaiah"),
    ("jer", "jeremiah"),
    ("dan", "daniel"),
    ("hos", "hosea"),
    ("hab", "habakkuk"),
    ("zeph", "zephaniah"),
    ("hag", "haggai"),
    ("zech", "zechariah"),
    ("mal", "malachi"),
    ("rom", "romans"),
    ("cor", "corinthians"),
    ("gal", "galatians"),
    ("eph", "ephesians"),
    ("phil", "philippians"),
    ("col", "colossians"),
    ("thess", "thessalonians"),
    ("tim", "timothy"),
    ("heb", "hebrews"),
    ("rev", "revelation"),
    // Ordinal Number Mishearings
    ("thirst", "first"),
    ("sec", "second"),
    ("turd", "third"),
    ("ford", "fourth"),
    ("for", "four"),
    // Other Mishearings
    ("cha", "chapter"),
];
