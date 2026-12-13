//! Lenient answer matching.
//!
//! An answer that differs from an accepted answer only in accents,
//! punctuation or capitalisation counts as correct, with a note.

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    Accent,
    Punctuation,
    Capitalization,
}

impl NoteKind {
    pub fn message(self) -> &'static str {
        match self {
            NoteKind::Accent => "Watch the accents",
            NoteKind::Punctuation => "Watch the punctuation",
            NoteKind::Capitalization => "Watch the capitalisation",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    Correct,
    CorrectWithNote { note: NoteKind, expected: String },
    Wrong { expected: String },
}

impl Verdict {
    pub fn is_correct(&self) -> bool {
        !matches!(self, Verdict::Wrong { .. })
    }
}

/// Unicode NFC, unified apostrophes/quotes, trimmed, single spaces.
fn base(s: &str) -> String {
    let s: String = s
        .nfc()
        .map(|c| match c {
            '’' | '‘' | '`' | '´' => '\'',
            '\u{a0}' => ' ',
            c => c,
        })
        .collect();
    collapse(&s)
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_punct(c: char) -> bool {
    c.is_ascii_punctuation() || "¿¡«»…—–“”„‹›·".contains(c)
}

/// Punctuation replaced by spaces, lowercased. Apostrophes join words
/// in French (l'eau), so they are dropped rather than spaced.
fn no_punct(s: &str) -> String {
    let lowered = s.to_lowercase();
    let replaced: String = lowered
        .chars()
        .filter(|&c| c != '\'')
        .map(|c| if is_punct(c) { ' ' } else { c })
        .collect();
    collapse(&replaced)
}

fn no_accents(s: &str) -> String {
    s.nfd().filter(|c| !is_combining_mark(*c)).nfc().collect()
}

/// A spoken-word form of `s`: lowercase, no punctuation or accents, single
/// spaces (used to compare speech-recognition transcripts).
pub fn spoken_key(s: &str) -> String {
    no_accents(&no_punct(&base(s)))
}

/// Check a typed answer against the accepted answers.
pub fn check(answer: &str, accepted: &[String]) -> Verdict {
    let Some(first) = accepted.first() else {
        return Verdict::Wrong {
            expected: String::new(),
        };
    };
    let given = base(answer);
    if given.is_empty() {
        return Verdict::Wrong {
            expected: first.clone(),
        };
    }

    // Exact match first, across all accepted answers.
    if accepted.iter().any(|a| base(a) == given) {
        return Verdict::Correct;
    }

    // Capitalisation only.
    if let Some(a) = accepted.iter().find(|a| base(a).to_lowercase() == given.to_lowercase()) {
        return Verdict::CorrectWithNote {
            note: NoteKind::Capitalization,
            expected: a.clone(),
        };
    }

    // Punctuation (and possibly capitalisation).
    let given_np = no_punct(&given);
    if let Some(a) = accepted.iter().find(|a| no_punct(&base(a)) == given_np) {
        return Verdict::CorrectWithNote {
            note: NoteKind::Punctuation,
            expected: a.clone(),
        };
    }

    // Accents (and possibly punctuation/capitalisation).
    let given_na = no_accents(&given_np);
    if let Some(a) = accepted.iter().find(|a| no_accents(&no_punct(&base(a))) == given_na) {
        return Verdict::CorrectWithNote {
            note: NoteKind::Accent,
            expected: a.clone(),
        };
    }

    Verdict::Wrong {
        expected: first.clone(),
    }
}

/// Check a word-bank answer (tiles joined with spaces). Tiles carry no
/// punctuation or capitals, so differences in those are not noted.
pub fn check_tiles(tiles: &[String], accepted: &[String]) -> Verdict {
    let answer = tiles.join(" ");
    match check(&answer, accepted) {
        Verdict::CorrectWithNote {
            note: NoteKind::Punctuation | NoteKind::Capitalization,
            ..
        } => Verdict::Correct,
        other => other,
    }
}

/// Split an answer into word-bank tiles (lowercase words, no punctuation).
pub fn tiles_of(answer: &str) -> Vec<String> {
    let lowered = base(answer).to_lowercase();
    lowered
        .split(|c: char| c.is_whitespace() || (is_punct(c) && c != '\''))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acc(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn exact() {
        assert_eq!(check("Yo como pan.", &acc(&["Yo como pan."])), Verdict::Correct);
        assert_eq!(check("  Yo   como pan. ", &acc(&["Yo como pan."])), Verdict::Correct);
    }

    #[test]
    fn second_accepted_answer() {
        assert_eq!(
            check("Como pan.", &acc(&["Yo como pan.", "Como pan."])),
            Verdict::Correct
        );
    }

    #[test]
    fn capitalisation_note() {
        assert!(matches!(
            check("yo como pan.", &acc(&["Yo como pan."])),
            Verdict::CorrectWithNote {
                note: NoteKind::Capitalization,
                ..
            }
        ));
    }

    #[test]
    fn punctuation_note() {
        assert!(matches!(
            check("Como estas?", &acc(&["¿Cómo estás?"])),
            Verdict::CorrectWithNote {
                note: NoteKind::Accent,
                ..
            }
        ));
        assert!(matches!(
            check("cómo estás", &acc(&["¿Cómo estás?"])),
            Verdict::CorrectWithNote {
                note: NoteKind::Punctuation,
                ..
            }
        ));
    }

    #[test]
    fn accent_note_shows_expected() {
        assert_eq!(
            check("El esta aqui", &acc(&["Él está aquí."])),
            Verdict::CorrectWithNote {
                note: NoteKind::Accent,
                expected: "Él está aquí.".into()
            }
        );
    }

    #[test]
    fn french_apostrophes() {
        assert_eq!(check("C’est l’eau.", &acc(&["C'est l'eau."])), Verdict::Correct);
        assert!(check("cest leau", &acc(&["C'est l'eau."])).is_correct());
    }

    #[test]
    fn wrong() {
        assert_eq!(
            check("Yo bebo agua.", &acc(&["Yo como pan."])),
            Verdict::Wrong {
                expected: "Yo como pan.".into()
            }
        );
        assert!(!check("", &acc(&["Hola"])).is_correct());
    }

    #[test]
    fn tiles() {
        assert_eq!(tiles_of("¿Cómo estás, Ana?"), acc(&["cómo", "estás", "ana"]));
        assert_eq!(
            check_tiles(&acc(&["cómo", "estás", "ana"]), &acc(&["¿Cómo estás, Ana?"])),
            Verdict::Correct
        );
        assert!(matches!(
            check_tiles(&acc(&["como", "estas", "ana"]), &acc(&["¿Cómo estás, Ana?"])),
            Verdict::CorrectWithNote {
                note: NoteKind::Accent,
                ..
            }
        ));
    }
}
