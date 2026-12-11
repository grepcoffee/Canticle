# Demo content for docs screenshots

Everything here is public domain or written for this repository (and released with it).
`src/demo_content.rs` loads these files, tests them, and seeds the screenshot libraries.
No network or AI calls are made.

## Holy, Holy, Holy (`holy-holy-holy/<language>/Holy Holy Holy.txt`)

Stanzas 1 and 3 of the hymn, split into half-lines so three stacked languages fit on a slide.

| Folder | Text | Status |
|---|---|---|
| `en` | Reginald Heber (1783–1826), first published 1826/1827 | Public domain. [Hymnary.org](https://hymnary.org/text/holy_holy_holy_lord_god_almighty_early) |
| `es` | Juan Bautista Cabrera (1837–1916), "¡Santo! ¡Santo! ¡Santo! Señor omnipotente", stanzas 1 and 4 of his version (they match Heber's 1 and 3) | Public domain: the translator died in 1916, and it is printed in the *Himnario Cristiano* (1908, #84). [Text](https://hymnary.org/text/santo_santo_santo_senor_omnipotente), [1908 hymnal](https://hymnary.org/hymn/HC1908/84) |
| `hi`, `hi-Latn` | Hindi translation and transliteration | **Our own new translation.** Needs checking by a native speaker. |
| `ml`, `ml-Latn` | Malayalam translation and transliteration | **Our own new translation.** Needs checking by a native speaker. |

We found no Hindi or Malayalam translation that we could verify was published before 1929.
A Malayalam version on Hymnary.org is anonymous and undated, so we did not use it.

## Sermon "A Lamp unto My Feet" (in `src/demo_content.rs`)

The scripture (Psalm 119:105 and 119:130) is from the King James Version. The title,
points and closing line were written for this repository. No real person or church is named.
