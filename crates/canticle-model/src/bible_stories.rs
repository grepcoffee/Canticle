//! Well-known Bible stories and passages by name, so that "David and Goliath" finds
//! 1 Samuel 17 although no verse says it that way. Only references are kept, so it works
//! with every Bible version.
//!
//! The story list and the word-splitting rules are adapted from `stories.rs` of
//! WorshipBeam Desktop (<https://github.com/WorshipBeam/worshipbeam-desktop>, commit
//! 0d402b3), Copyright (C) 2026 WorshipBeam, GPL-3.0.

use crate::bible_search::{fold, words as split_words};
use crate::malayalam::search_key;
use std::sync::OnceLock;

/// (English names, Malayalam names, book, first chapter, first verse, last chapter,
/// last verse). Names are split by `|`; the first of each is the one shown.
type Entry = (&'static str, &'static str, &'static str, i64, i64, i64, i64);

#[rustfmt::skip]
const STORIES: &[Entry] = &[
    ("Creation|Seven days of creation", "സൃഷ്ടി|ലോകസൃഷ്ടി", "GEN", 1, 1, 2, 3),
    ("Adam and Eve|Garden of Eden", "ആദാമും ഹവ്വയും|ഏദെൻ തോട്ടം", "GEN", 2, 4, 2, 25),
    ("The fall|Forbidden fruit|The serpent", "പാപത്തിന്റെ തുടക്കം|വിലക്കപ്പെട്ട കനി", "GEN", 3, 1, 3, 24),
    ("Cain and Abel", "കയീനും ഹാബേലും", "GEN", 4, 1, 4, 16),
    ("Enoch walked with God", "ഹാനോക്ക്", "GEN", 5, 21, 5, 24),
    ("Noah's ark|Noah and the flood", "നോഹയുടെ പെട്ടകം|ജലപ്രളയം", "GEN", 6, 9, 9, 17),
    ("God's covenant with Noah|Rainbow", "മഴവില്ല്|നോഹയോടുള്ള ഉടമ്പടി", "GEN", 9, 8, 9, 17),
    ("Tower of Babel", "ബാബേൽ ഗോപുരം", "GEN", 11, 1, 11, 9),
    ("Call of Abraham|God calls Abram", "അബ്രാഹാമിന്റെ വിളി", "GEN", 12, 1, 12, 9),
    ("Abraham and Lot separate", "അബ്രാഹാമും ലോത്തും", "GEN", 13, 1, 13, 18),
    ("Melchizedek blesses Abram", "മൽക്കീസേദെക്ക്", "GEN", 14, 17, 14, 24),
    ("God's covenant with Abraham", "അബ്രാഹാമിനോടുള്ള ഉടമ്പടി", "GEN", 15, 1, 15, 21),
    ("Hagar and Ishmael", "ഹാഗാറും യിശ്മായേലും", "GEN", 16, 1, 16, 16),
    ("Sodom and Gomorrah|Lot's wife", "സൊദോമും ഗൊമോറയും|ലോത്തിന്റെ ഭാര്യ", "GEN", 19, 1, 19, 29),
    ("Birth of Isaac", "യിസ്ഹാക്കിന്റെ ജനനം", "GEN", 21, 1, 21, 7),
    ("Abraham offers Isaac|Sacrifice of Isaac", "യിസ്ഹാക്കിനെ യാഗം കഴിക്കുന്നു|അബ്രാഹാമിന്റെ യാഗം", "GEN", 22, 1, 22, 19),
    ("Isaac and Rebekah", "യിസ്ഹാക്കും റിബെക്കയും", "GEN", 24, 1, 24, 67),
    ("Jacob and Esau|Birthright", "യാക്കോബും ഏശാവും|ജ്യേഷ്ഠാവകാശം", "GEN", 25, 19, 25, 34),
    ("Jacob takes Esau's blessing", "യാക്കോബിന്റെ അനുഗ്രഹം", "GEN", 27, 1, 27, 40),
    ("Jacob's ladder|Jacob's dream at Bethel", "യാക്കോബിന്റെ ഗോവണി|യാക്കോബിന്റെ സ്വപ്നം", "GEN", 28, 10, 28, 22),
    ("Jacob, Leah and Rachel", "ലേയയും റാഹേലും", "GEN", 29, 1, 29, 30),
    ("Jacob wrestles with God", "യാക്കോബിന്റെ മല്ലുപിടിത്തം", "GEN", 32, 22, 32, 32),
    ("Joseph's dreams|Coat of many colors", "യോസേഫിന്റെ സ്വപ്നങ്ങൾ|നിലയങ്കി", "GEN", 37, 1, 37, 36),
    ("Joseph and Potiphar's wife", "യോസേഫും പോത്തീഫറിന്റെ ഭാര്യയും", "GEN", 39, 1, 39, 23),
    ("Joseph interprets Pharaoh's dreams", "ഫറവോന്റെ സ്വപ്നം", "GEN", 41, 1, 41, 57),
    ("Joseph reveals himself to his brothers", "യോസേഫ് സഹോദരന്മാർക്ക് തന്നെത്തന്നെ വെളിപ്പെടുത്തുന്നു", "GEN", 45, 1, 45, 28),
    ("Birth of Moses|Baby in the basket", "മോശെയുടെ ജനനം", "EXO", 2, 1, 2, 10),
    ("Burning bush|Call of Moses", "എരിയുന്ന മുൾപ്പടർപ്പ്|മോശെയുടെ വിളി", "EXO", 3, 1, 4, 17),
    ("Ten plagues of Egypt", "പത്ത് ബാധകൾ|മിസ്രയീമിലെ ബാധകൾ", "EXO", 7, 14, 12, 36),
    ("The Passover", "പെസഹ", "EXO", 12, 1, 12, 30),
    ("Crossing the Red Sea", "ചെങ്കടൽ കടക്കുന്നു", "EXO", 14, 1, 14, 31),
    ("Song of Moses", "മോശെയുടെ പാട്ട്", "EXO", 15, 1, 15, 21),
    ("Manna and quail", "മന്നയും കാടപ്പക്ഷിയും", "EXO", 16, 1, 16, 36),
    ("Water from the rock", "പാറയിൽ നിന്ന് വെള്ളം", "EXO", 17, 1, 17, 7),
    ("Ten commandments", "പത്ത് കല്പനകൾ", "EXO", 20, 1, 20, 17),
    ("The golden calf", "പൊൻകാളക്കുട്ടി", "EXO", 32, 1, 32, 35),
    ("Day of Atonement|Scapegoat", "പാപപരിഹാര ദിവസം", "LEV", 16, 1, 16, 34),
    ("Aaronic blessing|Priestly blessing", "അഹരോന്യ ആശീർവാദം", "NUM", 6, 22, 6, 27),
    ("The twelve spies", "പന്ത്രണ്ട് ഒറ്റുകാർ", "NUM", 13, 1, 14, 38),
    ("Aaron's rod buds", "അഹരോന്റെ വടി തളിർക്കുന്നു", "NUM", 17, 1, 17, 11),
    ("The bronze serpent", "താമ്രസർപ്പം", "NUM", 21, 4, 21, 9),
    ("Balaam's donkey", "ബിലെയാമിന്റെ കഴുത", "NUM", 22, 21, 22, 35),
    ("Shema|Love the Lord your God", "യിസ്രായേലേ കേൾക്ക", "DEU", 6, 4, 6, 9),
    ("Blessings for obedience", "അനുസരണത്തിന്റെ അനുഗ്രഹങ്ങൾ", "DEU", 28, 1, 28, 14),
    ("Death of Moses", "മോശെയുടെ മരണം", "DEU", 34, 1, 34, 12),
    ("Be strong and courageous|God charges Joshua", "ഉറപ്പും ധൈര്യവുമുള്ളവനായിരിക്ക", "JOS", 1, 1, 1, 9),
    ("Rahab and the spies", "രാഹാബ്", "JOS", 2, 1, 2, 24),
    ("Crossing the Jordan", "യോർദ്ദാൻ കടക്കുന്നു", "JOS", 3, 1, 4, 24),
    ("Fall of Jericho|Walls of Jericho", "യെരീഹോ മതിൽ", "JOS", 6, 1, 6, 27),
    ("Achan's sin", "ആഖാന്റെ പാപം", "JOS", 7, 1, 7, 26),
    ("Sun stands still", "സൂര്യൻ നിശ്ചലമായി", "JOS", 10, 1, 10, 15),
    ("As for me and my house", "ഞാനും എന്റെ കുടുംബവും", "JOS", 24, 14, 24, 28),
    ("Deborah and Barak", "ദെബോറയും ബാരാക്കും", "JDG", 4, 1, 5, 31),
    ("Gideon and the fleece", "ഗിദെയോനും ആട്ടിൻതോലും", "JDG", 6, 11, 6, 40),
    ("Gideon's three hundred", "ഗിദെയോന്റെ മുന്നൂറു പേർ", "JDG", 7, 1, 7, 25),
    ("Jephthah's vow", "യിഫ്താഹിന്റെ നേർച്ച", "JDG", 11, 29, 11, 40),
    ("Birth of Samson", "ശിംശോന്റെ ജനനം", "JDG", 13, 1, 13, 25),
    ("Samson and Delilah", "ശിംശോനും ദെലീലയും", "JDG", 16, 4, 16, 31),
    ("Ruth and Naomi", "രൂത്തും നൊവൊമിയും", "RUT", 1, 1, 1, 22),
    ("Ruth and Boaz", "രൂത്തും ബോവസും", "RUT", 2, 1, 4, 17),
    ("Hannah's prayer|Birth of Samuel", "ഹന്നയുടെ പ്രാർത്ഥന|ശമൂവേലിന്റെ ജനനം", "1SA", 1, 1, 1, 28),
    ("God calls Samuel", "ശമൂവേലിന്റെ വിളി", "1SA", 3, 1, 3, 21),
    ("Saul anointed king", "ശൗൽ രാജാവാകുന്നു", "1SA", 9, 1, 10, 27),
    ("David anointed", "ദാവീദിന്റെ അഭിഷേകം", "1SA", 16, 1, 16, 13),
    ("David and Goliath", "ദാവീദും ഗൊല്യാത്തും", "1SA", 17, 1, 17, 58),
    ("David and Jonathan", "ദാവീദും യോനാഥാനും", "1SA", 18, 1, 20, 42),
    ("David spares Saul", "ദാവീദ് ശൗലിനെ വെറുതെ വിടുന്നു", "1SA", 24, 1, 24, 22),
    ("David and Abigail", "ദാവീദും അബീഗയിലും", "1SA", 25, 1, 25, 42),
    ("David dances before the ark", "ദാവീദിന്റെ നൃത്തം", "2SA", 6, 12, 6, 23),
    ("David and Mephibosheth", "മെഫീബോശെത്ത്", "2SA", 9, 1, 9, 13),
    ("David and Bathsheba", "ദാവീദും ബത്ത്ശേബയും", "2SA", 11, 1, 11, 27),
    ("Nathan rebukes David", "നാഥാൻ പ്രവാചകൻ", "2SA", 12, 1, 12, 23),
    ("Absalom's rebellion", "അബ്ശാലോം", "2SA", 15, 1, 18, 33),
    ("Solomon asks for wisdom", "ശലോമോൻ ജ്ഞാനം ചോദിക്കുന്നു", "1KI", 3, 1, 3, 15),
    ("Solomon's judgment|Two mothers and a baby", "ശലോമോന്റെ ന്യായവിധി", "1KI", 3, 16, 3, 28),
    ("Solomon dedicates the temple", "ദേവാലയ പ്രതിഷ്ഠ", "1KI", 8, 1, 8, 66),
    ("Queen of Sheba", "ശെബാരാജ്ഞി", "1KI", 10, 1, 10, 13),
    ("Elijah fed by ravens", "ഏലിയാവും കാക്കകളും", "1KI", 17, 1, 17, 7),
    ("Elijah and the widow of Zarephath", "സാരെഫാത്തിലെ വിധവ", "1KI", 17, 8, 17, 24),
    ("Elijah and the prophets of Baal|Mount Carmel", "ഏലിയാവും ബാലിന്റെ പ്രവാചകന്മാരും|കർമ്മേൽ പർവ്വതം", "1KI", 18, 17, 18, 40),
    ("A still small voice|Elijah on Mount Horeb", "മൃദുസ്വരം", "1KI", 19, 1, 19, 18),
    ("Naboth's vineyard", "നാബോത്തിന്റെ മുന്തിരിത്തോട്ടം", "1KI", 21, 1, 21, 29),
    ("Elijah taken up|Chariot of fire", "ഏലിയാവ് എടുക്കപ്പെടുന്നു|അഗ്നിരഥം", "2KI", 2, 1, 2, 18),
    ("The widow's oil", "വിധവയുടെ എണ്ണ", "2KI", 4, 1, 4, 7),
    ("Elisha and the Shunammite's son", "ശൂനേംകാരി", "2KI", 4, 8, 4, 37),
    ("Naaman healed", "നയമാൻ", "2KI", 5, 1, 5, 19),
    ("Chariots of fire around Elisha", "എലീശയും അഗ്നിരഥങ്ങളും", "2KI", 6, 8, 6, 23),
    ("Hezekiah's illness and prayer", "ഹിസ്കീയാവിന്റെ പ്രാർത്ഥന", "2KI", 20, 1, 20, 11),
    ("Prayer of Jabez", "യബ്ബേസിന്റെ പ്രാർത്ഥന", "1CH", 4, 9, 4, 10),
    ("If my people humble themselves", "എന്റെ ജനം തങ്ങളെത്തന്നേ താഴ്ത്തി", "2CH", 7, 11, 7, 22),
    ("Jehoshaphat's victory", "യെഹോശാഫാത്ത്", "2CH", 20, 1, 20, 30),
    ("Rebuilding the temple", "ദേവാലയം പുനർനിർമ്മാണം", "EZR", 3, 1, 3, 13),
    ("Nehemiah rebuilds the wall", "നെഹെമ്യാവ് മതിൽ പണിയുന്നു", "NEH", 2, 1, 6, 19),
    ("Joy of the Lord is your strength", "യഹോവയിലെ സന്തോഷം", "NEH", 8, 1, 8, 12),
    ("Esther saves her people|Queen Esther", "എസ്ഥേർ രാജ്ഞി", "EST", 4, 1, 7, 10),
    ("Job's suffering", "ഇയ്യോബിന്റെ കഷ്ടത", "JOB", 1, 1, 2, 13),
    ("God answers Job", "ദൈവം ഇയ്യോബിനോട് ഉത്തരം പറയുന്നു", "JOB", 38, 1, 42, 6),
    ("The Lord is my shepherd", "യഹോവ എന്റെ ഇടയൻ", "PSA", 23, 1, 23, 6),
    ("Psalm of repentance|Create in me a clean heart", "അനുതാപ സങ്കീർത്തനം", "PSA", 51, 1, 51, 19),
    ("Psalm of protection|Shelter of the Most High", "സംരക്ഷണ സങ്കീർത്തനം|അത്യുന്നതന്റെ മറവിൽ", "PSA", 91, 1, 91, 16),
    ("Trust in the Lord with all your heart", "പൂർണ്ണഹൃദയത്തോടെ യഹോവയിൽ ആശ്രയിക്ക", "PRO", 3, 1, 3, 12),
    ("Virtuous woman|Wife of noble character", "സാമർത്ഥ്യമുള്ള ഭാര്യ", "PRO", 31, 10, 31, 31),
    ("A time for everything", "എല്ലാറ്റിനും ഒരു സമയമുണ്ട്", "ECC", 3, 1, 3, 15),
    ("Isaiah's call|Here am I send me", "യെശയ്യാവിന്റെ വിളി", "ISA", 6, 1, 6, 13),
    ("Unto us a child is born", "നമുക്ക് ഒരു ശിശു ജനിച്ചിരിക്കുന്നു", "ISA", 9, 1, 9, 7),
    ("Those who wait on the Lord|Wings like eagles", "കഴുകന്മാരെപ്പോലെ ചിറകടിച്ചു", "ISA", 40, 27, 40, 31),
    ("Suffering servant", "കഷ്ടമനുഭവിക്കുന്ന ദാസൻ", "ISA", 52, 13, 53, 12),
    ("The potter and the clay", "കുശവനും കളിമണ്ണും", "JER", 18, 1, 18, 17),
    ("Plans to prosper you", "നിങ്ങളെക്കുറിച്ചുള്ള നിരൂപണങ്ങൾ", "JER", 29, 10, 29, 14),
    ("Valley of dry bones", "ഉണങ്ങിയ അസ്ഥികളുടെ താഴ്‌വര", "EZK", 37, 1, 37, 14),
    ("Daniel refuses the king's food", "ദാനീയേലും രാജഭോജനവും", "DAN", 1, 1, 1, 21),
    ("Fiery furnace|Shadrach Meshach and Abednego", "തീച്ചൂള|ശദ്രക് മേശക് അബേദ്നെഗോ", "DAN", 3, 1, 3, 30),
    ("Writing on the wall", "ചുവരിലെ കൈയെഴുത്ത്", "DAN", 5, 1, 5, 31),
    ("Daniel in the lions' den", "ദാനീയേൽ സിംഹക്കുഴിയിൽ", "DAN", 6, 1, 6, 28),
    ("Hosea and Gomer", "ഹോശേയയും ഗോമറും", "HOS", 1, 1, 3, 5),
    ("I will pour out my Spirit", "ഞാൻ എന്റെ ആത്മാവിനെ പകരും", "JOL", 2, 28, 2, 32),
    ("Jonah and the whale|Jonah and the big fish", "യോനായും മത്സ്യവും", "JON", 1, 1, 2, 10),
    ("Jonah preaches to Nineveh", "നീനെവേ", "JON", 3, 1, 4, 11),
    ("Bring the tithes", "ദശാംശം", "MAL", 3, 6, 3, 12),
    ("Birth of John the Baptist foretold|Zechariah and Elizabeth", "സെഖര്യാവും എലീശബെത്തും", "LUK", 1, 5, 1, 25),
    ("Angel appears to Mary|Annunciation", "മറിയയ്ക്ക് ദൂതൻ പ്രത്യക്ഷനാകുന്നു", "LUK", 1, 26, 1, 38),
    ("Mary's song|Magnificat", "മറിയയുടെ പാട്ട്", "LUK", 1, 46, 1, 56),
    ("Birth of Jesus|Christmas story|Nativity", "യേശുവിന്റെ ജനനം|ക്രിസ്തുമസ്", "LUK", 2, 1, 2, 20),
    ("Wise men|Magi and the star", "വിദ്വാന്മാർ|ജ്ഞാനികളും നക്ഷത്രവും", "MAT", 2, 1, 2, 12),
    ("Flight to Egypt", "മിസ്രയീമിലേക്കുള്ള ഓടിപ്പോക്ക്", "MAT", 2, 13, 2, 23),
    ("Boy Jesus in the temple", "ബാലനായ യേശു ദേവാലയത്തിൽ", "LUK", 2, 41, 2, 52),
    ("Baptism of Jesus", "യേശുവിന്റെ സ്നാനം", "MAT", 3, 13, 3, 17),
    ("Temptation of Jesus", "യേശുവിന്റെ പരീക്ഷ", "MAT", 4, 1, 4, 11),
    ("Wedding at Cana|Water into wine", "കാനാവിലെ കല്യാണം|വെള്ളം വീഞ്ഞാക്കുന്നു", "JHN", 2, 1, 2, 11),
    ("Jesus cleanses the temple", "ദേവാലയ ശുദ്ധീകരണം", "JHN", 2, 13, 2, 25),
    ("Nicodemus|Born again", "നിക്കോദേമൊസ്|വീണ്ടും ജനനം", "JHN", 3, 1, 3, 21),
    ("Samaritan woman at the well", "ശമര്യ സ്ത്രീ", "JHN", 4, 1, 4, 42),
    ("Healing at the pool of Bethesda", "ബേഥെസ്ദാ കുളം", "JHN", 5, 1, 5, 18),
    ("Call of the first disciples|Fishers of men", "മനുഷ്യരെ പിടിക്കുന്നവർ|ആദ്യ ശിഷ്യന്മാർ", "MAT", 4, 18, 4, 22),
    ("Miraculous catch of fish", "അത്ഭുതകരമായ മീൻപിടിത്തം", "LUK", 5, 1, 5, 11),
    ("Sermon on the Mount", "ഗിരിപ്രഭാഷണം", "MAT", 5, 1, 7, 29),
    ("Beatitudes|Blessed are the poor in spirit", "ഭാഗ്യവചനങ്ങൾ", "MAT", 5, 1, 5, 12),
    ("Salt and light", "ഉപ്പും വെളിച്ചവും", "MAT", 5, 13, 5, 16),
    ("Lord's Prayer|Our Father", "കർത്താവിന്റെ പ്രാർത്ഥന|സ്വർഗ്ഗസ്ഥനായ ഞങ്ങളുടെ പിതാവേ", "MAT", 6, 5, 6, 15),
    ("Do not worry|Lilies of the field", "വിചാരപ്പെടരുത്|വയലിലെ താമര", "MAT", 6, 25, 6, 34),
    ("Wise and foolish builders|House on the rock", "പാറമേൽ വീടു പണിത മനുഷ്യൻ", "MAT", 7, 24, 7, 27),
    ("Centurion's servant", "ശതാധിപന്റെ ദാസൻ", "MAT", 8, 5, 8, 13),
    ("Paralytic lowered through the roof", "പക്ഷവാതക്കാരൻ", "MRK", 2, 1, 2, 12),
    ("Parable of the sower", "വിതക്കാരന്റെ ഉപമ", "MAT", 13, 1, 13, 23),
    ("Parable of the weeds|Wheat and tares", "കളകളുടെ ഉപമ", "MAT", 13, 24, 13, 30),
    ("Mustard seed", "കടുകുമണി", "MAT", 13, 31, 13, 32),
    ("Hidden treasure and the pearl", "ഒളിച്ചുവെച്ച നിധി|വിലയേറിയ മുത്ത്", "MAT", 13, 44, 13, 46),
    ("Jesus calms the storm", "യേശു കൊടുങ്കാറ്റ് ശമിപ്പിക്കുന്നു", "MRK", 4, 35, 4, 41),
    ("Legion|Demons into the pigs", "ലെഗ്യോൻ", "MRK", 5, 1, 5, 20),
    ("Jairus's daughter", "യായീറൊസിന്റെ മകൾ", "MRK", 5, 21, 5, 43),
    ("Woman with the issue of blood", "രക്തസ്രവമുള്ള സ്ത്രീ", "MRK", 5, 25, 5, 34),
    ("Death of John the Baptist", "യോഹന്നാൻ സ്നാപകന്റെ മരണം", "MRK", 6, 14, 6, 29),
    ("Feeding the five thousand|Five loaves and two fish", "അയ്യായിരം പേരെ പോഷിപ്പിക്കുന്നു|അഞ്ചപ്പവും രണ്ടു മീനും", "JHN", 6, 1, 6, 15),
    ("Jesus walks on water|Peter walks on water", "യേശു വെള്ളത്തിന്മേൽ നടക്കുന്നു", "MAT", 14, 22, 14, 33),
    ("Bread of life", "ജീവന്റെ അപ്പം", "JHN", 6, 25, 6, 59),
    ("Canaanite woman's faith", "കനാന്യസ്ത്രീ", "MAT", 15, 21, 15, 28),
    ("Peter's confession|You are the Christ", "പത്രൊസിന്റെ സ്വീകാരം", "MAT", 16, 13, 16, 20),
    ("Transfiguration", "രൂപാന്തരം", "MAT", 17, 1, 17, 13),
    ("Unforgiving servant|Forgive seventy times seven", "ക്ഷമിക്കാത്ത ദാസൻ", "MAT", 18, 21, 18, 35),
    ("Woman caught in adultery", "വ്യഭിചാരത്തിൽ പിടിക്കപ്പെട്ട സ്ത്രീ", "JHN", 8, 1, 8, 11),
    ("Man born blind", "പിറവിക്കുരുടൻ", "JHN", 9, 1, 9, 41),
    ("Good shepherd", "നല്ല ഇടയൻ", "JHN", 10, 1, 10, 18),
    ("Good Samaritan", "നല്ല ശമര്യക്കാരൻ", "LUK", 10, 25, 10, 37),
    ("Mary and Martha", "മറിയയും മാർത്തയും", "LUK", 10, 38, 10, 42),
    ("Rich fool", "ഭോഷനായ ധനവാൻ", "LUK", 12, 13, 12, 21),
    ("Barren fig tree", "കായ്ക്കാത്ത അത്തിവൃക്ഷം", "LUK", 13, 6, 13, 9),
    ("Great banquet", "വലിയ അത്താഴം", "LUK", 14, 15, 14, 24),
    ("Lost sheep", "കാണാതെപോയ ആട്", "LUK", 15, 1, 15, 7),
    ("Lost coin", "കാണാതെപോയ ദ്രഹ്മ", "LUK", 15, 8, 15, 10),
    ("Prodigal son|Lost son", "മുടിയനായ പുത്രൻ|ധൂർത്തപുത്രൻ", "LUK", 15, 11, 15, 32),
    ("Rich man and Lazarus", "ധനവാനും ലാസറും", "LUK", 16, 19, 16, 31),
    ("Ten lepers", "പത്ത് കുഷ്ഠരോഗികൾ", "LUK", 17, 11, 17, 19),
    ("Persistent widow", "അന്യായമുള്ള ന്യായാധിപനും വിധവയും", "LUK", 18, 1, 18, 8),
    ("Pharisee and tax collector", "പരീശനും ചുങ്കക്കാരനും", "LUK", 18, 9, 18, 14),
    ("Jesus and the children|Let the children come", "യേശുവും ശിശുക്കളും", "MRK", 10, 13, 10, 16),
    ("Rich young ruler", "ധനികനായ യുവാവ്", "MRK", 10, 17, 10, 31),
    ("Workers in the vineyard", "മുന്തിരിത്തോട്ടത്തിലെ വേലക്കാർ", "MAT", 20, 1, 20, 16),
    ("Blind Bartimaeus", "ബർത്തിമായി", "MRK", 10, 46, 10, 52),
    ("Zacchaeus", "സക്കായി", "LUK", 19, 1, 19, 10),
    ("Parable of the talents", "താലന്തുകളുടെ ഉപമ", "MAT", 25, 14, 25, 30),
    ("Raising of Lazarus", "ലാസറിനെ ഉയിർപ്പിക്കുന്നു", "JHN", 11, 1, 11, 44),
    ("Mary anoints Jesus", "യേശുവിനെ തൈലം പൂശുന്നു", "JHN", 12, 1, 12, 8),
    ("Triumphal entry|Palm Sunday", "ഓശാന|യെരൂശലേം പ്രവേശനം", "MAT", 21, 1, 21, 11),
    ("Greatest commandment", "ഏറ്റവും വലിയ കല്പന", "MAT", 22, 34, 22, 40),
    ("Widow's offering|Widow's mite", "വിധവയുടെ കാണിക്ക", "MRK", 12, 41, 12, 44),
    ("Ten virgins", "പത്ത് കന്യകമാർ", "MAT", 25, 1, 25, 13),
    ("Sheep and goats", "ചെമ്മരിയാടുകളും കോലാടുകളും", "MAT", 25, 31, 25, 46),
    ("Washing the disciples' feet", "ശിഷ്യന്മാരുടെ കാൽ കഴുകുന്നു", "JHN", 13, 1, 13, 17),
    ("Last Supper|Lord's Supper", "അന്ത്യ അത്താഴം|തിരുവത്താഴം", "LUK", 22, 7, 22, 23),
    ("The way the truth and the life", "വഴിയും സത്യവും ജീവനും", "JHN", 14, 1, 14, 14),
    ("The true vine", "സാക്ഷാൽ മുന്തിരിവള്ളി", "JHN", 15, 1, 15, 17),
    ("Gethsemane", "ഗെത്ത്ശെമന", "MAT", 26, 36, 26, 46),
    ("Arrest of Jesus|Judas betrays Jesus", "യേശുവിനെ പിടിക്കുന്നു|യൂദാ ഒറ്റിക്കൊടുക്കുന്നു", "MAT", 26, 47, 26, 56),
    ("Peter denies Jesus", "പത്രൊസ് തള്ളിപ്പറയുന്നു", "LUK", 22, 54, 22, 62),
    ("Trial before Pilate", "പീലാത്തൊസിന്റെ മുമ്പിൽ", "JHN", 18, 28, 19, 16),
    ("Crucifixion|Death of Jesus|Good Friday", "ക്രൂശീകരണം|ദുഃഖവെള്ളി", "LUK", 23, 26, 23, 49),
    ("Burial of Jesus", "യേശുവിന്റെ ശവസംസ്കാരം", "JHN", 19, 38, 19, 42),
    ("Resurrection|Empty tomb|Easter", "പുനരുത്ഥാനം|ഉയിർപ്പ്|ഈസ്റ്റർ", "LUK", 24, 1, 24, 12),
    ("Road to Emmaus", "എമ്മവുസ്", "LUK", 24, 13, 24, 35),
    ("Doubting Thomas", "സംശയിക്കുന്ന തോമാസ്", "JHN", 20, 24, 20, 29),
    ("Feed my sheep|Jesus restores Peter", "എന്റെ ആടുകളെ മേയ്ക്ക", "JHN", 21, 15, 21, 19),
    ("Great Commission", "മഹാനിയോഗം", "MAT", 28, 16, 28, 20),
    ("Ascension", "സ്വർഗ്ഗാരോഹണം", "ACT", 1, 6, 1, 11),
    ("Day of Pentecost|Coming of the Holy Spirit", "പെന്തെക്കൊസ്ത്|പരിശുദ്ധാത്മാവിന്റെ വരവ്", "ACT", 2, 1, 2, 41),
    ("Early church fellowship", "ആദിമ സഭ", "ACT", 2, 42, 2, 47),
    ("Lame man healed at the gate", "മുടന്തനെ സൗഖ്യമാക്കുന്നു", "ACT", 3, 1, 3, 10),
    ("Ananias and Sapphira", "അനന്യാസും സഫീറയും", "ACT", 5, 1, 5, 11),
    ("Stoning of Stephen", "സ്തെഫാനൊസ്", "ACT", 6, 8, 7, 60),
    ("Philip and the Ethiopian", "ഫിലിപ്പൊസും ഷണ്ഡനും", "ACT", 8, 26, 8, 40),
    ("Conversion of Saul|Road to Damascus", "ശൗലിന്റെ മാനസാന്തരം|ദമസ്കൊസ് വഴി", "ACT", 9, 1, 9, 19),
    ("Dorcas raised|Tabitha", "തബീഥാ|ദോർക്കാസ്", "ACT", 9, 36, 9, 43),
    ("Peter and Cornelius", "കൊർന്നേല്യൊസ്", "ACT", 10, 1, 10, 48),
    ("Peter freed from prison", "പത്രൊസ് കാരാഗൃഹത്തിൽ നിന്ന്", "ACT", 12, 1, 12, 19),
    ("Paul and Silas in prison|Philippian jailer", "പൗലൊസും ശീലാസും|കാരാഗൃഹപ്രമാണി", "ACT", 16, 16, 16, 40),
    ("Paul in Athens", "പൗലൊസ് അഥേനയിൽ", "ACT", 17, 16, 17, 34),
    ("Paul's shipwreck", "കപ്പൽച്ചേതം", "ACT", 27, 1, 28, 10),
    ("Nothing can separate us from God's love", "ദൈവസ്നേഹത്തിൽ നിന്ന് വേർപിരിക്ക", "ROM", 8, 31, 8, 39),
    ("Living sacrifice", "ജീവനുള്ള യാഗം", "ROM", 12, 1, 12, 8),
    ("Love chapter|Love is patient", "സ്നേഹത്തിന്റെ അദ്ധ്യായം|സ്നേഹം ദീർഘമായി ക്ഷമിക്കുന്നു", "1CO", 13, 1, 13, 13),
    ("Body of Christ|Many members one body", "ക്രിസ്തുവിന്റെ ശരീരം", "1CO", 12, 12, 12, 31),
    ("Spiritual gifts", "ആത്മവരങ്ങൾ", "1CO", 12, 1, 12, 11),
    ("Communion instructions", "തിരുവത്താഴ ഉപദേശം", "1CO", 11, 23, 11, 34),
    ("Cheerful giver", "സന്തോഷത്തോടെ കൊടുക്കുന്നവൻ", "2CO", 9, 6, 9, 15),
    ("Fruit of the Spirit", "ആത്മാവിന്റെ ഫലം", "GAL", 5, 16, 5, 26),
    ("Armor of God", "ദൈവത്തിന്റെ സർവ്വായുധവർഗ്ഗം", "EPH", 6, 10, 6, 20),
    ("Humility of Christ", "ക്രിസ്തുവിന്റെ താഴ്മ", "PHP", 2, 1, 2, 11),
    ("Rejoice in the Lord|Do not be anxious", "കർത്താവിൽ സന്തോഷിപ്പിൻ", "PHP", 4, 4, 4, 9),
    ("Second coming|Caught up in the clouds", "കർത്താവിന്റെ രണ്ടാം വരവ്", "1TH", 4, 13, 4, 18),
    ("Faith chapter|Heroes of faith", "വിശ്വാസവീരന്മാർ|വിശ്വാസത്തിന്റെ അദ്ധ്യായം", "HEB", 11, 1, 11, 40),
    ("Taming the tongue", "നാവിനെ അടക്കുക", "JAS", 3, 1, 3, 12),
    ("Letters to the seven churches", "ഏഴു സഭകൾക്കുള്ള ലേഖനങ്ങൾ", "REV", 2, 1, 3, 22),
    ("New heaven and new earth", "പുതിയ ആകാശവും പുതിയ ഭൂമിയും", "REV", 21, 1, 21, 8),
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Story {
    pub title: &'static str,
    pub title_ml: &'static str,
    /// USFM book id, e.g. `1SA`.
    pub book: &'static str,
    pub chapter: i64,
    pub verse: i64,
    pub last_chapter: i64,
    pub last_verse: i64,
}

impl Story {
    /// "15:11-32", or "6:9 – 9:17" when it runs over chapters.
    pub fn range(&self) -> String {
        let (c, v, last_c, last_v) = (self.chapter, self.verse, self.last_chapter, self.last_verse);
        if c != last_c {
            format!("{c}:{v} – {last_c}:{last_v}")
        } else if v != last_v {
            format!("{c}:{v}-{last_v}")
        } else {
            format!("{c}:{v}")
        }
    }
}

/// Verses in the chapter a story over several chapters starts in (English versification).
/// An online version is asked for one chapter at a time, so the first one needs an end.
pub fn first_chapter_verses(book: &str, chapter: i64) -> Option<i64> {
    Some(match (book, chapter) {
        ("GEN", 1) => 31,
        ("GEN", 6) => 22,
        ("EXO", 3) => 22,
        ("EXO", 7) => 25,
        ("NUM", 13) => 33,
        ("JOS", 3) => 17,
        ("JDG", 4) => 24,
        ("RUT", 2) => 23,
        ("1SA", 9) => 27,
        ("1SA", 18) => 30,
        ("2SA", 15) => 37,
        ("NEH", 2) => 20,
        ("EST", 4) => 17,
        ("JOB", 1) => 22,
        ("JOB", 38) => 41,
        ("ISA", 52) => 15,
        ("HOS", 1) => 11,
        ("JON", 1) => 17,
        ("JON", 3) => 10,
        ("MAT", 5) => 48,
        ("JHN", 18) => 40,
        ("ACT", 6) => 15,
        ("ACT", 27) => 44,
        ("REV", 2) => 29,
        _ => return None,
    })
}

/// Words that do not tell one story from another.
const SKIPPED: [&str; 10] = [
    "and", "the", "of", "a", "an", "in", "story", "parable", "&", "on",
];

/// The words of a name or of what was typed, without Malayalam "and", possessive or
/// vowel-killer endings (ദാവീദും, ദാവീദിന്റെ).
fn story_words(text: &str) -> Vec<String> {
    split_words(&fold(text))
        .filter(|w| !SKIPPED.contains(w))
        .map(|w| {
            // A possessive goes first, as long as a word is left (എന്റെ, "my", stays whole).
            let w = ["വിന്റെ", "ിന്റെ", "ന്റെ", "യുടെ"]
                .iter()
                .find_map(|end| w.strip_suffix(end))
                .filter(|stem| stem.chars().count() >= 2)
                .unwrap_or(w);
            ["ും", "ു്", "്", "ു"]
                .iter()
                .find_map(|end| w.strip_suffix(end))
                .unwrap_or(w)
                .to_owned()
        })
        .collect()
}

struct Name {
    story: usize,
    words: Vec<String>,
    /// A Malayalam name spelled in English letters.
    latin: Vec<String>,
}

fn names() -> &'static [Name] {
    static NAMES: OnceLock<Vec<Name>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names = Vec::new();
        for (story, entry) in STORIES.iter().enumerate() {
            for name in entry.0.split('|') {
                names.push(Name {
                    story,
                    words: story_words(name),
                    latin: Vec::new(),
                });
            }
            for name in entry.1.split('|') {
                names.push(Name {
                    story,
                    words: story_words(name),
                    latin: search_key(name)
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect(),
                });
            }
        }
        names
    })
}

fn starts_all(typed: &[String], name: &[String]) -> bool {
    !typed.is_empty()
        && typed
            .iter()
            .all(|t| name.iter().any(|w| w.starts_with(t.as_str())))
}

/// The stories with a name that has every word typed (each may be unfinished), closest
/// names first.
pub fn find_stories(query: &str, limit: usize) -> Vec<Story> {
    let typed = story_words(query);
    if typed.iter().map(|w| w.chars().count()).sum::<usize>() < 3 {
        return Vec::new();
    }
    let typed_latin: Vec<String> = if query.is_ascii() {
        typed.iter().map(|w| search_key(w)).collect()
    } else {
        Vec::new()
    };
    // (only by transliteration, words of the name that were not typed, story)
    let mut found: Vec<(bool, usize, usize)> = names()
        .iter()
        .filter_map(|name| {
            let exact = starts_all(&typed, &name.words);
            (exact || starts_all(&typed_latin, &name.latin)).then(|| {
                let untyped = name.words.len().saturating_sub(typed.len());
                (!exact, untyped, name.story)
            })
        })
        .collect();
    found.sort_unstable();
    let mut seen = std::collections::HashSet::new();
    found
        .into_iter()
        .filter(|&(_, _, story)| seen.insert(story))
        .take(limit)
        .map(|(_, _, story)| {
            let (en, ml, book, chapter, verse, last_chapter, last_verse) = STORIES[story];
            let first = |all: &'static str| all.split('|').next().unwrap_or(all);
            Story {
                title: first(en),
                title_ml: first(ml),
                book,
                chapter,
                verse,
                last_chapter,
                last_verse,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(q: &str) -> Vec<&'static str> {
        find_stories(q, 8).iter().map(|s| s.title).collect()
    }

    #[test]
    fn stories_are_found_by_name_in_english_and_malayalam() {
        for q in [
            "david & goliath",
            "David and Goliath",
            "goliath",
            "davi golia",
            "ദാവീദും ഗൊല്യാത്തും",
            "ദാവീദ് ഗൊല്യാത്ത്",
        ] {
            assert_eq!(titles(q).first(), Some(&"David and Goliath"), "{q}");
        }
        assert_eq!(titles("prodigal son"), ["Prodigal son"]);
        assert_eq!(titles("lost son"), ["Prodigal son"]);
        assert_eq!(titles("parable of the sower"), ["Parable of the sower"]);
        assert_eq!(titles("noah's ark"), ["Noah's ark"]);
        assert_eq!(titles("മുടിയനായ പുത്രൻ"), ["Prodigal son"]);
        assert_eq!(titles("ധൂർത്തപുത്രന്\u{200d}"), ["Prodigal son"]);
    }

    #[test]
    fn malayalam_names_can_be_typed_in_english_letters() {
        assert_eq!(titles("golyath").first(), Some(&"David and Goliath"));
    }

    #[test]
    fn short_or_unrelated_words_find_nothing() {
        for q in ["", "of the", "da", "shepherd boy giant"] {
            assert!(titles(q).is_empty(), "{q}");
        }
    }

    #[test]
    fn every_story_over_chapters_knows_where_its_first_chapter_ends() {
        for &(names, _, book, chapter, verse, last_chapter, _) in STORIES {
            if chapter != last_chapter {
                let end = first_chapter_verses(book, chapter);
                assert!(end.is_some_and(|end| end >= verse), "{names}");
            }
        }
    }

    #[test]
    fn a_story_carries_its_reference() {
        let story = find_stories("prodigal son", 1)[0];
        assert_eq!((story.book, story.chapter, story.verse), ("LUK", 15, 11));
        assert_eq!((story.last_chapter, story.last_verse), (15, 32));
        assert_eq!(story.title_ml, "മുടിയനായ പുത്രൻ");
        assert_eq!(story.range(), "15:11-32");
        assert_eq!(find_stories("noah's ark", 1)[0].range(), "6:9 – 9:17");
    }

    #[test]
    fn every_entry_is_a_forward_range_with_names_in_both_languages() {
        for (en, ml, book, c1, v1, c2, v2) in STORIES {
            assert!(!en.is_empty() && !ml.is_empty() && book.len() == 3, "{en}");
            assert!((c1, v1) <= (c2, v2), "{en}");
        }
    }
}
