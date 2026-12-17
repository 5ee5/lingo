//! HTTP API contract shared by the server and the app.
//!
//! All endpoints live under `/api`. Authenticated endpoints need
//! `Authorization: Bearer <token>`. Errors are `ApiError` JSON with a
//! non-2xx status. `/api/dispute` and `/api/speak` have a daily limit per user
//! and answer 429 once it's used up.
//!
//! | Method | Path | Body | Response |
//! |---|---|---|---|
//! | POST | /api/auth/register | RegisterReq | AuthResp |
//! | POST | /api/auth/login | LoginReq | AuthResp |
//! | POST | /api/auth/logout | - | Ok |
//! | GET | /api/me | - | UserInfo |
//! | GET | /api/sync?since=CURSOR | - | SyncResp |
//! | GET | /api/courses | - | Vec<CourseInfo> |
//! | GET | /api/course/{lang} | - | outline::Course |
//! | GET | /api/progress?tz=<min east of UTC> | - | progress::Progress |
//! | GET | /api/events | - | Vec<events::Event> |
//! | POST | /api/events | Vec<events::Event> | EventsResp |
//! | GET | /api/lesson/{unit_id}/{index}?retry | - | LessonResp |
//! | GET | /api/practice/{lang} | - | exercise::Lesson (unit_id "practice") |
//! | GET | /api/skip-test/{unit_id}?retry | - | SkipTestResp |
//! | GET | /api/story/{unit_id}?retry | - | StoryResp |
//! | POST | /api/dispute | DisputeReq | DisputeResp |
//! | POST | /api/report | ReportReq | Ok |
//! | POST | /api/speak/{exercise_id} | recorded audio (raw bytes) | SpeakResp |
//! | GET | /api/audio/{id}.mp3 | - | audio/mpeg (no auth) |
//! | GET | /api/admin/invites | - | Vec<Invite> |
//! | POST | /api/admin/invites | - | Invite |
//! | DELETE | /api/admin/invites/{code} | - | Ok |
//! | GET | /api/admin/users | - | Vec<AdminUser> |
//! | POST | /api/admin/users/{id}/password | PasswordReq | Ok |
//! | GET | /api/admin/costs | - | CostReport |
//! | GET | /api/admin/reports | - | Vec<ReportItem> |
//! | POST | /api/admin/reports/{id}/dismiss | - | Ok |
//! | GET | /api/admin/disputes | - | Vec<DisputeItem> |
//! | POST | /api/admin/disputes/{id}/approve | - | Ok |
//! | POST | /api/admin/disputes/{id}/reject | - | Ok |
//! | PUT | /api/admin/exercises/{id} | exercise::Exercise | Ok |
//! | DELETE | /api/admin/exercises/{id} | - | Ok |
//! | POST | /api/admin/exercises/{id}/regenerate | - | Ok |

use crate::events::SkippedUnit;
use crate::exercise::{Exercise, Lesson};
use crate::story::Story;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ApiError {
    pub error: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Ok {
    pub ok: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RegisterReq {
    pub email: String,
    pub password: String,
    /// Required unless this is the very first account (which becomes admin).
    #[serde(default)]
    pub invite: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LoginReq {
    pub email: String,
    pub password: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct UserInfo {
    pub id: i64,
    pub email: String,
    pub is_admin: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AuthResp {
    pub token: String,
    pub user: UserInfo,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EventsResp {
    /// Number of events that were new to the server.
    pub accepted: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LessonResp {
    Ready {
        lesson: Lesson,
    },
    /// Not generated yet; poll again in a few seconds.
    Generating,
    Failed {
        error: String,
    },
}

/// Events the server received at or after the client's cursor. The client
/// keeps `cursor` and sends it next time; events are merged by ID, so
/// overlap is harmless.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SyncResp {
    pub events: Vec<crate::events::Event>,
    pub cursor: i64,
}

/// A course the server has an outline for.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CourseInfo {
    pub lang: crate::Lang,
    pub units: u32,
    pub levels: Vec<crate::Level>,
}

/// Questions per skipped unit, and the cap for one test.
pub const SKIP_QUESTIONS_PER_UNIT: usize = 4;
pub const SKIP_MAX_QUESTIONS: usize = 30;
/// A skip test is passed with at least this share right, in percent.
pub const SKIP_PASS_PERCENT: u32 = 80;

pub fn skip_test_passed(correct: u32, total: u32) -> bool {
    total > 0 && correct * 100 >= total * SKIP_PASS_PERCENT
}

/// A test on every unit from the learner's current one up to (not including) the target.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SkipTest {
    pub target_unit_id: String,
    pub units: Vec<SkippedUnit>,
    /// Every word of the skipped units; they go into review as known.
    pub words: Vec<String>,
    pub exercises: Vec<Exercise>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SkipTestResp {
    Ready {
        test: SkipTest,
    },
    /// Question pools for some units are still being written.
    Generating {
        ready: u32,
        total: u32,
    },
    Failed {
        error: String,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum StoryResp {
    Ready { story: Story },
    Generating,
    Failed { error: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DisputeReq {
    pub exercise_id: String,
    pub answer: String,
    /// The exercise was done as a word bank because the learner couldn't
    /// listen or speak (see `Exercise::as_word_bank`).
    #[serde(default)]
    pub without_audio: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DisputeResp {
    /// True when the answer was judged correct. It then counts for this
    /// learner, and for everyone once an admin approves it.
    pub accepted: bool,
    pub explanation: String,
}

/// The result of a speaking exercise.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SpeakResp {
    /// What the speech recogniser heard.
    pub transcript: String,
    pub score: crate::speech::SpeechScore,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReportReason {
    WrongTranslation,
    UnnaturalSentence,
    BrokenAudio,
    Other,
}

impl ReportReason {
    pub const ALL: [ReportReason; 4] = [
        ReportReason::WrongTranslation,
        ReportReason::UnnaturalSentence,
        ReportReason::BrokenAudio,
        ReportReason::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ReportReason::WrongTranslation => "wrong_translation",
            ReportReason::UnnaturalSentence => "unnatural_sentence",
            ReportReason::BrokenAudio => "broken_audio",
            ReportReason::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ReportReason::WrongTranslation => "Wrong translation",
            ReportReason::UnnaturalSentence => "Unnatural sentence",
            ReportReason::BrokenAudio => "Broken audio",
            ReportReason::Other => "Other",
        }
    }

    pub fn parse(s: &str) -> Option<ReportReason> {
        Self::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ReportReq {
    pub exercise_id: String,
    pub reason: ReportReason,
    #[serde(default)]
    pub note: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Invite {
    pub code: String,
    /// Unix ms.
    pub created_at: i64,
    pub used_by: Option<String>,
    pub revoked: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AdminUser {
    pub id: i64,
    pub email: String,
    pub is_admin: bool,
    pub created_at: i64,
    pub llm_cost_usd: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PasswordReq {
    pub password: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CostRow {
    /// User email, or ISO date, or "shared" for content generation.
    pub key: String,
    pub calls: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CostReport {
    pub total_usd: f64,
    pub by_user: Vec<CostRow>,
    pub by_day: Vec<CostRow>,
    pub by_purpose: Vec<CostRow>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ReportItem {
    pub id: i64,
    pub exercise: Exercise,
    pub lesson_key: String,
    pub reason: ReportReason,
    pub note: String,
    pub reporter: String,
    pub created_at: i64,
}

/// An answer Claude accepted in a dispute, waiting for an admin to approve it
/// for everyone.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DisputeItem {
    pub id: i64,
    /// The shared exercise, without the disputed answer.
    pub exercise: Exercise,
    pub lesson_key: String,
    /// The answer is for the exercise's word-bank form (see `DisputeReq`).
    pub without_audio: bool,
    pub answer: String,
    /// What Claude told the learner.
    pub explanation: String,
    /// The learner's email.
    pub learner: String,
    pub created_at: i64,
}

/// Minimum password length accepted at registration and reset.
pub const MIN_PASSWORD_LEN: usize = 8;
