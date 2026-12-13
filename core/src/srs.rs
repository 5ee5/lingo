//! FSRS spaced-repetition state per outline word, from the event log.

use crate::events::{Event, EventKind, WordResult};
use chrono::{DateTime, Utc};
use rs_fsrs::{Card, FSRS, Parameters, Rating, Seed};
use std::collections::HashMap;

fn scheduler() -> FSRS {
    FSRS::new(Parameters {
        enable_fuzz: false,
        seed: Seed::String("lingo".into()),
        ..Parameters::default()
    })
}

fn time(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

/// FSRS card per word ID.
pub fn cards(events: &[Event]) -> HashMap<String, Card> {
    let mut events: Vec<&Event> = events.iter().collect();
    events.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    let fsrs = scheduler();
    let mut cards: HashMap<String, Card> = HashMap::new();
    for ev in events {
        let skipped: Vec<WordResult>;
        let words: &[WordResult] = match &ev.kind {
            EventKind::LessonCompleted { words, .. } | EventKind::PracticeCompleted { words, .. } => words,
            // Words of skipped units start out as known.
            EventKind::SkipTestPassed { words, .. } => {
                skipped = words
                    .iter()
                    .map(|w| WordResult {
                        word_id: w.clone(),
                        correct: true,
                    })
                    .collect();
                &skipped
            }
            EventKind::GoalChanged { .. } | EventKind::StoryCompleted { .. } | EventKind::CourseChanged { .. } => {
                continue;
            }
        };
        let now = time(ev.at);
        for w in words {
            let card = cards.remove(&w.word_id).unwrap_or_else(|| Card {
                due: now,
                last_review: now,
                ..Card::default()
            });
            let rating = if w.correct { Rating::Good } else { Rating::Again };
            let next = fsrs.next(card, now, rating).card;
            cards.insert(w.word_id.clone(), next);
        }
    }
    cards
}

/// Word IDs due for review at `now_ms`, most overdue first.
pub fn due_words(cards: &HashMap<String, Card>, now_ms: i64) -> Vec<String> {
    let now = time(now_ms);
    let mut due: Vec<(&String, &Card)> = cards.iter().filter(|(_, c)| c.due <= now).collect();
    due.sort_by(|a, b| a.1.due.cmp(&b.1.due).then_with(|| a.0.cmp(b.0)));
    due.into_iter().map(|(id, _)| id.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(at: i64, words: &[(&str, bool)]) -> Event {
        Event {
            id: at.to_string(),
            at,
            tz_offset_min: 0,
            kind: EventKind::PracticeCompleted {
                correct: 0,
                total: 0,
                words: words
                    .iter()
                    .map(|(w, c)| WordResult {
                        word_id: w.to_string(),
                        correct: *c,
                    })
                    .collect(),
            },
        }
    }

    #[test]
    fn wrong_words_come_back_sooner() {
        let t0 = 1_796_126_400_000;
        let c = cards(&[ev(t0, &[("es.a", true), ("es.b", false)])]);
        assert!(c["es.b"].due < c["es.a"].due);
        // Neither is due immediately, both are due within a week.
        assert!(due_words(&c, t0).is_empty());
        let week = t0 + 7 * 86_400_000;
        assert_eq!(due_words(&c, week), vec!["es.b".to_string(), "es.a".to_string()]);
    }
}
