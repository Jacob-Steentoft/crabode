//! Helpers shared by the fuzz targets.

use std::future::Future;

/// Runs `future` to completion on a single-threaded runtime whose clock is paused.
pub fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("a runtime")
        .block_on(future)
}

/// Reads `raw` as every typed state there is, and calls every accessor.
pub fn read_everywhere(raw: &std::sync::Arc<crabode_runtime::RawState>) {
    use crabode_runtime::Reading;
    use crabode_runtime::jiff::Timestamp;
    use crabode_runtime::state::{
        ButtonState, ClimateState, CoverState, EventState, FanState, LightState, LockState,
        MediaPlayerState, NumberState, OnOffState, PresenceState, SceneState, SelectState,
        SensorState, SunState, TextState, TimerState, VacuumState,
    };

    let some = Some(raw);
    drop(raw.friendly_name());
    drop(raw.is_not_loaded());
    drop(raw.is_unavailable());
    drop(raw.is_unknown());
    drop(raw.attr::<f64>("brightness"));
    drop(raw.attr::<Vec<String>>("options"));

    if let Reading::Value(s) = Reading::<TextState>::from_raw(some) {
        let _ = s.state();
    }
    if let Reading::Value(s) = Reading::<ButtonState>::from_raw(some) {
        drop(s.last_pressed());
    }
    if let Reading::Value(s) = Reading::<SceneState>::from_raw(some) {
        drop(s.last_activated());
    }
    if let Reading::Value(s) = Reading::<EventState>::from_raw(some) {
        drop((s.last_event(), s.event_type(), s.event_types()));
    }
    if let Reading::Value(s) = Reading::<OnOffState>::from_raw(some) {
        assert_ne!(s.is_on(), s.is_off());
        drop(s.device_class());
    }
    if let Reading::Value(s) = Reading::<FanState>::from_raw(some) {
        assert_ne!(s.is_on(), s.is_off());
        if let Some(percentage) = s.percentage() {
            assert!(percentage <= 100);
        }
        drop(s.preset_mode());
    }
    if let Reading::Value(s) = Reading::<LightState>::from_raw(some) {
        assert_ne!(s.is_on(), s.is_off());
        drop((
            s.brightness(),
            s.brightness_percent(),
            s.color_temp_kelvin(),
        ));
        drop((s.color_mode(), s.supported_color_modes(), s.rgb()));
        drop((s.effect(), s.members()));
        for (a, b) in [s.hs(), s.xy()].into_iter().flatten() {
            assert!(a.is_finite() && b.is_finite());
        }
    }
    if let Reading::Value(s) = Reading::<SensorState<String>>::from_raw(some) {
        drop((s.value(), s.unit(), s.device_class(), s.state_class()));
    }
    if let Reading::Value(s) = Reading::<SensorState<f64>>::from_raw(some) {
        assert!(s.value().is_finite());
    }
    drop(Reading::<SensorState<i64>>::from_raw(some));
    drop(Reading::<SensorState<bool>>::from_raw(some));
    drop(Reading::<SensorState<Timestamp>>::from_raw(some));
    if let Reading::Value(s) = Reading::<ClimateState>::from_raw(some) {
        drop((s.hvac_mode(), s.hvac_action(), s.preset_mode()));
        for value in [s.current_temperature(), s.target_temperature()]
            .into_iter()
            .flatten()
        {
            assert!(value.is_finite());
        }
    }
    if let Reading::Value(s) = Reading::<MediaPlayerState>::from_raw(some) {
        drop((s.status(), s.is_playing(), s.is_off(), s.source()));
        drop((s.is_muted(), s.media_title()));
        if let Some(volume) = s.volume() {
            assert!(volume.is_finite());
        }
    }
    if let Reading::Value(s) = Reading::<SelectState>::from_raw(some) {
        drop((s.option(), s.options()));
    }
    if let Reading::Value(s) = Reading::<NumberState>::from_raw(some) {
        assert!(s.value().is_finite());
        drop((s.min(), s.max(), s.step(), s.unit()));
    }
    if let Reading::Value(s) = Reading::<PresenceState>::from_raw(some) {
        drop((s.location(), s.is_home(), s.is_not_home()));
    }
    if let Reading::Value(s) = Reading::<CoverState>::from_raw(some) {
        drop((s.status(), s.is_open(), s.is_closed()));
        if let Some(position) = s.position() {
            assert!(position <= 100);
        }
    }
    if let Reading::Value(s) = Reading::<LockState>::from_raw(some) {
        drop((s.status(), s.is_locked(), s.is_unlocked()));
    }
    if let Reading::Value(s) = Reading::<VacuumState>::from_raw(some) {
        drop((s.status(), s.is_cleaning(), s.is_docked(), s.fan_speed()));
    }
    if let Reading::Value(s) = Reading::<SunState>::from_raw(some) {
        drop((s.is_above_horizon(), s.is_below_horizon(), s.is_rising()));
        drop((
            s.elevation(),
            s.azimuth(),
            s.next_rising(),
            s.next_setting(),
        ));
        drop((s.next_dawn(), s.next_dusk()));
    }
    if let Reading::Value(s) = Reading::<TimerState>::from_raw(some) {
        drop((s.status(), s.is_active(), s.is_idle(), s.finishes_at()));
    }
}
