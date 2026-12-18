//! The `supported_features` flags of each domain, by name: the runtime's
//! `crabode_runtime::features::DOMAINS`, kept here so that this library does not depend on the
//! runtime. A test holds the two together.

/// The flags of one domain, as their bit and their name.
type Flags = &'static [(u64, &'static str)];

/// Every domain the runtime has flags for: its id, the name of its type in `features`, and the
/// flags as their bit and their name.
pub(super) const FEATURES: &[(&str, &str, Flags)] = &[
    (
        "ai_task",
        "AiTaskFeatures",
        &[
            (1, "GENERATE_DATA"),
            (2, "SUPPORT_ATTACHMENTS"),
            (4, "GENERATE_IMAGE"),
            (8, "EVALUATE"),
        ],
    ),
    (
        "alarm_control_panel",
        "AlarmControlPanelFeatures",
        &[
            (1, "ARM_HOME"),
            (2, "ARM_AWAY"),
            (4, "ARM_NIGHT"),
            (8, "TRIGGER"),
            (16, "ARM_CUSTOM_BYPASS"),
            (32, "ARM_VACATION"),
        ],
    ),
    (
        "assist_satellite",
        "AssistSatelliteFeatures",
        &[(1, "ANNOUNCE"), (2, "START_CONVERSATION")],
    ),
    (
        "calendar",
        "CalendarFeatures",
        &[
            (1, "CREATE_EVENT"),
            (2, "DELETE_EVENT"),
            (4, "UPDATE_EVENT"),
        ],
    ),
    ("camera", "CameraFeatures", &[(1, "ON_OFF"), (2, "STREAM")]),
    (
        "climate",
        "ClimateFeatures",
        &[
            (1, "TARGET_TEMPERATURE"),
            (2, "TARGET_TEMPERATURE_RANGE"),
            (4, "TARGET_HUMIDITY"),
            (8, "FAN_MODE"),
            (16, "PRESET_MODE"),
            (32, "SWING_MODE"),
            (128, "TURN_OFF"),
            (256, "TURN_ON"),
            (512, "SWING_HORIZONTAL_MODE"),
        ],
    ),
    ("conversation", "ConversationFeatures", &[(1, "CONTROL")]),
    (
        "cover",
        "CoverFeatures",
        &[
            (1, "OPEN"),
            (2, "CLOSE"),
            (4, "SET_POSITION"),
            (8, "STOP"),
            (16, "OPEN_TILT"),
            (32, "CLOSE_TILT"),
            (64, "STOP_TILT"),
            (128, "SET_TILT_POSITION"),
            (256, "SPEED"),
        ],
    ),
    (
        "fan",
        "FanFeatures",
        &[
            (1, "SET_SPEED"),
            (2, "OSCILLATE"),
            (4, "DIRECTION"),
            (8, "PRESET_MODE"),
            (16, "TURN_OFF"),
            (32, "TURN_ON"),
        ],
    ),
    ("humidifier", "HumidifierFeatures", &[(1, "MODES")]),
    (
        "lawn_mower",
        "LawnMowerFeatures",
        &[(1, "START_MOWING"), (2, "PAUSE"), (4, "DOCK"), (8, "STOP")],
    ),
    (
        "light",
        "LightFeatures",
        &[(4, "EFFECT"), (8, "FLASH"), (32, "TRANSITION")],
    ),
    ("lock", "LockFeatures", &[(1, "OPEN")]),
    (
        "media_player",
        "MediaPlayerFeatures",
        &[
            (1, "PAUSE"),
            (2, "SEEK"),
            (4, "VOLUME_SET"),
            (8, "VOLUME_MUTE"),
            (16, "PREVIOUS_TRACK"),
            (32, "NEXT_TRACK"),
            (128, "TURN_ON"),
            (256, "TURN_OFF"),
            (512, "PLAY_MEDIA"),
            (1024, "VOLUME_STEP"),
            (2048, "SELECT_SOURCE"),
            (4096, "STOP"),
            (8192, "CLEAR_PLAYLIST"),
            (16384, "PLAY"),
            (32768, "SHUFFLE_SET"),
            (65536, "SELECT_SOUND_MODE"),
            (131_072, "BROWSE_MEDIA"),
            (262_144, "REPEAT_SET"),
            (524_288, "GROUPING"),
            (1_048_576, "MEDIA_ANNOUNCE"),
            (2_097_152, "MEDIA_ENQUEUE"),
            (4_194_304, "SEARCH_MEDIA"),
        ],
    ),
    ("notify", "NotifyFeatures", &[(1, "TITLE")]),
    (
        "remote",
        "RemoteFeatures",
        &[(1, "LEARN_COMMAND"), (2, "DELETE_COMMAND"), (4, "ACTIVITY")],
    ),
    (
        "siren",
        "SirenFeatures",
        &[
            (1, "TURN_ON"),
            (2, "TURN_OFF"),
            (4, "TONES"),
            (8, "VOLUME_SET"),
            (16, "DURATION"),
        ],
    ),
    (
        "timer_list",
        "TimerListFeatures",
        &[
            (1, "CREATE_TIMER"),
            (2, "PAUSE_TIMER"),
            (4, "CANCEL_TIMER"),
            (8, "ADD_TIME"),
            (16, "REMOVE_TIMER"),
            (32, "FINISH_TIMER"),
        ],
    ),
    (
        "todo",
        "TodoFeatures",
        &[
            (1, "CREATE_TODO_ITEM"),
            (2, "DELETE_TODO_ITEM"),
            (4, "UPDATE_TODO_ITEM"),
            (8, "MOVE_TODO_ITEM"),
            (16, "SET_DUE_DATE_ON_ITEM"),
            (32, "SET_DUE_DATETIME_ON_ITEM"),
            (64, "SET_DESCRIPTION_ON_ITEM"),
        ],
    ),
    (
        "update",
        "UpdateFeatures",
        &[
            (1, "INSTALL"),
            (2, "SPECIFIC_VERSION"),
            (4, "PROGRESS"),
            (8, "BACKUP"),
            (16, "RELEASE_NOTES"),
        ],
    ),
    (
        "vacuum",
        "VacuumFeatures",
        &[
            (1, "TURN_ON"),
            (2, "TURN_OFF"),
            (4, "PAUSE"),
            (8, "STOP"),
            (16, "RETURN_HOME"),
            (32, "FAN_SPEED"),
            (128, "STATUS"),
            (256, "SEND_COMMAND"),
            (512, "LOCATE"),
            (1024, "CLEAN_SPOT"),
            (2048, "MAP"),
            (4096, "STATE"),
            (8192, "START"),
            (16384, "CLEAN_AREA"),
        ],
    ),
    (
        "valve",
        "ValveFeatures",
        &[(1, "OPEN"), (2, "CLOSE"), (4, "SET_POSITION"), (8, "STOP")],
    ),
    (
        "water_heater",
        "WaterHeaterFeatures",
        &[
            (1, "TARGET_TEMPERATURE"),
            (2, "OPERATION_MODE"),
            (4, "AWAY_MODE"),
            (8, "ON_OFF"),
        ],
    ),
    (
        "weather",
        "WeatherFeatures",
        &[
            (1, "FORECAST_DAILY"),
            (2, "FORECAST_HOURLY"),
            (4, "FORECAST_TWICE_DAILY"),
        ],
    ),
];

/// The name of the type of a domain's flags in the runtime's `features`, if it has one.
pub(super) fn type_name(domain: &str) -> Option<&'static str> {
    FEATURES
        .iter()
        .find(|(known, _, _)| *known == domain)
        .map(|(_, type_name, _)| *type_name)
}

/// The bits of `domain` by name, joined with `joiner`: `SET_POSITION`, `TURN_ON and TURN_OFF`.
/// A bit without a name is shown as its number.
pub(super) fn describe(domain: &str, bits: u64, joiner: &str) -> String {
    let names = FEATURES
        .iter()
        .find(|(known, _, _)| *known == domain)
        .map_or(&[][..], |(_, _, names)| names);
    let mut parts = Vec::new();
    let mut left = bits;
    for &(bit, name) in names {
        if bits & bit == bit {
            parts.push(format!("`{name}`"));
            left &= !bit;
        }
    }
    for shift in 0..64 {
        let bit = 1u64 << shift;
        if left & bit != 0 {
            parts.push(bit.to_string());
        }
    }
    parts.join(joiner)
}

#[cfg(test)]
mod tests {
    use super::{FEATURES, describe};

    #[test]
    fn the_flags_are_the_ones_of_the_runtime() {
        assert_eq!(FEATURES, crabode_runtime::features::DOMAINS);
    }

    #[test]
    fn bits_by_name() {
        assert_eq!(
            describe("media_player", 384, " and "),
            "`TURN_ON` and `TURN_OFF`"
        );
        assert_eq!(
            describe("cover", 4 | 1024, " or "),
            "`SET_POSITION` or 1024"
        );
        assert_eq!(describe("unheard_of", 2, " or "), "2");
    }
}
