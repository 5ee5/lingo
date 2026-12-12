//! The append-only progress event log. All progress (XP, streak, FSRS
//! state, completed lessons) is recomputed from these events.

use crate::Lang;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Event {
    /// Client-generated unique ID (UUID); used to merge logs.
    pub id: String,
    /// Unix time in milliseconds.
    pub at: i64,
    /// The learner's UTC offset in minutes east of UTC when the event happened.
    pub tz_offset_min: i32,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventKind {
    LessonCompleted {
        unit_id: String,
        lesson_index: u32,
        /// Scored exercises answered correctly on the first try.
        correct: u32,
        /// Scored exercises in the lesson.
        total: u32,
        /// Longest run of consecutive correct answers.
        max_combo: u32,
        /// One entry per word practised; correct only if every exercise with it was.
        words: Vec<WordResult>,
    },
    PracticeCompleted {
        correct: u32,
        total: u32,
        words: Vec<WordResult>,
    },
    GoalChanged {
        xp: u32,
    },
    /// A skip test was passed: every lesson of `units` counts as completed and
    /// `words` go into review as known.
    SkipTestPassed {
        units: Vec<SkippedUnit>,
        correct: u32,
        total: u32,
        words: Vec<String>,
    },
    StoryCompleted {
        unit_id: String,
        correct: u32,
        total: u32,
    },
    /// The learner switched the course they're studying.
    CourseChanged {
        lang: Lang,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SkippedUnit {
    pub unit_id: String,
    /// Lessons the unit had when it was skipped.
    pub lessons: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WordResult {
    pub word_id: String,
    pub correct: bool,
}

impl Event {
    /// Local calendar day number (days since 1970-01-01 in the learner's time zone).
    pub fn local_day(&self) -> i64 {
        local_day(self.at, self.tz_offset_min)
    }
}

pub fn local_day(at_ms: i64, tz_offset_min: i32) -> i64 {
    (at_ms + tz_offset_min as i64 * 60_000).div_euclid(86_400_000)
}
