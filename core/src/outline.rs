//! The fixed course outline: levels -> units -> words and grammar.
//! Authored ahead of time as JSON files under `outline/<lang>/<level>/`.

use crate::{Lang, Level};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// How many new words each lesson of a unit introduces.
pub const WORDS_PER_LESSON: usize = 6;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Word {
    /// Stable ID, e.g. `es.comer`. Never change once published.
    pub id: String,
    /// The word or short phrase in the target language (with article for nouns).
    pub text: String,
    /// English gloss.
    pub en: String,
    /// Part of speech (noun, verb, adj, phrase, ...).
    #[serde(default)]
    pub pos: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Unit {
    /// Stable ID, e.g. `es-a1-01`.
    pub id: String,
    pub lang: Lang,
    pub level: Level,
    /// Position in the whole course, starting at 1.
    pub index: u32,
    pub title: String,
    /// What the unit is about, given to the lesson generator.
    pub topic: String,
    /// Grammar points the unit practises, given to the lesson generator.
    pub grammar: Vec<String>,
    /// Target vocabulary, in teaching order.
    pub words: Vec<Word>,
}

impl Unit {
    pub fn lesson_count(&self) -> u32 {
        self.words.len().div_ceil(WORDS_PER_LESSON).max(1) as u32
    }

    /// Words introduced in lesson `index` (0-based).
    pub fn lesson_words(&self, index: u32) -> &[Word] {
        let start = (index as usize * WORDS_PER_LESSON).min(self.words.len());
        let end = (start + WORDS_PER_LESSON).min(self.words.len());
        &self.words[start..end]
    }

    /// Words introduced in lessons before `index` in this unit.
    pub fn earlier_words(&self, index: u32) -> &[Word] {
        let end = (index as usize * WORDS_PER_LESSON).min(self.words.len());
        &self.words[..end]
    }

    pub fn lesson_key(&self, index: u32) -> String {
        lesson_key(&self.id, index)
    }
}

pub fn lesson_key(unit_id: &str, index: u32) -> String {
    format!("{unit_id}:{index}")
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Course {
    pub lang: Lang,
    /// Units in teaching order.
    pub units: Vec<Unit>,
}

impl Course {
    pub fn unit(&self, id: &str) -> Option<&Unit> {
        self.units.iter().find(|u| u.id == id)
    }

    pub fn word(&self, id: &str) -> Option<&Word> {
        self.units.iter().flat_map(|u| &u.words).find(|w| w.id == id)
    }

    /// All lesson positions in path order.
    pub fn lesson_path(&self) -> Vec<(String, u32)> {
        self.units
            .iter()
            .flat_map(|u| (0..u.lesson_count()).map(move |i| (u.id.clone(), i)))
            .collect()
    }

    /// The `n` lessons that follow `(unit_id, index)` in path order.
    pub fn next_lessons(&self, unit_id: &str, index: u32, n: usize) -> Vec<(String, u32)> {
        let path = self.lesson_path();
        match path.iter().position(|(u, i)| u == unit_id && *i == index) {
            Some(pos) => path.into_iter().skip(pos + 1).take(n).collect(),
            None => Vec::new(),
        }
    }

    /// Build a course from units, sorted by index.
    pub fn from_units(lang: Lang, mut units: Vec<Unit>) -> Course {
        units.sort_by_key(|u| u.index);
        Course { lang, units }
    }

    /// Returns a list of problems; empty means valid.
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut unit_ids = HashSet::new();
        let mut word_ids = HashSet::new();
        for (pos, unit) in self.units.iter().enumerate() {
            let expected_index = pos as u32 + 1;
            if unit.index != expected_index {
                errors.push(format!(
                    "{}: index {} but expected {}",
                    unit.id, unit.index, expected_index
                ));
            }
            if unit.lang != self.lang {
                errors.push(format!("{}: wrong language {}", unit.id, unit.lang));
            }
            if !unit.id.starts_with(&format!("{}-", self.lang)) {
                errors.push(format!("{}: id must start with '{}-'", unit.id, self.lang));
            }
            if !unit_ids.insert(unit.id.clone()) {
                errors.push(format!("{}: duplicate unit id", unit.id));
            }
            if unit.title.trim().is_empty() || unit.topic.trim().is_empty() {
                errors.push(format!("{}: empty title or topic", unit.id));
            }
            if unit.words.is_empty() {
                errors.push(format!("{}: no words", unit.id));
            }
            for word in &unit.words {
                if !word.id.starts_with(&format!("{}.", self.lang)) {
                    errors.push(format!(
                        "{}: word id '{}' must start with '{}.'",
                        unit.id, word.id, self.lang
                    ));
                }
                if !word_ids.insert(word.id.clone()) {
                    errors.push(format!("{}: duplicate word id '{}'", unit.id, word.id));
                }
                if word.text.trim().is_empty() || word.en.trim().is_empty() {
                    errors.push(format!("{}: word '{}' has empty text or gloss", unit.id, word.id));
                }
            }
        }
        errors
    }
}
