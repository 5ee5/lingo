//! Comparing app versions ("0.3.0", or release tags like "v0.3.0").

/// The numeric parts of a version, ignoring a leading "v" and anything after
/// a "-" or "+" (pre-release or build labels). None if it isn't a version.
fn parts(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().trim_start_matches('v');
    let v = v.split(['-', '+']).next()?;
    v.split('.').map(|p| p.parse().ok()).collect()
}

/// Whether `candidate` is a later version than `current`. False when either
/// isn't a version, so a malformed tag never prompts an update.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (Some(mut a), Some(mut b)) = (parts(candidate), parts(current)) else {
        return false;
    };
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a > b
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn compares_numerically() {
        assert!(is_newer("v0.3.0", "0.2.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.99.0"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("0.2", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
    }

    #[test]
    fn ignores_labels_and_junk() {
        assert!(is_newer("v0.3.0-beta", "0.2.0"));
        assert!(!is_newer("latest", "0.2.0"));
        assert!(!is_newer("v0.3.0", ""));
    }
}
