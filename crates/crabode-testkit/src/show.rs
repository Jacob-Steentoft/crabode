//! How a test says what an entity shows: `on()`, `off()`, `unavailable()`, `21.5`, `raw_state("heat")`.
//!
//! The words are typed by entity: `on()` is accepted by lights, switches, binary sensors and the
//! other things that are on or off, and not by a number sensor; a number is accepted by a
//! `Sensor<f64>` and by nothing else. A word that every entity can show ([`unavailable`],
//! [`unknown`]) and [`raw_state`], the way out for anything else, are accepted everywhere. See
//! [`Show`] for the promise the compiler keeps.
//!
//! - **On/off**: [`on`] and [`off`] fit lights, switches, fans, binary sensors and the other
//!   [`Toggles`]; with attributes (`.brightness_pct(60)`, `.attr(key, value)`).
//! - **Numbers**: [`reading`] fits a `Sensor<f64>`, with `.unit("°C")`.
//! - **Climate**: [`thermostat`]`("heat").current(20.6).target(21.0)`.
//! - **Alarm panels and lawn mowers**: their status itself, `AlarmControlPanelStatus::ArmedAway` or
//!   `LawnMowerActivity::Docked`. **Water heaters**: [`water_heater`]`(WaterHeaterMode::Eco).current(48.5)`.
//!   A humidifier is on or off, with `.attr("humidity", 50)`.
//! - **Values**: a `jiff` date for a `Date`, a time of day for a `Time`, a `Timestamp` for a
//!   `Datetime`, a whole number for a `Counter`, the number of people for a `Zone`, text for a `Text`
//!   or an `InputText`. An `InputDatetime` takes a date, a time of day, or a zoned date and time (in
//!   Home Assistant's zone). A schedule is on or off.
//! - **Media players**: [`playing`], [`paused`], [`idle`], [`standby`] and [`buffering`]
//!   (`Media::on()` and `Media::off()` for the plain states), each with optional `.source("HDMI 1")`,
//!   `.volume(0.35)`, `.muted(false)`, `.title("..")` and `.attr(key, value)`.
//! - **Timestamps**: [`timestamp`] fits a `Sensor<Timestamp>`: it takes a `jiff` `Timestamp` (written in
//!   UTC) or a zoned time (written with its own offset), as an ISO 8601 text with offset like Home
//!   Assistant, and sets the device class `timestamp`.
//!
//! ```
//! use crabode_runtime::Timestamp;
//! use crabode_runtime::entity::{MediaPlayer, Sensor};
//! use crabode_runtime::jiff::civil::date;
//! use crabode::testkit::{Scenario, paused, playing, timestamp, unknown};
//!
//! const TV: MediaPlayer = MediaPlayer::new("media_player.living_room_tv");
//! const WASHER_DONE: Sensor<Timestamp> = Sensor::new("sensor.washer_finish");
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let done = date(2026, 3, 28).at(19, 30, 0, 0).in_tz("Europe/Berlin").unwrap();
//! let run = Scenario::new()
//!     .state(TV, playing().source("HDMI 1").volume(0.35))
//!     .state(WASHER_DONE, timestamp(&done))
//!     .start()
//!     .await;
//! run.set(TV, paused()).await;
//! run.set(WASHER_DONE, unknown()).await;
//! assert_eq!(run.state(TV), "paused");
//! run.finish().await;
//! # });
//! ```

use crabode_runtime::Timestamp;
use crabode_runtime::entity::{
    AlarmControlPanel, Climate, Counter, Date, Datetime, Entity, InputDatetime, InputText,
    LawnMower, MediaPlayer, Sensor, Text, Time, Todo, Toggles, WaterHeater, Zone,
};
use crabode_runtime::jiff::tz::Offset;
use crabode_runtime::jiff::{ZonedDateTime, civil};
use crabode_runtime::state::{AlarmControlPanelStatus, LawnMowerActivity, WaterHeaterMode};
use serde_json::{Map, Value, json};

/// What a test can make an entity of type `E` show.
///
/// `on()` and `off()` fit only the on/off handles ([`Toggles`]): a
/// light, a switch, a binary sensor, and any generated handle of an on/off domain. A number
/// sensor refuses them at compile time:
///
/// ```compile_fail,E0277
/// use crabode_runtime::entity::Sensor;
/// use crabode::testkit::{Scenario, on};
///
/// let _ = Scenario::new().state(Sensor::<f64>::new("sensor.attic_temperature"), on());
/// ```
///
/// and takes a number instead:
///
/// ```
/// use crabode_runtime::entity::Sensor;
/// use crabode::testkit::{Scenario, reading};
///
/// let _ = Scenario::new().state(Sensor::<f64>::new("sensor.attic_temperature"), reading(21.5).unit("°C"));
/// ```
pub trait Show<E: Entity> {
    /// The state text and the attributes, as Home Assistant has them.
    fn into_state(self) -> (String, Map<String, Value>);
}

/// `on` or `off`, with attributes if wanted. See [`on`] and [`off`].
#[derive(Debug, Clone, PartialEq)]
pub struct Power {
    on: bool,
    attributes: Map<String, Value>,
}

/// An entity that is on.
#[must_use]
pub fn on() -> Power {
    Power {
        on: true,
        attributes: Map::new(),
    }
}

/// An entity that is off.
#[must_use]
pub fn off() -> Power {
    Power {
        on: false,
        attributes: Map::new(),
    }
}

impl Power {
    /// Sets an attribute, such as `.attr("manual_control", json!([]))`.
    #[must_use]
    pub fn attr(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.attributes.insert(key.to_owned(), value.into());
        self
    }

    /// A light's brightness in percent: the attribute `brightness` (0 to 255), rounded as
    /// Home Assistant does.
    #[must_use]
    pub fn brightness_pct(self, percent: u32) -> Self {
        let brightness = (f64::from(percent) * 2.55).round();
        self.attr("brightness", brightness)
    }
}

impl<E: Toggles> Show<E> for Power {
    fn into_state(self) -> (String, Map<String, Value>) {
        let state = if self.on { "on" } else { "off" };
        (state.to_owned(), self.attributes)
    }
}

/// What nothing is when it cannot be reached.
#[derive(Debug, Clone, Copy)]
pub struct Unavailable;

/// An entity that Home Assistant cannot reach.
#[must_use]
pub fn unavailable() -> Unavailable {
    Unavailable
}

impl<E: Entity> Show<E> for Unavailable {
    fn into_state(self) -> (String, Map<String, Value>) {
        ("unavailable".to_owned(), Map::new())
    }
}

/// What an entity is before it has reported.
#[derive(Debug, Clone, Copy)]
pub struct Unknown;

/// An entity that has no value yet.
#[must_use]
pub fn unknown() -> Unknown {
    Unknown
}

impl<E: Entity> Show<E> for Unknown {
    fn into_state(self) -> (String, Map<String, Value>) {
        ("unknown".to_owned(), Map::new())
    }
}

/// A measurement with a unit, for a `Sensor<f64>`: `reading(21.5).unit("°C")`. A bare `f64`
/// does too, without a unit.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    value: f64,
    attributes: Map<String, Value>,
}

/// A number for a `Sensor<f64>`.
#[must_use]
pub fn reading(value: f64) -> Reading {
    Reading {
        value,
        attributes: Map::new(),
    }
}

impl Reading {
    /// The unit of measurement.
    #[must_use]
    pub fn unit(mut self, unit: &str) -> Self {
        self.attributes
            .insert("unit_of_measurement".to_owned(), json!(unit));
        self
    }
}

impl Show<Sensor<f64>> for Reading {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.value.to_string(), self.attributes)
    }
}

impl Show<Sensor<f64>> for f64 {
    fn into_state(self) -> (String, Map<String, Value>) {
        reading(self).into_state()
    }
}

impl Show<Sensor<String>> for &str {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.to_owned(), Map::new())
    }
}

/// A thermostat: `thermostat("heat").current(20.6).target(21.0)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Thermostat {
    mode: String,
    attributes: Map<String, Value>,
}

/// A thermostat in this mode (`heat`, `off`, `auto`, ...).
#[must_use]
pub fn thermostat(mode: &str) -> Thermostat {
    Thermostat {
        mode: mode.to_owned(),
        attributes: Map::new(),
    }
}

impl Thermostat {
    /// The temperature it measures.
    #[must_use]
    pub fn current(mut self, celsius: f64) -> Self {
        self.attributes
            .insert("current_temperature".to_owned(), json!(celsius));
        self
    }

    /// The temperature it is set to.
    #[must_use]
    pub fn target(mut self, celsius: f64) -> Self {
        self.attributes
            .insert("temperature".to_owned(), json!(celsius));
        self
    }
}

impl Show<Climate> for Thermostat {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.mode, self.attributes)
    }
}

/// The status itself fits its handle: `.state(ALARM, AlarmControlPanelStatus::ArmedAway)`.
impl Show<AlarmControlPanel> for AlarmControlPanelStatus {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.as_str().to_owned(), Map::new())
    }
}

/// The activity itself fits its handle: `.state(MOWER, LawnMowerActivity::Docked)`.
impl Show<LawnMower> for LawnMowerActivity {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.as_str().to_owned(), Map::new())
    }
}

/// What a water heater shows: its mode, with the temperatures a test cares about. See
/// [`water_heater`].
#[derive(Debug, Clone, PartialEq)]
pub struct Boiler {
    mode: String,
    attributes: Map<String, Value>,
}

/// A water heater in `mode` (`off` when it is off), with `.current(48.5)` and `.target(55.0)`:
///
/// ```
/// use crabode_runtime::entity::WaterHeater;
/// use crabode_runtime::state::WaterHeaterMode;
/// use crabode::testkit::{Scenario, water_heater};
///
/// const BOILER: WaterHeater = WaterHeater::new("water_heater.boiler");
///
/// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
/// let run = Scenario::new()
///     .state(BOILER, water_heater(WaterHeaterMode::Eco).current(48.5).target(55.0))
///     .start()
///     .await;
/// assert_eq!(run.state(BOILER), "eco");
/// run.finish().await;
/// # });
/// ```
#[must_use]
pub fn water_heater(mode: WaterHeaterMode) -> Boiler {
    let mode = match mode {
        WaterHeaterMode::Other(text) => text,
        known => known.as_str().to_owned(),
    };
    Boiler {
        mode,
        attributes: Map::new(),
    }
}

impl Boiler {
    /// The measured temperature of the water.
    #[must_use]
    pub fn current(mut self, temperature: f64) -> Self {
        self.attributes
            .insert("current_temperature".to_owned(), json!(temperature));
        self
    }

    /// The temperature it is set to.
    #[must_use]
    pub fn target(mut self, temperature: f64) -> Self {
        self.attributes
            .insert("temperature".to_owned(), json!(temperature));
        self
    }

    /// Sets an attribute.
    #[must_use]
    pub fn attr(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.attributes.insert(key.to_owned(), value.into());
        self
    }
}

impl Show<WaterHeater> for Boiler {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.mode, self.attributes)
    }
}

/// The way out: any state text and attributes, for any entity. Nothing is checked. See
/// [`raw_state`].
#[derive(Debug, Clone, PartialEq)]
pub struct Raw {
    state: String,
    attributes: Map<String, Value>,
}

/// Any state text, for any entity: `raw_state("heat").attr("preset", "eco")`.
#[must_use]
pub fn raw_state(state: &str) -> Raw {
    Raw {
        state: state.to_owned(),
        attributes: Map::new(),
    }
}

impl Raw {
    /// Sets an attribute.
    #[must_use]
    pub fn attr(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.attributes.insert(key.to_owned(), value.into());
        self
    }
}

impl<E: Entity> Show<E> for Raw {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.state, self.attributes)
    }
}

/// What a media player shows: `playing()`, `paused()`, `idle()`, `standby()`, with the
/// attributes a test cares about. See those functions.
///
/// ```
/// use crabode_runtime::entity::MediaPlayer;
/// use crabode::testkit::{Scenario, playing};
///
/// const TV: MediaPlayer = MediaPlayer::new("media_player.living_room_tv");
///
/// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
/// let run = Scenario::new()
///     .state(TV, playing().source("HDMI 1").volume(0.35))
///     .start()
///     .await;
/// assert_eq!(run.state(TV), "playing");
/// assert_eq!(run.attribute::<String>(TV, "source").as_deref(), Some("HDMI 1"));
/// run.finish().await;
/// # });
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    state: &'static str,
    attributes: Map<String, Value>,
}

impl Media {
    fn new(state: &'static str) -> Self {
        Self {
            state,
            attributes: Map::new(),
        }
    }

    /// A media player that is on, without saying more (state `on`).
    #[must_use]
    pub fn on() -> Self {
        Self::new("on")
    }

    /// A media player that is off (state `off`). The free function [`off`] is for lights and
    /// the like, and a media player refuses it at compile time.
    #[must_use]
    pub fn off() -> Self {
        Self::new("off")
    }

    /// The selected source (input): the attribute `source`.
    #[must_use]
    pub fn source(self, source: &str) -> Self {
        self.attr("source", source)
    }

    /// The volume from 0.0 to 1.0: the attribute `volume_level`.
    #[must_use]
    pub fn volume(self, level: f64) -> Self {
        self.attr("volume_level", level)
    }

    /// Whether it is muted: the attribute `is_volume_muted`.
    #[must_use]
    pub fn muted(self, muted: bool) -> Self {
        self.attr("is_volume_muted", muted)
    }

    /// The title of what is playing: the attribute `media_title`.
    #[must_use]
    pub fn title(self, title: &str) -> Self {
        self.attr("media_title", title)
    }

    /// Sets any other attribute.
    #[must_use]
    pub fn attr(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.attributes.insert(key.to_owned(), value.into());
        self
    }
}

/// A media player that is playing.
#[must_use]
pub fn playing() -> Media {
    Media::new("playing")
}

/// A media player that is paused.
#[must_use]
pub fn paused() -> Media {
    Media::new("paused")
}

/// A media player that is on and idle: nothing is playing.
#[must_use]
pub fn idle() -> Media {
    Media::new("idle")
}

/// A media player in standby (a TV that is switched off but listens to the network).
#[must_use]
pub fn standby() -> Media {
    Media::new("standby")
}

/// A media player that is buffering.
#[must_use]
pub fn buffering() -> Media {
    Media::new("buffering")
}

impl Show<MediaPlayer> for Media {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.state.to_owned(), self.attributes)
    }
}

/// A moment in time, for a sensor whose state is a date-time (device class `timestamp`).
/// See [`timestamp`].
#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    state: String,
    attributes: Map<String, Value>,
}

/// What [`timestamp`] accepts as a moment: a `jiff` [`Timestamp`] (written in UTC) or a
/// zoned time (written with its own offset), or a reference to either.
pub trait AtMoment {
    /// The moment as Home Assistant writes a date-time state: ISO 8601 with an offset.
    fn written(&self) -> String;
}

impl AtMoment for Timestamp {
    fn written(&self) -> String {
        self.display_with_offset(Offset::UTC).to_string()
    }
}

impl AtMoment for ZonedDateTime {
    fn written(&self) -> String {
        self.timestamp()
            .display_with_offset(self.offset())
            .to_string()
    }
}

impl<T: AtMoment + ?Sized> AtMoment for &T {
    fn written(&self) -> String {
        (**self).written()
    }
}

/// A sensor of device class `timestamp` that shows this moment, written as Home Assistant
/// writes it (ISO 8601 with an offset).
///
/// It takes a `jiff` [`Timestamp`] or a zoned time (`crabode_runtime::jiff::ZonedDateTime`,
/// written with its own offset); `unknown()` and `unavailable()` fit as for any entity.
///
/// ```
/// use crabode_runtime::Timestamp;
/// use crabode_runtime::entity::Sensor;
/// use crabode_runtime::jiff::civil::date;
/// use crabode::testkit::{Scenario, timestamp, unknown};
///
/// const DISHWASHER_DONE: Sensor<Timestamp> = Sensor::new("sensor.dishwasher_finish");
///
/// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
/// let done = date(2026, 3, 28).at(19, 30, 0, 0).in_tz("Europe/Berlin").unwrap();
/// let run = Scenario::new().state(DISHWASHER_DONE, timestamp(&done)).start().await;
/// assert_eq!(run.state(DISHWASHER_DONE), "2026-03-28T19:30:00+01:00");
/// run.set(DISHWASHER_DONE, unknown()).await;
/// run.finish().await;
/// # });
/// ```
#[must_use]
pub fn timestamp(at: impl AtMoment) -> Moment {
    let mut attributes = Map::new();
    attributes.insert("device_class".to_owned(), json!("timestamp"));
    Moment {
        state: at.written(),
        attributes,
    }
}

impl Moment {
    /// Sets an attribute.
    #[must_use]
    pub fn attr(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.attributes.insert(key.to_owned(), value.into());
        self
    }
}

impl Show<Sensor<Timestamp>> for Moment {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.state, self.attributes)
    }
}

impl Show<Date> for civil::Date {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.strftime("%Y-%m-%d").to_string(), Map::new())
    }
}

impl Show<Time> for civil::Time {
    fn into_state(self) -> (String, Map<String, Value>) {
        (iso_time(self), Map::new())
    }
}

/// A `datetime` entity writes its point in time in UTC, to the second.
impl Show<Datetime> for Timestamp {
    fn into_state(self) -> (String, Map<String, Value>) {
        (
            self.strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string(),
            Map::new(),
        )
    }
}

/// An `input_datetime` with only a date. Without the attribute `timestamp`, which Home
/// Assistant reckons in its own time zone.
impl Show<InputDatetime> for civil::Date {
    fn into_state(self) -> (String, Map<String, Value>) {
        let (state, _) = Show::<Date>::into_state(self);
        (state, helper_shape(Some(self), None))
    }
}

/// An `input_datetime` with only a time of day.
impl Show<InputDatetime> for civil::Time {
    fn into_state(self) -> (String, Map<String, Value>) {
        let mut attributes = helper_shape(None, Some(self));
        let seconds = i32::from(self.hour()) * 3600
            + i32::from(self.minute()) * 60
            + i32::from(self.second());
        attributes.insert("timestamp".to_owned(), json!(seconds));
        (iso_time(self), attributes)
    }
}

/// An `input_datetime` with a date and a time, in the zone of `self`, which should be Home
/// Assistant's: the state is the local time and the attribute `timestamp` the point in time.
impl Show<InputDatetime> for ZonedDateTime {
    fn into_state(self) -> (String, Map<String, Value>) {
        let mut attributes = helper_shape(Some(self.date()), Some(self.time()));
        let seconds = self.timestamp().as_second();
        attributes.insert("timestamp".to_owned(), json!(seconds));
        (self.strftime("%Y-%m-%d %H:%M:%S").to_string(), attributes)
    }
}

impl Show<Text> for &str {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.to_owned(), Map::new())
    }
}

impl Show<InputText> for &str {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.to_owned(), Map::new())
    }
}

impl Show<Counter> for i64 {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.to_string(), Map::new())
    }
}

/// A zone with this many people in it.
impl Show<Zone> for u32 {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.to_string(), Map::new())
    }
}

/// A time of day as Python's `isoformat` writes it: microseconds only when there are any.
pub(crate) fn iso_time(time: civil::Time) -> String {
    let seconds = time.strftime("%H:%M:%S").to_string();
    match time.subsec_nanosecond() / 1000 {
        0 => seconds,
        micros => format!("{seconds}.{micros:06}"),
    }
}

/// The attributes of an `input_datetime` (`input_datetime/entity.py`), but `timestamp`.
fn helper_shape(date: Option<civil::Date>, time: Option<civil::Time>) -> Map<String, Value> {
    let mut attributes = Map::new();
    attributes.insert("has_date".to_owned(), json!(date.is_some()));
    attributes.insert("has_time".to_owned(), json!(time.is_some()));
    attributes.insert("editable".to_owned(), json!(false));
    if let Some(date) = date {
        attributes.insert("year".to_owned(), json!(date.year()));
        attributes.insert("month".to_owned(), json!(date.month()));
        attributes.insert("day".to_owned(), json!(date.day()));
    }
    if let Some(time) = time {
        attributes.insert("hour".to_owned(), json!(time.hour()));
        attributes.insert("minute".to_owned(), json!(time.minute()));
        attributes.insert("second".to_owned(), json!(time.second()));
    }
    attributes
}

/// A to-do list with this many items that need doing.
impl Show<Todo> for u32 {
    fn into_state(self) -> (String, Map<String, Value>) {
        (self.to_string(), Map::new())
    }
}
