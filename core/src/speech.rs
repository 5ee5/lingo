//! Scoring a spoken sentence: the speech recogniser's transcript is lined up
//! with the target sentence word by word, so the learner sees which words
//! were heard and which weren't.
//!
//! Matching ignores capitals, punctuation and accents, and lets longer words
//! differ by a letter or two, because the transcript spells what it heard and
//! a learner's accent shouldn't fail an otherwise clear sentence.

use serde::{Deserialize, Serialize};

use crate::matching::spoken_key;

/// Share of the sentence's words that must be heard to pass.
pub const PASS_PERCENT: u32 = 80;

/// One word of the target sentence, as written there.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SpokenWord {
    pub text: String,
    /// Whether the transcript had it. Punctuation-only tokens count as heard.
    pub heard: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SpeechScore {
    pub words: Vec<SpokenWord>,
    /// Words heard and words to say (punctuation-only tokens aren't counted).
    pub heard: u32,
    pub total: u32,
}

impl SpeechScore {
    pub fn passed(&self) -> bool {
        self.total > 0 && self.heard * 100 >= self.total * PASS_PERCENT
    }
}

/// How many letters two words may differ by and still count as the same word.
fn tolerance(len: usize) -> usize {
    match len {
        0..=4 => 0,
        5..=8 => 1,
        _ => 2,
    }
}

fn levenshtein(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

fn same_word(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    levenshtein(&a, &b) <= tolerance(a.len().min(b.len()))
}

/// Which target words were heard, in order. Like a longest common
/// subsequence with fuzzy word equality, except that one word may also match
/// two on the other side run together, since a recogniser can split or join
/// words ("adiós" heard as "a Dios").
fn align(target: &[&str], heard: &[String]) -> Vec<bool> {
    let (n, m) = (target.len(), heard.len());
    // The moves from (i, j) that match words, as (target words, heard words).
    let matches = |i: usize, j: usize| -> Vec<(usize, usize)> {
        let mut moves = Vec::new();
        if same_word(target[i], &heard[j]) {
            moves.push((1, 1));
        }
        if j + 1 < m && same_word(target[i], &format!("{}{}", heard[j], heard[j + 1])) {
            moves.push((1, 2));
        }
        if i + 1 < n && same_word(&format!("{}{}", target[i], target[i + 1]), &heard[j]) {
            moves.push((2, 1));
        }
        moves
    };
    // best[i][j]: most target words heard in target[i..] against heard[j..].
    let mut best = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let skip = best[i + 1][j].max(best[i][j + 1]);
            best[i][j] = matches(i, j)
                .into_iter()
                .map(|(a, b)| a + best[i + a][j + b])
                .fold(skip, usize::max);
        }
    }
    let mut out = vec![false; n];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if let Some((a, b)) = matches(i, j)
            .into_iter()
            .find(|&(a, b)| a + best[i + a][j + b] == best[i][j])
        {
            out[i..i + a].iter_mut().for_each(|h| *h = true);
            i += a;
            j += b;
        } else if best[i + 1][j] >= best[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Score `transcript` against `target`.
pub fn score(target: &str, transcript: &str) -> SpeechScore {
    // A written word can hold several spoken ones ("est-ce" is "est ce").
    let words: Vec<(String, Vec<String>)> = target
        .split_whitespace()
        .map(|w| {
            let keys = spoken_key(w)
                .split(' ')
                .filter(|k| !k.is_empty())
                .map(str::to_string)
                .collect();
            (w.to_string(), keys)
        })
        .collect();
    let target_keys: Vec<(usize, String)> = words
        .iter()
        .enumerate()
        .flat_map(|(i, (_, keys))| keys.iter().map(move |k| (i, k.clone())))
        .collect();
    let heard_keys: Vec<String> = spoken_key(transcript)
        .split(' ')
        .filter(|k| !k.is_empty())
        .map(str::to_string)
        .collect();

    let key_heard = align(
        &target_keys.iter().map(|(_, k)| k.as_str()).collect::<Vec<_>>(),
        &heard_keys,
    );

    let mut heard = 0;
    let mut total = 0;
    let words = words
        .into_iter()
        .enumerate()
        .map(|(w, (text, keys))| {
            let all = target_keys
                .iter()
                .zip(&key_heard)
                .filter(|((i, _), _)| *i == w)
                .all(|(_, h)| *h);
            if !keys.is_empty() {
                total += 1;
                heard += u32::from(all);
            }
            SpokenWord { text, heard: all }
        })
        .collect();
    SpeechScore { words, heard, total }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missed(s: &SpeechScore) -> Vec<&str> {
        s.words.iter().filter(|w| !w.heard).map(|w| w.text.as_str()).collect()
    }

    #[test]
    fn exact_and_loose_matches_pass() {
        let s = score("¿Cómo te llamas?", " como te llamas");
        assert_eq!((s.heard, s.total), (3, 3));
        assert!(s.passed());
        let s = score("Je m'appelle Léa.", "Je m'appelle Lea");
        assert!(s.passed(), "{s:?}");
    }

    #[test]
    fn small_slips_in_long_words_are_forgiven() {
        // "hermanno" is one letter off; "ella"/"ellas" is too, but short words must be exact.
        let s = score("Mi hermano vive con ella.", "Mi hermanno vive con ellas");
        assert_eq!(missed(&s), vec!["ella."]);
        assert_eq!((s.heard, s.total), (4, 5));
        assert!(s.passed());
    }

    #[test]
    fn missing_and_wrong_words_are_marked() {
        let s = score("Tengo dos hermanos y una hermana.", "Tengo hermanos y una manzana");
        assert_eq!(missed(&s), vec!["dos", "hermana."]);
        assert!(!s.passed());
    }

    #[test]
    fn extra_words_and_order() {
        let s = score("Buenos días", "eh buenos buenos días señora");
        assert!(s.passed());
        let s = score("Yo como pan", "pan como yo");
        assert_eq!(s.heard, 1);
    }

    #[test]
    fn hyphens_and_punctuation_tokens() {
        let s = score("Est-ce que tu viens ? — Oui.", "est-ce que tu viens oui");
        assert_eq!((s.heard, s.total), (5, 5));
        assert!(s.words.iter().all(|w| w.heard));
        let s = score("Est-ce que tu viens ?", "es que tu viens");
        assert_eq!(missed(&s), vec!["Est-ce"]);
    }

    #[test]
    fn split_and_joined_words() {
        let s = score("¡Buenas tardes, adiós!", "Buenas tardes a Dios");
        assert_eq!((s.heard, s.total), (3, 3), "{s:?}");
        let s = score("Il fait beau à Paris.", "Il fait beau Aparis");
        assert_eq!((s.heard, s.total), (5, 5), "{s:?}");
    }

    #[test]
    fn silence_fails() {
        let s = score("Hola", "");
        assert!(!s.passed());
        assert!(!score("", "hola").passed());
    }
}
