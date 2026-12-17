//! XP, daily goal, streak, freezes and stats, computed from the event log.

use crate::Lang;
use crate::events::{Event, EventKind, local_day};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const XP_LESSON: u32 = 20;
pub const XP_LESSON_REPEAT: u32 = 5;
pub const XP_PRACTICE: u32 = 10;
pub const XP_STORY: u32 = 20;
pub const XP_STORY_REPEAT: u32 = 5;
pub const XP_SKIP_TEST: u32 = 50;
pub const COMBO_STEP: u32 = 3;
pub const COMBO_MAX_BONUS: u32 = 5;
pub const DEFAULT_GOAL: u32 = 20;
pub const GOAL_CHOICES: [u32; 4] = [10, 20, 30, 50];
pub const FREEZE_EVERY_DAYS: u32 = 7;
pub const MAX_FREEZES: u32 = 2;

/// +1 XP per 3 consecutive correct answers, at most +5.
pub fn combo_bonus(max_combo: u32) -> u32 {
    (max_combo / COMBO_STEP).min(COMBO_MAX_BONUS)
}

/// XP for finishing a lesson.
pub fn lesson_xp(max_combo: u32, repeat: bool) -> u32 {
    if repeat {
        XP_LESSON_REPEAT
    } else {
        XP_LESSON + combo_bonus(max_combo)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct DayXp {
    /// ISO date, e.g. 2026-12-12.
    pub date: String,
    pub xp: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Progress {
    pub total_xp: u32,
    pub daily_goal: u32,
    pub today_xp: u32,
    /// Current streak in days (includes today if a lesson was done today).
    pub streak: u32,
    /// Whether today already counts towards the streak.
    pub streak_today: bool,
    pub freezes: u32,
    /// Missed days a freeze covered in the current streak, as days ago
    /// (1 = yesterday, 2 = the day before), newest first. Only the last two days.
    #[serde(default)]
    pub freezes_used: Vec<u32>,
    pub longest_streak: u32,
    pub best_day_xp: u32,
    /// The last 7 local days, oldest first, ending today.
    pub week: Vec<DayXp>,
    /// Completed lesson indexes per unit.
    pub completed: BTreeMap<String, BTreeSet<u32>>,
    /// Units whose story has been read.
    #[serde(default)]
    pub stories: BTreeSet<String>,
    /// The course last chosen (None = never chosen).
    #[serde(default)]
    pub course: Option<Lang>,
}

impl Progress {
    pub fn is_completed(&self, unit_id: &str, index: u32) -> bool {
        self.completed.get(unit_id).is_some_and(|s| s.contains(&index))
    }

    pub fn completed_in_unit(&self, unit_id: &str) -> u32 {
        self.completed.get(unit_id).map_or(0, |s| s.len() as u32)
    }
}

/// Recompute progress from events. `now_ms` and `tz_offset_min` define "today".
pub fn compute(events: &[Event], now_ms: i64, tz_offset_min: i32) -> Progress {
    let mut events: Vec<&Event> = events.iter().collect();
    events.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));

    let today = local_day(now_ms, tz_offset_min);
    let mut p = Progress {
        daily_goal: DEFAULT_GOAL,
        ..Default::default()
    };
    let mut xp_by_day: BTreeMap<i64, u32> = BTreeMap::new();
    let mut active_days: BTreeSet<i64> = BTreeSet::new();

    for ev in events {
        let day = ev.local_day();
        let xp = match &ev.kind {
            EventKind::LessonCompleted {
                unit_id,
                lesson_index,
                max_combo,
                ..
            } => {
                active_days.insert(day);
                let done = p.completed.entry(unit_id.clone()).or_default();
                let repeat = !done.insert(*lesson_index);
                lesson_xp(*max_combo, repeat)
            }
            EventKind::PracticeCompleted { .. } => {
                active_days.insert(day);
                XP_PRACTICE
            }
            EventKind::GoalChanged { xp } => {
                p.daily_goal = *xp;
                0
            }
            EventKind::SkipTestPassed { units, .. } => {
                active_days.insert(day);
                for u in units {
                    p.completed.entry(u.unit_id.clone()).or_default().extend(0..u.lessons);
                }
                XP_SKIP_TEST
            }
            EventKind::StoryCompleted { unit_id, .. } => {
                active_days.insert(day);
                if p.stories.insert(unit_id.clone()) {
                    XP_STORY
                } else {
                    XP_STORY_REPEAT
                }
            }
            EventKind::CourseChanged { lang } => {
                p.course = Some(*lang);
                0
            }
        };
        p.total_xp += xp;
        *xp_by_day.entry(day).or_default() += xp;
    }

    // Streak with automatic freezes.
    if let Some(&first) = active_days.first() {
        let mut streak = 0u32;
        let mut freezes = 0u32;
        let mut longest = 0u32;
        let mut frozen: Vec<i64> = Vec::new();
        for day in first..=today {
            if active_days.contains(&day) {
                streak += 1;
                if streak.is_multiple_of(FREEZE_EVERY_DAYS) {
                    freezes = (freezes + 1).min(MAX_FREEZES);
                }
            } else if day == today {
                // Today isn't over yet.
            } else if freezes > 0 && streak > 0 {
                freezes -= 1;
                frozen.push(day);
            } else {
                streak = 0;
                frozen.clear();
            }
            longest = longest.max(streak);
        }
        p.streak = streak;
        p.freezes = freezes;
        p.freezes_used = frozen
            .iter()
            .rev()
            .map(|d| (today - d) as u32)
            .take_while(|&ago| ago <= 2)
            .collect();
        p.longest_streak = longest;
    }
    p.streak_today = active_days.contains(&today);
    p.today_xp = xp_by_day.get(&today).copied().unwrap_or(0);
    p.best_day_xp = xp_by_day.values().copied().max().unwrap_or(0);
    p.week = (today - 6..=today)
        .map(|d| DayXp {
            date: iso_date(d),
            xp: xp_by_day.get(&d).copied().unwrap_or(0),
        })
        .collect();
    p
}

/// Day number since 1970-01-01 to an ISO date string.
pub fn iso_date(day: i64) -> String {
    chrono::DateTime::from_timestamp(day * 86_400, 0)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;
    // 2026-12-01 12:00 UTC
    const BASE: i64 = 1_796_126_400_000;

    fn lesson(day: i64, unit: &str, idx: u32, combo: u32) -> Event {
        Event {
            id: format!("{day}-{unit}-{idx}-{combo}"),
            at: BASE + day * DAY,
            tz_offset_min: 0,
            kind: EventKind::LessonCompleted {
                unit_id: unit.into(),
                lesson_index: idx,
                correct: 10,
                total: 12,
                max_combo: combo,
                words: vec![],
            },
        }
    }

    #[test]
    fn xp_rules() {
        assert_eq!(lesson_xp(0, false), 20);
        assert_eq!(lesson_xp(2, false), 20);
        assert_eq!(lesson_xp(3, false), 21);
        assert_eq!(lesson_xp(14, false), 24);
        assert_eq!(lesson_xp(40, false), 25);
        assert_eq!(lesson_xp(40, true), 5);
    }

    #[test]
    fn repeat_lesson_gives_less_xp() {
        let evs = vec![lesson(0, "es-a1-01", 0, 0), lesson(0, "es-a1-01", 0, 9)];
        let p = compute(&evs, BASE, 0);
        assert_eq!(p.total_xp, 25);
        assert_eq!(p.today_xp, 25);
        assert!(p.is_completed("es-a1-01", 0));
    }

    #[test]
    fn streak_counts_consecutive_days_and_today_pending() {
        let evs: Vec<_> = (0..3).map(|d| lesson(d, "u", d as u32, 0)).collect();
        let p = compute(&evs, BASE + 2 * DAY, 0);
        assert_eq!(p.streak, 3);
        assert!(p.streak_today);
        // Next day, nothing done yet: streak still 3, not today.
        let p = compute(&evs, BASE + 3 * DAY, 0);
        assert_eq!(p.streak, 3);
        assert!(!p.streak_today);
        // A whole day missed without freezes: reset.
        let p = compute(&evs, BASE + 4 * DAY, 0);
        assert_eq!(p.streak, 0);
        assert_eq!(p.longest_streak, 3);
    }

    #[test]
    fn freezes_earned_and_used() {
        let mut evs: Vec<_> = (0..7).map(|d| lesson(d, "u", d as u32, 0)).collect();
        let p = compute(&evs, BASE + 6 * DAY, 0);
        assert_eq!((p.streak, p.freezes), (7, 1));
        // Miss day 7, come back day 8: freeze used, streak continues.
        evs.push(lesson(8, "u", 8, 0));
        let p = compute(&evs, BASE + 8 * DAY, 0);
        assert_eq!((p.streak, p.freezes), (8, 0));
        assert_eq!(p.freezes_used, vec![1]);
        // A day later the freeze was the day before yesterday.
        let p = compute(&evs, BASE + 9 * DAY, 0);
        assert_eq!(p.freezes_used, vec![2]);
        // Older than that, it's no longer news.
        evs.push(lesson(9, "u", 9, 0));
        let p = compute(&evs, BASE + 10 * DAY, 0);
        assert!(p.freezes_used.is_empty());
    }

    #[test]
    fn freezes_used_on_two_missed_days() {
        let mut evs: Vec<_> = (0..14).map(|d| lesson(d, "u", d as u32, 0)).collect();
        // Days 14 and 15 missed, today is day 16 and nothing done yet.
        let p = compute(&evs, BASE + 16 * DAY, 0);
        assert_eq!((p.streak, p.freezes, p.freezes_used.clone()), (14, 0, vec![1, 2]));
        // A third missed day resets the streak and forgets the freezes.
        evs.push(lesson(18, "u", 18, 0));
        let p = compute(&evs, BASE + 18 * DAY, 0);
        assert_eq!(p.streak, 1);
        assert!(p.freezes_used.is_empty());
    }

    #[test]
    fn freezes_capped_at_two() {
        let evs: Vec<_> = (0..28).map(|d| lesson(d, "u", d as u32, 0)).collect();
        let p = compute(&evs, BASE + 27 * DAY, 0);
        assert_eq!(p.freezes, 2);
    }

    #[test]
    fn goal_and_week() {
        let mut evs = vec![lesson(0, "u", 0, 0)];
        evs.push(Event {
            id: "g".into(),
            at: BASE,
            tz_offset_min: 0,
            kind: EventKind::GoalChanged { xp: 30 },
        });
        let p = compute(&evs, BASE + DAY, 0);
        assert_eq!(p.daily_goal, 30);
        assert_eq!(p.week.len(), 7);
        assert_eq!(p.week[5].xp, 20);
        assert_eq!(p.week[6].xp, 0);
        assert_eq!(p.week[6].date, "2026-12-02");
    }

    #[test]
    fn skip_test_completes_units_and_story_xp() {
        use crate::events::SkippedUnit;
        let at = |id: &str, kind| Event {
            id: id.into(),
            at: BASE,
            tz_offset_min: 0,
            kind,
        };
        let evs = vec![
            at(
                "s",
                EventKind::SkipTestPassed {
                    units: vec![
                        SkippedUnit {
                            unit_id: "a".into(),
                            lessons: 3,
                        },
                        SkippedUnit {
                            unit_id: "b".into(),
                            lessons: 2,
                        },
                    ],
                    correct: 9,
                    total: 10,
                    words: vec![],
                },
            ),
            at(
                "t1",
                EventKind::StoryCompleted {
                    unit_id: "a".into(),
                    correct: 3,
                    total: 4,
                },
            ),
            at(
                "t2",
                EventKind::StoryCompleted {
                    unit_id: "a".into(),
                    correct: 4,
                    total: 4,
                },
            ),
            at("c", EventKind::CourseChanged { lang: Lang::Fr }),
        ];
        let p = compute(&evs, BASE, 0);
        assert_eq!(p.total_xp, 50 + 20 + 5);
        assert_eq!(p.completed_in_unit("a"), 3);
        assert!(p.is_completed("b", 1));
        assert!(p.stories.contains("a"));
        assert_eq!(p.course, Some(Lang::Fr));
        assert!(p.streak_today);
    }

    #[test]
    fn timezone_shifts_day_boundary() {
        // 23:30 UTC on day 0 is already day 1 in UTC+2.
        let mut ev = lesson(0, "u", 0, 0);
        ev.at = BASE + 11 * 3_600_000 + 30 * 60_000;
        ev.tz_offset_min = 120;
        let p = compute(&[ev], BASE + DAY, 120);
        assert!(p.streak_today);
    }
}
