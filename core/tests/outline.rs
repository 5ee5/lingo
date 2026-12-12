//! Validates the authored course outline under `outline/es/a1/`.

use lingo_core::outline::{Course, Unit, WORDS_PER_LESSON};
use lingo_core::Lang;
use std::fs;
use std::path::Path;

#[test]
fn spanish_a1_outline_is_valid() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../outline/es/a1");
    let mut paths: Vec<_> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no unit files in {}", dir.display());

    let mut errors = Vec::new();
    let mut units = Vec::new();
    for path in &paths {
        let text = fs::read_to_string(path).unwrap();
        let unit: Unit = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        if !unit.words.len().is_multiple_of(WORDS_PER_LESSON) {
            errors.push(format!(
                "{}: {} words is not a multiple of {WORDS_PER_LESSON}",
                unit.id,
                unit.words.len()
            ));
        }
        units.push(unit);
    }

    let course = Course::from_units(Lang::Es, units);
    errors.extend(course.validate());
    assert!(errors.is_empty(), "outline errors:\n{}", errors.join("\n"));
}
