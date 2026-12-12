//! Stories: one short dialogue per unit, read with audio, followed by
//! comprehension questions. Generated once and shared, like lessons.

use crate::Lang;
use crate::exercise::Exercise;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StoryLine {
    /// Speaker's first name, or "" for narration.
    pub speaker: String,
    /// The line in the target language.
    pub text: String,
    /// English translation, shown on request.
    pub en: String,
    /// Audio ID, as for exercises.
    pub audio: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Story {
    pub unit_id: String,
    pub lang: Lang,
    /// Title in the target language.
    pub title: String,
    pub title_en: String,
    pub lines: Vec<StoryLine>,
    /// Multiple-choice comprehension questions, asked in English.
    pub questions: Vec<Exercise>,
}
