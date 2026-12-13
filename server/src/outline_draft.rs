//! `lingo-server draft-outline LANG LEVEL UNITS WORDS_PER_UNIT`: drafts one
//! level of a course outline with Claude, for review and hand editing.
//!
//! One call plans the level (unit titles, topics, grammar), continuing from
//! the levels already in `outline/<lang>/`. Then each unit's vocabulary is
//! drafted in order, with every word already in the course passed in so
//! nothing is taught twice. Files are written to
//! `outline/<lang>/<level>/unit-NN.json` and the whole course is validated.

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context, bail};
use lingo_core::Lang;
use lingo_core::lang::Level;
use lingo_core::outline::{Course, Unit, WORDS_PER_LESSON, Word};
use serde::Deserialize;
use serde_json::json;

use crate::content::load_courses;
use crate::llm::{Llm, Request};

const ATTEMPTS: usize = 4;

#[derive(Deserialize)]
struct Plan {
    units: Vec<PlannedUnit>,
}

#[derive(Deserialize, Clone)]
struct PlannedUnit {
    title: String,
    topic: String,
    grammar: Vec<String>,
}

#[derive(Deserialize)]
struct Vocab {
    words: Vec<DraftWord>,
}

#[derive(Deserialize)]
struct DraftWord {
    text: String,
    en: String,
    pos: String,
}

fn parse_level(s: &str) -> anyhow::Result<Level> {
    Ok(match s.to_ascii_uppercase().as_str() {
        "A1" => Level::A1,
        "A2" => Level::A2,
        "B1" => Level::B1,
        "B2" => Level::B2,
        _ => bail!("unknown level {s}: use A1, A2, B1 or B2"),
    })
}

fn variety(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Latin American Spanish (Mexican standard: ustedes, not vosotros; Latin American vocabulary)",
        Lang::Fr => "the French of France",
    }
}

fn system(lang: Lang) -> String {
    format!(
        "You are a language-course author writing the outline of a course in {} for adult English speakers, \
         following the CEFR. The outline fixes, unit by unit, the topic, the grammar and the exact vocabulary taught; \
         lessons are written from it later. Choose the most useful, frequent words for each level, with standard \
         dictionary forms, and natural English glosses.",
        variety(lang)
    )
}

/// The articles that may lead a noun's text, stripped when making ids.
fn articles(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Es => &["el ", "la ", "los ", "las ", "un ", "una "],
        Lang::Fr => &["le ", "la ", "les ", "l'", "l’", "un ", "une "],
    }
}

fn slug(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let ascii: String = s.nfkd().filter(char::is_ascii).collect::<String>().to_lowercase();
    let mut out = String::new();
    for c in ascii.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    out.trim_end_matches('_').to_string()
}

/// A stable id for a word: `es.idioma` for "el idioma"; a homograph gets its
/// gloss added (`es.tu_your`). None if no free id can be made.
fn word_id(lang: Lang, text: &str, en: &str, taken: &HashSet<String>) -> Option<String> {
    let lower = text.trim().to_lowercase();
    let bare = articles(lang)
        .iter()
        .find_map(|a| lower.strip_prefix(a))
        .unwrap_or(&lower);
    let base = slug(bare);
    if base.is_empty() {
        return None;
    }
    let gloss = slug(en.split([',', ';', '(']).next().unwrap_or(en).trim_start_matches("to "));
    [
        format!("{}.{base}", lang.code()),
        format!("{}.{base}_{gloss}", lang.code()),
    ]
    .into_iter()
    .find(|id| !taken.contains(id) && !id.ends_with('_'))
}

fn plan_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["units"],
        "properties": {
            "units": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["title", "topic", "grammar"],
                    "properties": {
                        "title": {"type": "string"},
                        "topic": {"type": "string"},
                        "grammar": {"type": "array", "items": {"type": "string"}}
                    }
                }
            }
        }
    })
}

fn vocab_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["words"],
        "properties": {
            "words": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["text", "en", "pos"],
                    "properties": {
                        "text": {"type": "string"},
                        "en": {"type": "string"},
                        "pos": {
                            "type": "string",
                            "enum": ["noun", "verb", "adjective", "adverb", "pronoun", "preposition", "conjunction",
                                     "determiner", "number", "interjection", "phrase"]
                        }
                    }
                }
            }
        }
    })
}

fn earlier_units(course: Option<&Course>) -> String {
    let Some(course) = course else {
        return "(none: this is the start of the course)".into();
    };
    course
        .units
        .iter()
        .map(|u| {
            format!(
                "- {} {}: {} — {}. Grammar: {}",
                u.level,
                u.index,
                u.title,
                u.topic,
                u.grammar.join("; ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn plan_prompt(lang: Lang, level: Level, count: usize, words: usize, course: Option<&Course>) -> String {
    format!(
        "Plan CEFR level {level} of the {name} course: exactly {count} units, each teaching {words} new words.\n\n\
         Units already in the course, in order:\n{earlier}\n\n\
         Continue from them without repeating their topics or grammar: together the units should cover what a learner \
         needs to reach {level}, in a sensible teaching order (each unit's grammar can rely on the earlier units'). \
         For each unit give:\n\
         - title: short and friendly, in English (e.g. \"At the market\")\n\
         - topic: one line in English listing the situations and themes covered\n\
         - grammar: 2 to 5 short points, in English with {name} examples, taught in that unit",
        name = lang.name(),
        earlier = earlier_units(course),
    )
}

fn vocab_prompt(
    lang: Lang,
    level: Level,
    unit: &PlannedUnit,
    words: usize,
    known: &[String],
    avoid: &[String],
    previous: Option<&str>,
) -> String {
    let lessons = words / WORDS_PER_LESSON;
    let noun_rule = match lang {
        Lang::Es => {
            "Nouns take their definite article (\"el idioma\", \"la ciudad\"); give both forms as separate words only when they are common (el amigo / la amiga)."
        }
        Lang::Fr => {
            "Nouns take their definite article (\"le livre\", \"la ville\", \"l'école\"); where the article is l' or les, add the gender in the gloss: \"school (f)\"."
        }
    };
    let mut p = format!(
        "Choose the vocabulary for this CEFR {level} unit of the {name} course.\n\
         Unit: {title}\nTopic: {topic}\nGrammar: {grammar}\n\n\
         Give exactly {total} words or short fixed phrases, new to the learner, that fit the topic and grammar and are \
         right for {level}. They are taught {per} per lesson in the order you give, over {lessons} lessons, so order \
         them in groups of {per} that belong together, easiest groups first.\n\
         - text: the {name} dictionary form. {noun_rule} Verbs in the infinitive. Adjectives in the masculine singular.\n\
         - en: a short English gloss (\"to eat\", \"the city\" without \"the\" is fine: \"city\"). If the text could be \
         confused with a word already known, make the gloss tell them apart.\n\
         - pos: part of speech; use \"phrase\" for multi-word expressions.\n\n\
         The learner already knows these words; do not repeat any of them, even with another article or form:\n{known}",
        name = lang.name(),
        title = unit.title,
        topic = unit.topic,
        grammar = unit.grammar.join("; "),
        total = words + WORDS_PER_LESSON,
        per = WORDS_PER_LESSON,
        known = if known.is_empty() {
            "(none yet)".to_string()
        } else {
            known.join(", ")
        },
    );
    if !avoid.is_empty() {
        p.push_str(&format!(
            "\n\nAlso avoid these, which were already rejected: {}",
            avoid.join(", ")
        ));
    }
    if let Some(prev) = previous {
        p.push_str(&format!("\n\nThe previous attempt was rejected: {prev}"));
    }
    p
}

/// Words with the same bare text (no article, lowercase), to catch repeats.
fn bare(lang: Lang, text: &str) -> String {
    let lower = text.trim().to_lowercase();
    let b = articles(lang)
        .iter()
        .find_map(|a| lower.strip_prefix(a))
        .unwrap_or(&lower);
    slug(b)
}

pub async fn run(llm: &Llm, outline_dir: &Path, args: &[&str]) -> anyhow::Result<()> {
    let [lang, level, units, words] = args else {
        bail!("usage: lingo-server draft-outline LANG LEVEL UNITS WORDS_PER_UNIT");
    };
    let lang: Lang = lang.parse().map_err(|_| anyhow::anyhow!("unknown language {lang}"))?;
    let level = parse_level(level)?;
    let count: usize = units.parse().context("UNITS must be a number")?;
    let words: usize = words.parse().context("WORDS_PER_UNIT must be a number")?;
    if words == 0 || !words.is_multiple_of(WORDS_PER_LESSON) {
        bail!("WORDS_PER_UNIT must be a multiple of {WORDS_PER_LESSON}");
    }
    let dir = outline_dir.join(lang.code()).join(level.code().to_lowercase());
    if dir.read_dir().is_ok_and(|mut d| d.next().is_some()) {
        bail!(
            "{} already has files; move them away to redraft the level",
            dir.display()
        );
    }
    let courses = load_courses(outline_dir)?;
    let course = courses.get(&lang);
    if let Some(c) = course
        && c.units.iter().any(|u| u.level >= level)
    {
        bail!("the {lang} course already has units at {level} or above");
    }

    let mut taken_ids: HashSet<String> = HashSet::new();
    let mut taken_bare: HashSet<String> = HashSet::new();
    let mut known: Vec<String> = Vec::new();
    for u in course.map(|c| c.units.as_slice()).unwrap_or_default() {
        for w in &u.words {
            taken_ids.insert(w.id.clone());
            taken_bare.insert(bare(lang, &w.text));
            known.push(w.text.clone());
        }
    }
    let first_index = course.map_or(0, |c| c.units.len()) as u32 + 1;

    eprintln!("planning {lang} {level}: {count} units of {words} words…");
    let sys = system(lang);
    let plan: Plan = llm
        .structured(Request {
            purpose: "outline",
            user_id: None,
            effort: "high",
            system: &sys,
            prompt: plan_prompt(lang, level, count, words, course),
            schema: plan_schema(),
            max_tokens: 32000,
        })
        .await?;
    if plan.units.len() != count {
        bail!("the plan has {} units, not {count}", plan.units.len());
    }

    std::fs::create_dir_all(&dir)?;
    let mut drafted: Vec<Unit> = Vec::new();
    for (i, planned) in plan.units.iter().enumerate() {
        let n = i + 1;
        let id = format!("{}-{}-{n:02}", lang.code(), level.code().to_lowercase());
        let mut chosen: Vec<Word> = Vec::new();
        let mut avoid: Vec<String> = Vec::new();
        let mut problem: Option<String> = None;
        for attempt in 1..=ATTEMPTS {
            let vocab: Vocab = llm
                .structured(Request {
                    purpose: "outline",
                    user_id: None,
                    effort: "medium",
                    system: &sys,
                    prompt: vocab_prompt(lang, level, planned, words, &known, &avoid, problem.as_deref()),
                    schema: vocab_schema(),
                    max_tokens: 32000,
                })
                .await?;
            chosen.clear();
            let mut ids = taken_ids.clone();
            let mut bares = taken_bare.clone();
            let mut repeats = Vec::new();
            for w in vocab.words {
                if chosen.len() == words {
                    break;
                }
                let (text, en) = (w.text.trim().to_string(), w.en.trim().to_string());
                if text.is_empty() || en.is_empty() {
                    continue;
                }
                let b = bare(lang, &text);
                let Some(wid) = word_id(lang, &text, &en, &ids).filter(|_| !bares.contains(&b)) else {
                    repeats.push(text);
                    continue;
                };
                ids.insert(wid.clone());
                bares.insert(b);
                chosen.push(Word {
                    id: wid,
                    text,
                    en,
                    pos: w.pos,
                });
            }
            if chosen.len() == words {
                break;
            }
            problem = Some(format!(
                "after removing {} words the learner already knows, only {} of the {words} needed were left",
                repeats.len(),
                chosen.len()
            ));
            eprintln!("  {id} attempt {attempt}: {}", problem.as_deref().unwrap_or_default());
            avoid.extend(repeats);
        }
        if chosen.len() != words {
            bail!("{id}: couldn't draft {words} new words");
        }
        for w in &chosen {
            taken_ids.insert(w.id.clone());
            taken_bare.insert(bare(lang, &w.text));
            known.push(w.text.clone());
        }
        let unit = Unit {
            id: id.clone(),
            lang,
            level,
            index: first_index + i as u32,
            title: planned.title.trim().to_string(),
            topic: planned.topic.trim().to_string(),
            grammar: planned.grammar.iter().map(|g| g.trim().to_string()).collect(),
            words: chosen,
        };
        let path = dir.join(format!("unit-{n:02}.json"));
        std::fs::write(&path, serde_json::to_string_pretty(&unit)? + "\n")?;
        eprintln!("  wrote {} ({}: {})", path.display(), unit.title, unit.words.len());
        drafted.push(unit);
    }

    let mut units = course.map(|c| c.units.clone()).unwrap_or_default();
    units.extend(drafted);
    let errors = Course::from_units(lang, units).validate();
    if !errors.is_empty() {
        bail!("the drafted outline has problems:\n  {}", errors.join("\n  "));
    }
    eprintln!("done: review the files in {} before committing", dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        let mut taken = HashSet::new();
        assert_eq!(
            word_id(Lang::Es, "el idioma", "language", &taken).as_deref(),
            Some("es.idioma")
        );
        assert_eq!(
            word_id(Lang::Fr, "l'école", "school (f)", &taken).as_deref(),
            Some("fr.ecole")
        );
        assert_eq!(
            word_id(Lang::Es, "buenos días", "good morning", &taken).as_deref(),
            Some("es.buenos_dias")
        );
        taken.insert("es.tu".to_string());
        assert_eq!(
            word_id(Lang::Es, "tu", "your (informal)", &taken).as_deref(),
            Some("es.tu_your")
        );
        assert_eq!(word_id(Lang::Fr, "être", "to be", &taken).as_deref(), Some("fr.etre"));
        assert_eq!(bare(Lang::Fr, "la voiture"), bare(Lang::Fr, "voiture"));
    }
}
