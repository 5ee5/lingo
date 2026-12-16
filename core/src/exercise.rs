//! Exercises and lessons as served to the client.

use crate::Lang;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// English prompt, type the target-language sentence.
    TranslateToTarget,
    /// Target-language prompt, type the English sentence.
    TranslateToEnglish,
    /// English prompt, build the target sentence from tiles.
    WordBankToTarget,
    /// Target prompt, build the English sentence from tiles.
    WordBankToEnglish,
    /// A question with options; exactly one option is correct.
    MultipleChoice,
    /// Target sentence with `___`; type the missing word(s).
    FillBlank,
    /// Hear a target sentence, type it.
    ListenType,
    /// Hear a target sentence, record yourself repeating it (not scored).
    ListenRepeat,
    /// Match target words to English glosses.
    MatchPairs,
}

impl Kind {
    pub const ALL: [Kind; 9] = [
        Kind::TranslateToTarget,
        Kind::TranslateToEnglish,
        Kind::WordBankToTarget,
        Kind::WordBankToEnglish,
        Kind::MultipleChoice,
        Kind::FillBlank,
        Kind::ListenType,
        Kind::ListenRepeat,
        Kind::MatchPairs,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::TranslateToTarget => "translate_to_target",
            Kind::TranslateToEnglish => "translate_to_english",
            Kind::WordBankToTarget => "word_bank_to_target",
            Kind::WordBankToEnglish => "word_bank_to_english",
            Kind::MultipleChoice => "multiple_choice",
            Kind::FillBlank => "fill_blank",
            Kind::ListenType => "listen_type",
            Kind::ListenRepeat => "listen_repeat",
            Kind::MatchPairs => "match_pairs",
        }
    }

    /// Whether the learner types free text that goes through answer matching.
    pub fn is_typed(self) -> bool {
        matches!(
            self,
            Kind::TranslateToTarget | Kind::TranslateToEnglish | Kind::FillBlank | Kind::ListenType
        )
    }

    pub fn is_word_bank(self) -> bool {
        matches!(self, Kind::WordBankToTarget | Kind::WordBankToEnglish)
    }

    /// Whether this exercise needs audio to be usable.
    pub fn needs_audio(self) -> bool {
        matches!(self, Kind::ListenType | Kind::ListenRepeat)
    }

    /// Language the learner answers in (None = English).
    pub fn answer_in_target(self) -> bool {
        matches!(
            self,
            Kind::TranslateToTarget | Kind::WordBankToTarget | Kind::FillBlank | Kind::ListenType
        )
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Pair {
    pub target: String,
    pub en: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Exercise {
    pub id: String,
    pub lang: Lang,
    pub kind: Kind,
    /// What the learner sees: an English or target sentence, a question,
    /// or a target sentence containing `___` for fill_blank.
    pub prompt: String,
    /// Target-language text that the audio speaks, if any.
    #[serde(default)]
    pub audio_text: Option<String>,
    /// Audio file ID, served at `/api/audio/<id>.mp3`.
    #[serde(default)]
    pub audio: Option<String>,
    /// Accepted answers; the first is the canonical one shown when wrong.
    #[serde(default)]
    pub answers: Vec<String>,
    /// Multiple-choice options, or word-bank tiles (answer words + distractors).
    #[serde(default)]
    pub options: Vec<String>,
    /// Pairs for match_pairs.
    #[serde(default)]
    pub pairs: Vec<Pair>,
    /// Outline word IDs this exercise practises.
    #[serde(default)]
    pub word_ids: Vec<String>,
    /// For listen_type and listen_repeat: the sentence's English translation,
    /// so it can be done as a word bank by someone who can't listen or speak.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub without_audio: Option<WithoutAudio>,
}

/// A listening or speaking exercise done as "build the English sentence".
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WithoutAudio {
    /// Correct English translations of `audio_text`; the first is canonical.
    pub answers: Vec<String>,
    /// English word tiles: the first answer's words plus distractors.
    pub tiles: Vec<String>,
}

impl Exercise {
    pub fn canonical_answer(&self) -> Option<&str> {
        self.answers.first().map(String::as_str)
    }

    /// This listening or speaking exercise as a word bank from its sentence
    /// into English, if it has a translation. Keeps the id and word IDs, so
    /// it counts as the same exercise.
    pub fn as_word_bank(&self) -> Option<Exercise> {
        if !self.kind.needs_audio() {
            return None;
        }
        let w = self
            .without_audio
            .as_ref()
            .filter(|w| !w.answers.is_empty() && !w.tiles.is_empty())?;
        let sentence = self.audio_text.clone().filter(|t| !t.trim().is_empty())?;
        Some(Exercise {
            kind: Kind::WordBankToEnglish,
            prompt: sentence,
            answers: w.answers.clone(),
            options: w.tiles.clone(),
            pairs: Vec::new(),
            without_audio: None,
            ..self.clone()
        })
    }
}

/// A lesson as served to one learner.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Lesson {
    pub unit_id: String,
    pub lesson_index: u32,
    pub exercises: Vec<Exercise>,
    /// How many of the exercises are review of earlier, due words.
    pub review_count: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listen(kind: Kind, without_audio: Option<WithoutAudio>) -> Exercise {
        Exercise {
            id: "x".into(),
            lang: Lang::Es,
            kind,
            prompt: "Type what you hear".into(),
            audio_text: Some("Tengo hambre.".into()),
            audio: Some("a1".into()),
            answers: vec!["Tengo hambre.".into()],
            options: vec![],
            pairs: vec![],
            word_ids: vec!["w1".into()],
            without_audio,
        }
    }

    #[test]
    fn listening_as_word_bank() {
        let w = WithoutAudio {
            answers: vec!["I'm hungry.".into(), "I am hungry.".into()],
            tiles: vec!["hungry".into(), "I'm".into(), "cold".into()],
        };
        let wb = listen(Kind::ListenType, Some(w.clone())).as_word_bank().unwrap();
        assert_eq!(wb.kind, Kind::WordBankToEnglish);
        assert_eq!(wb.prompt, "Tengo hambre.");
        assert_eq!(wb.answers, w.answers);
        assert_eq!(wb.options, w.tiles);
        assert_eq!((wb.id.as_str(), wb.word_ids.len()), ("x", 1));
        assert!(listen(Kind::ListenRepeat, Some(w.clone())).as_word_bank().is_some());

        // Not without a translation, and only for listening kinds.
        assert!(listen(Kind::ListenType, None).as_word_bank().is_none());
        assert!(listen(Kind::TranslateToEnglish, Some(w)).as_word_bank().is_none());
    }

    #[test]
    fn old_exercises_still_parse() {
        let json = r#"{"id":"x","lang":"es","kind":"listen_type","prompt":"p","answers":["a"]}"#;
        let ex: Exercise = serde_json::from_str(json).unwrap();
        assert!(ex.without_audio.is_none());
        assert!(!serde_json::to_string(&ex).unwrap().contains("without_audio"));
    }
}
