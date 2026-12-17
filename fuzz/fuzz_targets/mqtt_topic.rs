#![no_main]

use crabode_mqtt::fuzzing::{is_valid_filter, is_valid_topic, matches};
use libfuzzer_sys::fuzz_target;

fn reference_topic(topic: &str) -> bool {
    !topic.is_empty() && topic.len() <= 65_535 && !topic.contains(['+', '#', '\0'])
}

fn reference_filter(filter: &str) -> bool {
    if filter.is_empty() || filter.len() > 65_535 || filter.contains('\0') {
        return false;
    }
    let levels: Vec<&str> = filter.split('/').collect();
    levels.iter().enumerate().all(|(index, level)| {
        (!level.contains('#') || (*level == "#" && index + 1 == levels.len()))
            && (!level.contains('+') || *level == "+")
    })
}

fn reference(filter: &str, topic: &str) -> bool {
    let first = |text: &str| text.split('/').next().unwrap_or_default().to_owned();
    if topic.starts_with('$') && matches!(first(filter).as_str(), "+" | "#") {
        return false;
    }
    let filter: Vec<&str> = filter.split('/').collect();
    let topic: Vec<&str> = topic.split('/').collect();
    for (index, level) in filter.iter().enumerate() {
        if *level == "#" {
            return index <= topic.len();
        }
        match topic.get(index) {
            Some(actual) if *level == "+" || level == actual => {}
            _ => return false,
        }
    }
    filter.len() == topic.len()
}

fuzz_target!(|input: &str| {
    let (filter, topic) = input.split_once('\n').unwrap_or((input, ""));
    let valid_filter = is_valid_filter(filter);
    let valid_topic = is_valid_topic(topic);
    assert_eq!(valid_topic, reference_topic(topic));
    assert_eq!(valid_filter, reference_filter(filter));
    if valid_topic {
        assert!(is_valid_filter(topic));
        assert!(matches(topic, topic));
    }
    if valid_filter && valid_topic {
        assert_eq!(matches(filter, topic), reference(filter, topic));
    }
    drop(matches(filter, topic));
});
