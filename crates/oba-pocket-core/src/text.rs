//! Text for displays that can't draw every character: a character LCD's
//! ROM is ASCII, and the e-ink board's bitmap fonts are Latin-1. [`fold`]
//! turns what a feed sends into what the display has, so a stop name with
//! an en dash or a curly quote, or a Polish or Czech one, still reads
//! right instead of losing characters.

use alloc::format;
use alloc::string::String;

/// The characters a display can draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charset {
    /// Printable ASCII: an HD44780 character LCD.
    Ascii,
    /// Printable Latin-1 (ISO 8859-1): the board's U8g2 `_tf` fonts.
    Latin1,
}

/// `s` in `charset`: typographic punctuation becomes ASCII (`–` to `-`,
/// `“` to `"`, `…` to `...`), accented letters lose their accents where
/// the charset lacks them, invisible characters go, and anything else
/// becomes `?`.
pub fn fold(s: &str, charset: Charset) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if is_combining_mark(c) {
            continue;
        }
        // A decomposed Latin-1 letter can be recomposed for the Latin-1 font.
        if charset == Charset::Latin1
            && let Some(&mark) = chars.peek()
            && is_combining_mark(mark)
            && let Some(composed) = compose_latin1(c, mark)
        {
            out.push(composed);
            chars.next();
            continue;
        }
        match c {
            ' '..='~' => out.push(c),
            // Combining accents (a decomposed `é`), soft hyphens, bidi
            // controls, and zero-width characters.
            '\u{0300}'..='\u{036F}'
            | '\u{00AD}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}' => {}
            // Control characters, and spaces of every width.
            '\0'..='\u{1F}'
            | '\u{7F}'..='\u{A0}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}' => out.push(' '),
            '\u{2010}'..='\u{2015}' | '\u{2212}' => out.push('-'),
            '\u{2018}'..='\u{201B}' | '\u{2032}' => out.push('\''),
            '\u{201C}'..='\u{201F}' | '\u{2033}' => out.push('"'),
            '\u{2026}' => out.push_str("..."),
            '\u{2022}' => out.push('*'),
            '\u{A1}'..='\u{FF}' if charset == Charset::Latin1 => out.push(c),
            '\u{A1}'..='\u{FF}' => out.push_str(latin1_to_ascii(c)),
            '\u{100}'..='\u{17F}' => out.push_str(latin_extended_a(c)),
            _ => out.push('?'),
        }
    }
    out
}

fn is_combining_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}')
}

/// Recomposes the Latin-1 letters that commonly arrive decomposed.
fn compose_latin1(base: char, mark: char) -> Option<char> {
    let composed = match (base, mark) {
        ('A', '\u{0300}') => '\u{C0}',
        ('A', '\u{0301}') => '\u{C1}',
        ('A', '\u{0302}') => '\u{C2}',
        ('A', '\u{0303}') => '\u{C3}',
        ('A', '\u{0308}') => '\u{C4}',
        ('A', '\u{030A}') => '\u{C5}',
        ('C', '\u{0327}') => '\u{C7}',
        ('E', '\u{0300}') => '\u{C8}',
        ('E', '\u{0301}') => '\u{C9}',
        ('E', '\u{0302}') => '\u{CA}',
        ('E', '\u{0308}') => '\u{CB}',
        ('I', '\u{0300}') => '\u{CC}',
        ('I', '\u{0301}') => '\u{CD}',
        ('I', '\u{0302}') => '\u{CE}',
        ('I', '\u{0308}') => '\u{CF}',
        ('N', '\u{0303}') => '\u{D1}',
        ('O', '\u{0300}') => '\u{D2}',
        ('O', '\u{0301}') => '\u{D3}',
        ('O', '\u{0302}') => '\u{D4}',
        ('O', '\u{0303}') => '\u{D5}',
        ('O', '\u{0308}') => '\u{D6}',
        ('U', '\u{0300}') => '\u{D9}',
        ('U', '\u{0301}') => '\u{DA}',
        ('U', '\u{0302}') => '\u{DB}',
        ('U', '\u{0308}') => '\u{DC}',
        ('Y', '\u{0301}') => '\u{DD}',
        ('a', '\u{0300}') => '\u{E0}',
        ('a', '\u{0301}') => '\u{E1}',
        ('a', '\u{0302}') => '\u{E2}',
        ('a', '\u{0303}') => '\u{E3}',
        ('a', '\u{0308}') => '\u{E4}',
        ('a', '\u{030A}') => '\u{E5}',
        ('c', '\u{0327}') => '\u{E7}',
        ('e', '\u{0300}') => '\u{E8}',
        ('e', '\u{0301}') => '\u{E9}',
        ('e', '\u{0302}') => '\u{EA}',
        ('e', '\u{0308}') => '\u{EB}',
        ('i', '\u{0300}') => '\u{EC}',
        ('i', '\u{0301}') => '\u{ED}',
        ('i', '\u{0302}') => '\u{EE}',
        ('i', '\u{0308}') => '\u{EF}',
        ('n', '\u{0303}') => '\u{F1}',
        ('o', '\u{0300}') => '\u{F2}',
        ('o', '\u{0301}') => '\u{F3}',
        ('o', '\u{0302}') => '\u{F4}',
        ('o', '\u{0303}') => '\u{F5}',
        ('o', '\u{0308}') => '\u{F6}',
        ('u', '\u{0300}') => '\u{F9}',
        ('u', '\u{0301}') => '\u{FA}',
        ('u', '\u{0302}') => '\u{FB}',
        ('u', '\u{0308}') => '\u{FC}',
        ('y', '\u{0301}') => '\u{FD}',
        ('y', '\u{0308}') => '\u{FF}',
        _ => return None,
    };
    Some(composed)
}

/// A stop's name in `charset`, or `Stop <id>` when nothing of the name
/// survives (a name in a script the display lacks).
pub fn fold_title(title: &str, stop_id: &str, charset: Charset) -> String {
    let folded = fold(title, charset);
    let has_letter = |s: &str| s.chars().any(char::is_alphabetic);
    let keep = has_letter(&folded)
        || (!has_letter(title) && !folded.trim().is_empty())
        || (title.is_empty() && folded.is_empty());
    if keep {
        folded
    } else {
        format!("Stop {}", fold(stop_id, charset))
    }
}

/// Latin-1's letters and symbols (U+00A1–U+00FF) in ASCII.
fn latin1_to_ascii(c: char) -> &'static str {
    const LETTERS: &[u8; 64] = b"AAAAAA?CEEEEIIIIDNOOOOOxOUUUUY??aaaaaa?ceeeeiiiidnooooo/ouuuuy?y";
    match c {
        '\u{C6}' => "AE",
        '\u{DE}' => "TH",
        '\u{DF}' => "ss",
        '\u{E6}' => "ae",
        '\u{FE}' => "th",
        '\u{AB}' | '\u{BB}' => "\"",
        '\u{B4}' => "'",
        '\u{B7}' => ".",
        '\u{C0}'..='\u{FF}' => ascii_letter(LETTERS[c as usize - 0xC0]),
        _ => "?",
    }
}

/// Latin Extended-A (U+0100–U+017F: Central European, Baltic, Turkish,
/// Maltese letters) in ASCII.
fn latin_extended_a(c: char) -> &'static str {
    const LETTERS: &[u8; 128] = b"AaAaAaCcCcCcCcDdDdEeEeEeEeEeGgGgGgGgHhHhIiIiIiIiIi??JjKkkLlLlLlLlLlNnNnNnnNnOoOoOo??RrRrRrSsSsSsSsTtTtTtUuUuUuUuUuUuWwYyYZzZzZzs";
    match c {
        '\u{132}' => "IJ",
        '\u{133}' => "ij",
        '\u{152}' => "OE",
        '\u{153}' => "oe",
        _ => ascii_letter(LETTERS[c as usize - 0x100]),
    }
}

fn ascii_letter(b: u8) -> &'static str {
    const ALL: &str = "?ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz/";
    ALL.find(b as char).map_or("?", |i| &ALL[i..=i])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_typographic_punctuation_into_ascii() {
        let s = "Downtown \u{2013} Westlake \u{201C}Express\u{201D} Joe\u{2019}s\u{2026}";
        let want = "Downtown - Westlake \"Express\" Joe's...";
        assert_eq!(fold(s, Charset::Ascii), want);
        assert_eq!(fold(s, Charset::Latin1), want);
    }

    #[test]
    fn keeps_latin1_where_the_fonts_have_it_and_strips_accents_elsewhere() {
        assert_eq!(
            fold("Mont-Royal / Côte-des-Neiges", Charset::Latin1),
            "Mont-Royal / Côte-des-Neiges"
        );
        assert_eq!(fold("Côte-des-Neiges", Charset::Ascii), "Cote-des-Neiges");
        assert_eq!(fold("Straße Ærø", Charset::Ascii), "Strasse AEro");
        assert_eq!(fold("Łódź Główna", Charset::Latin1), "Lódz Glówna");
        assert_eq!(fold("Łódź Główna", Charset::Ascii), "Lodz Glowna");
        assert_eq!(
            fold("Œuvre Ĳssel Şişli", Charset::Ascii),
            "OEuvre IJssel Sisli"
        );
        // A decomposed é (e and a combining accent) loses only the accent
        // in ASCII, and is kept as é for the Latin-1 font.
        assert_eq!(fold("Cafe\u{301}", Charset::Ascii), "Cafe");
        assert_eq!(fold("Cafe\u{301}", Charset::Latin1), "Caf\u{E9}");
    }

    #[test]
    fn drops_invisible_characters_and_marks_the_rest() {
        assert_eq!(
            fold("3rd\u{A0}Ave\u{AD}\u{200B}\u{FEFF} & Pike", Charset::Ascii),
            "3rd Ave & Pike"
        );
        assert_eq!(fold("Line\t1\n", Charset::Ascii), "Line 1 ");
        assert_eq!(fold("新宿 Station", Charset::Latin1), "?? Station");
        let bidi = "\u{200E}Pike\u{200F} \u{202A}Station\u{202C}";
        assert_eq!(fold(bidi, Charset::Latin1), "Pike Station");
        // ASCII is untouched, `~` and `\` included: the LCD driver maps
        // those itself.
        let ascii: String = (' '..='~').collect();
        assert_eq!(fold(&ascii, Charset::Ascii), ascii);
    }

    #[test]
    fn a_title_with_nothing_left_shows_the_stop_id() {
        assert_eq!(fold_title("新宿駅", "S12", Charset::Latin1), "Stop S12");
        assert_eq!(
            fold_title("新宿 Station", "S12", Charset::Latin1),
            "?? Station"
        );
        assert_eq!(fold_title("Côte", "1", Charset::Ascii), "Cote");
        assert_eq!(fold_title("", "1", Charset::Ascii), "");
        assert_eq!(
            fold_title("\u{200B}\u{FEFF}", "S12", Charset::Latin1),
            "Stop S12"
        );
        assert_eq!(fold_title("新宿 1", "S12", Charset::Latin1), "Stop S12");
        assert_eq!(fold_title("123", "S12", Charset::Latin1), "123");
    }
}
