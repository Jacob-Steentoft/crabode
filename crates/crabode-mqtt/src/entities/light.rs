//! A light, in Home Assistant's `json` schema: one command topic and one state topic, each
//! carrying a JSON object.

use std::fmt::{self, Display};

use serde_json::{Map, Value, json};

use super::base::{
    Commands, Common, Core, Declared, accept, command_topic_setting, common_settings,
    state_topic_setting,
};
use super::kinds::{command_topic, handle_common, insert, state_topic};
use super::{DeclareError, Entities};
use crate::{Message, PublishError};

/// A way a light can be set (`supported_color_modes`, `color_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ColorMode {
    /// On and off only.
    OnOff,
    /// On, off and a brightness.
    Brightness,
    /// A white of a color temperature.
    ColorTemp,
    /// Hue and saturation.
    Hs,
    /// CIE 1931 x and y.
    Xy,
    /// Red, green and blue.
    Rgb,
    /// Red, green, blue and white.
    Rgbw,
    /// Red, green, blue, cold white and warm white.
    Rgbww,
    /// White, with a brightness of its own; only beside a color mode.
    White,
}

impl ColorMode {
    /// The text Home Assistant uses (`onoff`, `color_temp`, `rgbww`, ...).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OnOff => "onoff",
            Self::Brightness => "brightness",
            Self::ColorTemp => "color_temp",
            Self::Hs => "hs",
            Self::Xy => "xy",
            Self::Rgb => "rgb",
            Self::Rgbw => "rgbw",
            Self::Rgbww => "rgbww",
            Self::White => "white",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Self::OnOff,
            Self::Brightness,
            Self::ColorTemp,
            Self::Hs,
            Self::Xy,
            Self::Rgb,
            Self::Rgbw,
            Self::Rgbww,
            Self::White,
        ]
        .into_iter()
        .find(|mode| mode.as_str() == text)
    }

    fn is_color(self) -> bool {
        matches!(
            self,
            Self::Hs | Self::Xy | Self::Rgb | Self::Rgbw | Self::Rgbww
        )
    }
}

impl Display for ColorMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A color of a light, in one of the color modes.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum LightColor {
    /// A white of this color temperature, in kelvin.
    ColorTemp(u32),
    /// Hue (0 to 360) and saturation (0 to 100).
    Hs(f64, f64),
    /// CIE 1931 x and y (0 to 1).
    Xy(f64, f64),
    /// Red, green and blue.
    Rgb(u8, u8, u8),
    /// Red, green, blue and white.
    Rgbw(u8, u8, u8, u8),
    /// Red, green, blue, cold white and warm white.
    Rgbww(u8, u8, u8, u8, u8),
    /// White (its level is the brightness).
    White,
}

impl LightColor {
    /// The color mode this color is in.
    #[must_use]
    pub fn mode(&self) -> ColorMode {
        match self {
            Self::ColorTemp(_) => ColorMode::ColorTemp,
            Self::Hs(..) => ColorMode::Hs,
            Self::Xy(..) => ColorMode::Xy,
            Self::Rgb(..) => ColorMode::Rgb,
            Self::Rgbw(..) => ColorMode::Rgbw,
            Self::Rgbww(..) => ColorMode::Rgbww,
            Self::White => ColorMode::White,
        }
    }

    #[expect(clippy::many_single_char_names)]
    fn color_json(&self) -> Option<Value> {
        Some(match *self {
            Self::Hs(h, s) => json!({"h": h, "s": s}),
            Self::Xy(x, y) => json!({"x": x, "y": y}),
            Self::Rgb(r, g, b) => json!({"r": r, "g": g, "b": b}),
            Self::Rgbw(r, g, b, w) => json!({"r": r, "g": g, "b": b, "w": w}),
            Self::Rgbww(r, g, b, c, w) => json!({"r": r, "g": g, "b": b, "c": c, "w": w}),
            Self::ColorTemp(_) | Self::White => return None,
        })
    }

    fn is_finite(&self) -> bool {
        match *self {
            Self::Hs(a, b) | Self::Xy(a, b) => a.is_finite() && b.is_finite(),
            _ => true,
        }
    }
}

/// What Home Assistant asked a light to do. From [`Light::commands`].
///
/// `turn_on` and `turn_off` arrive as one message each, with every argument of the action in
/// it; a field the action did not have is `None`.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct LightCommand {
    /// On (`turn_on`) or off (`turn_off`).
    pub on: bool,
    /// The brightness, from 1 to the brightness scale (255 by default).
    pub brightness: Option<u32>,
    /// A color or a color temperature. Only in a mode the light was declared with.
    pub color: Option<LightColor>,
    /// The level of white, from 1 to 255, for a light with [`ColorMode::White`].
    pub white: Option<u32>,
    /// One of the effects.
    pub effect: Option<String>,
    /// How long the change should take, in seconds.
    pub transition: Option<f64>,
    /// Flash for this many seconds (2 for a short flash, 10 for a long one, by default).
    pub flash: Option<u32>,
}

/// The state of a light, as the program publishes it.
///
/// ```
/// use crabode_mqtt::entities::{LightColor, LightState};
///
/// let state = LightState::on().brightness(128).color(LightColor::Rgb(255, 120, 0));
/// let off = LightState::off();
/// # let _ = (state, off);
/// ```
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct LightState {
    /// Whether it is on.
    pub on: bool,
    /// The brightness, from 1 to the brightness scale (255 by default).
    pub brightness: Option<u32>,
    /// The color, and with it the color mode.
    pub color: Option<LightColor>,
    /// The effect that is running.
    pub effect: Option<String>,
}

impl LightState {
    /// A light that is on, with nothing else said.
    #[must_use]
    pub fn on() -> Self {
        Self {
            on: true,
            ..Self::default()
        }
    }

    /// A light that is off.
    #[must_use]
    pub fn off() -> Self {
        Self::default()
    }

    /// With this brightness.
    #[must_use]
    pub fn brightness(mut self, brightness: u32) -> Self {
        self.brightness = Some(brightness);
        self
    }

    /// With this color (or color temperature, or white).
    #[must_use]
    pub fn color(mut self, color: LightColor) -> Self {
        self.color = Some(color);
        self
    }

    /// With this effect.
    #[must_use]
    pub fn effect(mut self, effect: impl Into<String>) -> Self {
        self.effect = Some(effect.into());
        self
    }

    /// The state after a command: on or off as commanded, and what the command says replaces
    /// what was. A level of white becomes [`LightColor::White`] with that brightness.
    #[must_use]
    pub fn with_command(mut self, command: &LightCommand) -> Self {
        self.on = command.on;
        if let Some(brightness) = command.brightness {
            self.brightness = Some(brightness);
        }
        if let Some(color) = command.color {
            self.color = Some(color);
        }
        if let Some(white) = command.white {
            self.color = Some(LightColor::White);
            self.brightness = Some(white);
        }
        if let Some(effect) = &command.effect {
            self.effect = Some(effect.clone());
        }
        self
    }

    fn to_json(&self) -> Value {
        let mut map = Map::new();
        insert(&mut map, "state", if self.on { "ON" } else { "OFF" });
        if let Some(brightness) = self.brightness {
            insert(&mut map, "brightness", brightness);
        }
        if let Some(color) = &self.color {
            insert(&mut map, "color_mode", color.mode().as_str());
            match color {
                LightColor::ColorTemp(kelvin) => insert(&mut map, "color_temp", *kelvin),
                other => {
                    if let Some(value) = other.color_json() {
                        insert(&mut map, "color", value);
                    }
                }
            }
        }
        if let Some(effect) = &self.effect {
            insert(&mut map, "effect", effect.clone());
        }
        Value::Object(map)
    }

    fn from_json(payload: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(payload).ok()?;
        let on = match value.get("state")?.as_str()? {
            "ON" => true,
            "OFF" => false,
            _ => return None,
        };
        let brightness = value.get("brightness").and_then(whole);
        let color = match value.get("color_mode").and_then(Value::as_str) {
            Some(mode) => color_of(ColorMode::parse(mode)?, &value).ok(),
            None => None,
        };
        let effect = value
            .get("effect")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Some(Self {
            on,
            brightness,
            color,
            effect,
        })
    }
}

/// A non-negative whole number in JSON (a float is rounded).
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn whole(value: &Value) -> Option<u32> {
    if let Some(number) = value.as_u64() {
        return u32::try_from(number).ok();
    }
    let number = value.as_f64()?;
    (number.is_finite() && (0.0..=f64::from(u32::MAX)).contains(&number))
        .then(|| number.round() as u32)
}

fn byte(value: &Value) -> Option<u8> {
    whole(value).and_then(|number| u8::try_from(number).ok())
}

fn float(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| number.is_finite())
}

/// The color of a mode, from a message with `color` (or `color_temp`) in it.
fn color_of(mode: ColorMode, message: &Value) -> Result<LightColor, String> {
    let bad = || format!("the color for {mode} is missing or not numbers");
    let color = message.get("color");
    let part = |key: &str| color.and_then(|color| color.get(key));
    let float_of = |key: &str| part(key).and_then(float).ok_or_else(bad);
    let byte_of = |key: &str| part(key).and_then(byte).ok_or_else(bad);
    Ok(match mode {
        ColorMode::ColorTemp => {
            LightColor::ColorTemp(message.get("color_temp").and_then(whole).ok_or_else(bad)?)
        }
        ColorMode::Hs => LightColor::Hs(float_of("h")?, float_of("s")?),
        ColorMode::Xy => LightColor::Xy(float_of("x")?, float_of("y")?),
        ColorMode::Rgb => LightColor::Rgb(byte_of("r")?, byte_of("g")?, byte_of("b")?),
        ColorMode::Rgbw => {
            LightColor::Rgbw(byte_of("r")?, byte_of("g")?, byte_of("b")?, byte_of("w")?)
        }
        ColorMode::Rgbww => LightColor::Rgbww(
            byte_of("r")?,
            byte_of("g")?,
            byte_of("b")?,
            byte_of("c")?,
            byte_of("w")?,
        ),
        ColorMode::White => LightColor::White,
        ColorMode::OnOff | ColorMode::Brightness => return Err(bad()),
    })
}

/// A command as Home Assistant's `json` schema writes it (Core 2026.12.2,
/// `light/schema_json.py`, `async_turn_on` and `async_turn_off`).
fn parse_command(message: &Message, modes: &[ColorMode]) -> Result<LightCommand, String> {
    let value: Value = serde_json::from_slice(&message.payload)
        .map_err(|_| "the payload is not JSON".to_string())?;
    let Value::Object(object) = &value else {
        return Err("the payload is not a JSON object".into());
    };
    let on = match object.get("state").and_then(Value::as_str) {
        Some("ON") => true,
        Some("OFF") => false,
        _ => return Err("the state is neither ON nor OFF".into()),
    };
    let number = |key: &str| -> Result<Option<u32>, String> {
        object
            .get(key)
            .map(|value| whole(value).ok_or_else(|| format!("{key} is not a whole number")))
            .transpose()
    };
    let color = if object.contains_key("color_temp") {
        Some(color_of(ColorMode::ColorTemp, &value)?)
    } else if let Some(color) = object.get("color").and_then(Value::as_object) {
        let has = |keys: &[&str]| keys.iter().all(|key| color.contains_key(*key));
        let mode = if has(&["h", "s"]) {
            ColorMode::Hs
        } else if has(&["x", "y"]) {
            ColorMode::Xy
        } else if has(&["r", "g", "b", "c", "w"]) {
            ColorMode::Rgbww
        } else if has(&["r", "g", "b", "w"]) {
            ColorMode::Rgbw
        } else if has(&["r", "g", "b"]) {
            ColorMode::Rgb
        } else {
            return Err("the color is in no known mode".into());
        };
        Some(color_of(mode, &value)?)
    } else {
        None
    };
    if let Some(color) = &color
        && !modes.contains(&color.mode())
    {
        return Err(format!("the light has no color mode {}", color.mode()));
    }
    Ok(LightCommand {
        on,
        brightness: number("brightness")?,
        color,
        white: number("white")?,
        effect: match object.get("effect") {
            Some(Value::String(effect)) => Some(effect.clone()),
            Some(_) => return Err("the effect is not text".into()),
            None => None,
        },
        transition: object
            .get("transition")
            .map(|value| float(value).ok_or_else(|| "the transition is not a number".to_string()))
            .transpose()?,
        flash: number("flash")?,
    })
}

/// Builder of a [`Light`]. From [`Entities::light`].
///
/// The light uses Home Assistant's `json` schema: Home Assistant sends each `turn_on` and
/// `turn_off` as one JSON object to the command topic, and the program publishes the state as
/// one JSON object to the state topic. Color temperatures are in kelvin
/// (`color_temp_kelvin: true`).
#[derive(Debug, Clone)]
pub struct LightBuilder {
    entities: Entities,
    common: Common,
    modes: Vec<ColorMode>,
    brightness_scale: Option<u32>,
    kelvin: Option<(u32, u32)>,
    effects: Vec<String>,
    flash: bool,
    transition: bool,
}

impl LightBuilder {
    pub(crate) fn new(entities: &Entities, object_id: String) -> Self {
        Self {
            entities: entities.clone(),
            common: Common::new(object_id),
            modes: vec![ColorMode::OnOff],
            brightness_scale: None,
            kelvin: None,
            effects: Vec::new(),
            flash: true,
            transition: true,
        }
    }

    common_settings!();
    state_topic_setting!();
    command_topic_setting!();

    /// The color modes of the light (`supported_color_modes`). Default: on and off only.
    /// [`ColorMode::OnOff`] and [`ColorMode::Brightness`] must be alone, and
    /// [`ColorMode::White`] needs a color mode beside it, as Home Assistant requires.
    #[must_use]
    pub fn color_modes(mut self, modes: impl IntoIterator<Item = ColorMode>) -> Self {
        self.modes = modes.into_iter().collect();
        self
    }

    /// The highest brightness the light takes (`brightness_scale`). Default: 255.
    #[must_use]
    pub fn brightness_scale(mut self, scale: u32) -> Self {
        self.brightness_scale = Some(scale);
        self
    }

    /// The warmest and the coldest color temperature, in kelvin (`min_kelvin`, `max_kelvin`).
    /// Home Assistant's default is 2000 to 6535.
    #[must_use]
    pub fn kelvin_range(mut self, min: u32, max: u32) -> Self {
        self.kelvin = Some((min, max));
        self
    }

    /// The effects the light has (`effect_list`). Default: none.
    #[must_use]
    pub fn effects<I, S>(mut self, effects: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.effects = effects.into_iter().map(Into::into).collect();
        self
    }

    /// Whether the light can flash (`flash`). Default: yes, as in Home Assistant.
    #[must_use]
    pub fn flash(mut self, flash: bool) -> Self {
        self.flash = flash;
        self
    }

    /// Whether the light takes a transition time (`transition`). Default: yes, as in Home
    /// Assistant.
    #[must_use]
    pub fn transition(mut self, transition: bool) -> Self {
        self.transition = transition;
        self
    }

    /// Announces the light to Home Assistant and returns its handle.
    ///
    /// # Errors
    ///
    /// [`DeclareError::Invalid`] for color modes that Home Assistant refuses, a brightness scale
    /// of 0 or a kelvin range that is empty; otherwise see [`DeclareError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: see [Declaring](super#cancel-safety-of-declaring).
    pub async fn declare(self) -> Result<Light, DeclareError> {
        validate_modes(&self.modes)?;
        if self.brightness_scale == Some(0) {
            return Err(DeclareError::Invalid(
                "the brightness scale must be at least 1".into(),
            ));
        }
        if let Some((min, max)) = self.kelvin
            && (min == 0 || min > max)
        {
            return Err(DeclareError::Invalid(
                "the kelvin range must be positive and min at most max".into(),
            ));
        }
        let state_topic = state_topic(&self.entities, &self.common);
        let command_topic = command_topic(&self.entities, &self.common);
        let mut config = Map::new();
        insert(&mut config, "schema", "json");
        insert(&mut config, "state_topic", state_topic.clone());
        insert(&mut config, "command_topic", command_topic.clone());
        insert(
            &mut config,
            "supported_color_modes",
            json!(
                self.modes
                    .iter()
                    .map(|mode| mode.as_str())
                    .collect::<Vec<_>>()
            ),
        );
        if self.modes.iter().any(|mode| *mode != ColorMode::OnOff) {
            insert(&mut config, "brightness", true);
        }
        if let Some(scale) = self.brightness_scale {
            insert(&mut config, "brightness_scale", scale);
        }
        if self.modes.contains(&ColorMode::ColorTemp) {
            insert(&mut config, "color_temp_kelvin", true);
        }
        if let Some((min, max)) = self.kelvin {
            insert(&mut config, "min_kelvin", min);
            insert(&mut config, "max_kelvin", max);
        }
        if !self.effects.is_empty() {
            insert(&mut config, "effect", true);
            insert(&mut config, "effect_list", json!(self.effects));
        }
        if !self.flash {
            insert(&mut config, "flash", false);
        }
        if !self.transition {
            insert(&mut config, "transition", false);
        }
        let Declared { core, commands } = self
            .entities
            .declare_kind(
                "light",
                self.common,
                config,
                vec![state_topic.clone()],
                vec![command_topic],
            )
            .await?;
        let modes = self.modes.clone();
        let commands = Commands::new(&core, commands, move |_, message| {
            parse_command(message, &modes)
        });
        Ok(Light {
            core,
            state_topic,
            modes: self.modes,
            commands,
        })
    }
}

/// Home Assistant's `valid_supported_color_modes` (Core 2026.12.2, `light/helper.py`).
fn validate_modes(modes: &[ColorMode]) -> Result<(), DeclareError> {
    let has = |mode: ColorMode| modes.contains(&mode);
    let mut distinct = modes.to_vec();
    distinct.sort_by_key(|mode| mode.as_str());
    distinct.dedup();
    let bad = distinct.is_empty()
        || distinct.len() != modes.len()
        || (has(ColorMode::OnOff) && modes.len() > 1)
        || (has(ColorMode::Brightness) && modes.len() > 1)
        || (has(ColorMode::White) && !modes.iter().any(|mode| mode.is_color()));
    if bad {
        return Err(DeclareError::Invalid(format!(
            "Home Assistant does not take the color modes {modes:?}: onoff and brightness must be alone, white needs a color mode, none twice"
        )));
    }
    Ok(())
}

/// A light that Home Assistant can turn on and off, in the `json` schema. From
/// [`LightBuilder::declare`].
#[derive(Debug, Clone)]
pub struct Light {
    core: Core,
    state_topic: String,
    modes: Vec<ColorMode>,
    commands: Commands<LightCommand>,
}

impl Light {
    handle_common!();

    /// What Home Assistant asks for. A payload that is not such a JSON object, or a color in
    /// a mode the light was not declared with, is logged and skipped.
    #[must_use]
    pub fn commands(&self) -> Commands<LightCommand> {
        self.commands.clone()
    }

    /// Takes every command as the new state ([`LightState::with_command`] on the state
    /// published last), until the client is closed.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Commands are read and applied one at a time; dropping the future between two
    /// loses nothing. One that has been read is not given back, but the state it set is still sent.
    pub async fn accept_commands(&self) {
        accept(&self.commands, |command| async move {
            let state = self.current().unwrap_or_default().with_command(&command);
            self.set(&state).await
        })
        .await;
    }

    /// The state published last (or restored), if any.
    #[must_use]
    pub fn current(&self) -> Option<LightState> {
        LightState::from_json(&self.core.last(&self.state_topic)?)
    }

    /// Publishes the state, unless it is what was published last.
    ///
    /// # Errors
    ///
    /// [`PublishError::Invalid`] for a color in a mode the light was not declared with, or a
    /// color that is not finite; otherwise see [`PublishError`].
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing. The forced variant sends it anyway.
    pub async fn set(&self, state: &LightState) -> Result<(), PublishError> {
        self.send(state, false).await
    }

    /// Like [`set`](Self::set), and sends it even if it is the state sent last.
    ///
    /// # Errors
    ///
    /// See [`set`](Self::set).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one catch. The value is remembered and handed to the connection when the
    /// future first runs, so dropping it while it waits for the broker loses only the result: the
    /// message is still sent. If it then fails to go out (the client closes, say), nobody takes the
    /// value back, so the program keeps a value that the broker never got, and a later call with
    /// the same value sends nothing, unless it is forced too.
    pub async fn set_forced(&self, state: &LightState) -> Result<(), PublishError> {
        self.send(state, true).await
    }

    async fn send(&self, state: &LightState, force: bool) -> Result<(), PublishError> {
        if let Some(color) = &state.color {
            if !self.modes.contains(&color.mode()) {
                return Err(PublishError::Invalid(
                    "the light was not declared with this color mode",
                ));
            }
            if !color.is_finite() {
                return Err(PublishError::Invalid("a color must be finite numbers"));
            }
        }
        let payload = serde_json::to_vec(&state.to_json())
            .map_err(|_| PublishError::Invalid("the state is not JSON"))?;
        self.core.set(&self.state_topic, payload, force).await
    }

    /// The state that was retained before this declaration, if the broker had one that can be
    /// read.
    #[must_use]
    pub fn restored(&self) -> Option<LightState> {
        LightState::from_json(self.core.restored(&self.state_topic)?)
    }

    /// The color modes.
    #[must_use]
    pub fn color_modes(&self) -> &[ColorMode] {
        &self.modes
    }

    /// The topic of the state.
    #[must_use]
    pub fn state_topic(&self) -> &str {
        &self.state_topic
    }
}
