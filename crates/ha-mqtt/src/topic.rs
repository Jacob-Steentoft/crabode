//! Topic names and topic filters: what is valid, and which filter matches which topic.

/// The longest topic or filter the protocol can carry, in bytes.
const MAX_LEN: usize = 65_535;

/// Whether `topic` can be published to: not empty, no wildcards, no NUL.
pub(crate) fn is_valid_topic(topic: &str) -> bool {
    !topic.is_empty() && topic.len() <= MAX_LEN && !topic.contains(['+', '#', '\0'])
}

/// Whether `filter` can be subscribed to: `+` is a whole level, `#` is a whole level and
/// the last one.
pub(crate) fn is_valid_filter(filter: &str) -> bool {
    if filter.is_empty() || filter.len() > MAX_LEN || filter.contains('\0') {
        return false;
    }
    let mut levels = filter.split('/').peekable();
    while let Some(level) = levels.next() {
        if level.contains('#') && (level != "#" || levels.peek().is_some()) {
            return false;
        }
        if level.contains('+') && level != "+" {
            return false;
        }
    }
    true
}

/// Whether a message on `topic` is for a subscription to `filter`. Both are assumed valid.
///
/// `#` also matches the parent (`a/#` matches `a`), and a filter that starts with a
/// wildcard does not match topics that start with `$` (`$SYS/..`).
pub(crate) fn matches(filter: &str, topic: &str) -> bool {
    if topic.starts_with('$') && (filter.starts_with('+') || filter.starts_with('#')) {
        return false;
    }
    let mut filter = filter.split('/');
    let mut topic = topic.split('/');
    loop {
        match (filter.next(), topic.next()) {
            (Some("#"), _) => return true,
            (Some("+"), Some(_)) => {}
            (Some(wanted), Some(level)) if wanted == level => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_topics() {
        assert!(is_valid_topic("porch/light/state"));
        assert!(is_valid_topic("/"));
        assert!(is_valid_topic("$SYS/uptime"));
        assert!(!is_valid_topic(""));
        assert!(!is_valid_topic("porch/+/state"));
        assert!(!is_valid_topic("porch/#"));
        assert!(!is_valid_topic("a\0b"));
        assert!(!is_valid_topic(&"x".repeat(65_536)));
    }

    #[test]
    fn valid_filters() {
        for good in [
            "a", "a/b", "+", "#", "a/+", "a/+/c", "+/+", "a/#", "/", "/#", "+/#",
        ] {
            assert!(is_valid_filter(good), "{good}");
        }
        for bad in ["", "a/#/c", "a#", "#a", "a+", "+a/b", "a/b+", "##", "a/\0"] {
            assert!(!is_valid_filter(bad), "{bad}");
        }
    }

    #[test]
    fn exact_and_levels() {
        assert!(matches("a/b", "a/b"));
        assert!(!matches("a/b", "a/c"));
        assert!(!matches("a/b", "a/b/c"));
        assert!(!matches("a/b/c", "a/b"));
        assert!(matches("a//b", "a//b"));
    }

    #[test]
    fn plus_matches_exactly_one_level() {
        assert!(matches("a/+/c", "a/b/c"));
        assert!(matches("a/+/c", "a//c"));
        assert!(!matches("a/+/c", "a/b/d"));
        assert!(!matches("a/+", "a"));
        assert!(!matches("a/+", "a/b/c"));
        assert!(matches("+/+", "/finance"));
        assert!(matches("+", "a"));
        assert!(!matches("+", "a/b"));
    }

    #[test]
    fn hash_matches_the_rest_and_the_parent() {
        assert!(matches("#", "a"));
        assert!(matches("#", "a/b/c"));
        assert!(matches("a/#", "a"));
        assert!(matches("a/#", "a/b"));
        assert!(matches("a/#", "a/b/c"));
        assert!(!matches("a/#", "b/c"));
        assert!(!matches("a/#", "ab"));
    }

    #[test]
    fn dollar_topics_need_an_explicit_filter() {
        assert!(!matches("#", "$SYS/a"));
        assert!(!matches("+/a", "$SYS/a"));
        assert!(matches("$SYS/#", "$SYS/a"));
        assert!(matches("$SYS/+", "$SYS/a"));
    }
}
