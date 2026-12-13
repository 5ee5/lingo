//! Validates every authored course outline under `outline/<lang>/<level>/`.

use lingo_core::Lang;
use lingo_core::outline::{Course, Unit, WORDS_PER_LESSON};
use std::fs;
use std::path::Path;

fn load(lang: Lang) -> Vec<Unit> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../outline")
        .join(lang.code());
    let mut levels: Vec<_> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    levels.sort();
    let mut units = Vec::new();
    for level in levels {
        let mut paths: Vec<_> = fs::read_dir(&level)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
            .collect();
        paths.sort();
        for path in paths {
            let text = fs::read_to_string(&path).unwrap();
            units.push(serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display())));
        }
    }
    units
}

#[test]
fn outlines_are_valid() {
    for lang in Lang::ALL {
        let units = load(lang);
        assert!(units.len() >= 40, "{lang}: only {} units", units.len());
        let mut errors: Vec<String> = units
            .iter()
            .filter(|u| !u.words.len().is_multiple_of(WORDS_PER_LESSON))
            .map(|u| {
                format!(
                    "{}: {} words is not a multiple of {WORDS_PER_LESSON}",
                    u.id,
                    u.words.len()
                )
            })
            .collect();
        let course = Course::from_units(lang, units);
        errors.extend(course.validate());
        // Levels run in order: no A1 unit after an A2 one.
        for pair in course.units.windows(2) {
            if pair[1].level < pair[0].level {
                errors.push(format!(
                    "{} comes after {} but is a lower level",
                    pair[1].id, pair[0].id
                ));
            }
        }
        assert!(errors.is_empty(), "{lang} outline errors:\n{}", errors.join("\n"));
    }
}
