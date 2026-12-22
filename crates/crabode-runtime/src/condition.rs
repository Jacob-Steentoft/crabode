//! Conditions: questions about the states that are true or false at any moment, such as
//! "the porch light is on" or "both spots are unavailable".
//!
//! A [`Condition`] knows which entities it reads and can be asked against any
//! [`StateView`]. It is what [`LiveStates::wait_until`](crate::LiveStates::wait_until) waits
//! for. It is a value: cheap to clone, `Send + Sync`, and it can be kept in a field or a list.
//!
//! ```
//! use crabode::condition::{all, any, not, when};
//! use crabode::entity::{BinarySensor, Fan, Light, Sensor};
//!
//! const PORCH: Light = Light::new("light.porch");
//! const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
//! const SPOT_A: Light = Light::new("light.studio_spot_a");
//! const SPOT_B: Light = Light::new("light.studio_spot_b");
//! const ATTIC_FAN: Fan = Fan::new("fan.attic");
//! const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");
//! const CELLAR_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.cellar_temperature");
//!
//! // Every handle makes its own conditions.
//! let motion = PORCH_MOTION.on();
//! let hot_and_still = ATTIC_TEMPERATURE.above(28.0).and(ATTIC_FAN.off());
//! let bright = PORCH.is(|light| light.brightness_percent().is_some_and(|b| b > 80));
//! // Several of them.
//! let both_lost_power = all([SPOT_A.unavailable(), SPOT_B.unavailable()]);
//! let a_spot_is_on = any([SPOT_A.on(), SPOT_B.on()]);
//! // Anything else, over the readings of the entities it names.
//! let attic_warmer = when(
//!     (ATTIC_TEMPERATURE, CELLAR_TEMPERATURE),
//!     |(attic, cellar)| match (attic.value(), cellar.value()) {
//!         (Some(attic), Some(cellar)) => attic.value() > cellar.value(),
//!         _ => false,
//!     },
//! );
//! // True also while the light is unavailable: see below.
//! let porch_not_on = not(PORCH.on());
//! # let _ = (motion, hot_and_still, bright, both_lost_power, a_spot_is_on, attic_warmer);
//! # let _ = porch_not_on;
//! ```
//!
//! # What is true when
//!
//! **A condition about a value is false without a value.** `PORCH.on()`, `PORCH.off()`,
//! `ATTIC_TEMPERATURE.above(28.0)`, `PORCH.is(..)` and every other condition about what an
//! entity says are false while the entity is unavailable, unknown, not loaded, missing from
//! Home Assistant, or has a state that cannot be read as its type (a `Sensor<f64>` that
//! says `n/a`). So `on()` and `off()` are both false for a light that has lost power, and
//! an automation that waits for either does nothing until the light is back. (`state_is`
//! compares the text of the state, so for it the type does not matter; the rest holds.)
//!
//! **The only way to ask about a missing value is to ask for it**, with one of these, which
//! every handle has:
//!
//! | Condition | True while |
//! |---|---|
//! | `has_value()` | the entity has a state that reads as its type |
//! | `unavailable()` | the state is `unavailable` and the entity is loaded |
//! | `unknown()` | the state is `unknown` |
//! | `not_loaded()` | Home Assistant has only restored the entity from its registry (state `unavailable`, attribute `restored: true`): its integration has not loaded |
//! | `missing()` | Home Assistant has no entity with this id |
//!
//! `unavailable()` is false for an entity that is not loaded: while Home Assistant starts,
//! or while an integration fails to load, nothing looks as if it had dropped off. A state
//! that cannot be read as the handle's type is none of these; ask with [`when`] and
//! [`Reading::is_malformed`].
//!
//! **`not` is plain negation.** [`not`]`(PORCH.on())` (or `!PORCH.on()`) is true whenever
//! `PORCH.on()` is false, and so also while the light is unavailable, unknown, not loaded
//! or missing. "The light is off" is `PORCH.off()`; "there is no light to see" is
//! `not(PORCH.on())`.
//!
//! **Lists.** [`all`] of nothing is true and [`any`] of nothing is false, like
//! `Iterator::all` and `Iterator::any`.
//!
//! # Which handle has which condition
//!
//! Every handle type has the conditions of the first row: the ones in
//! [`entity`](crate::entity), the ones [`define_handle!`](crate::define_handle) makes,
//! [`Sensor<T>`], [`GenericEntity`] and a bare [`EntityId`]. The others follow one rule:
//! each `is_x()` of a handle's state type is the condition `x()` of the handle, numbers can
//! be compared, and a select can be asked for its option.
//!
//! | Handle types | Conditions |
//! |---|---|
//! | every one | `is(\|state\| ..)`, `state_is("text")`, `has_value()`, `unavailable()`, `unknown()`, `not_loaded()`, `missing()` |
//! | `Light`, `Switch`, `BinarySensor`, `InputBoolean`, `Fan`, `Script`, `Automation`, `Remote`, `Update`, `Humidifier`, `WaterHeater`, `Schedule` | `on()`, `off()` |
//! | `Sensor<f64>`, `Sensor<i64>`, `Number`, `InputNumber`, `Counter` | `above(x)`, `below(x)`, `between(low, high)` |
//! | `Select`, `InputSelect` | `option_is("text")` |
//! | `Person`, `DeviceTracker` | `home()`, `not_home()`, `in_zone(ZONE)`, `not_in_zone(ZONE)` |
//! | `Zone` | `occupied()`, `unoccupied()` |
//! | `Calendar` | `event_active()` |
//! | `Todo` | `all_completed()`; `above(x)`, `below(x)`, `between(low, high)` on how many items need doing |
//! | `MediaPlayer` | `playing()`, `off()` |
//! | `Cover` | `open()`, `closed()` |
//! | `Lock` | `locked()`, `unlocked()` |
//! | `Vacuum` | `cleaning()`, `docked()` |
//! | `AlarmControlPanel` | `armed()`, `armed_home()`, `armed_away()`, `armed_night()`, `armed_vacation()`, `armed_custom_bypass()`, `disarmed()`, `triggered()` |
//! | `WaterHeater` | `mode_is(WaterHeaterMode::Eco)` |
//! | `Humidifier` | `humidifying()`, `drying()`, `mode_is("text")` |
//! | `LawnMower` | `mowing()`, `paused()`, `docked()`, `returning()`, `idle()`, `error()` |
//! | `Sun` | `above_horizon()`, `below_horizon()` |
//! | `Timer` | `active()`, `idle()` |
//! | `Climate`, `Weather`, `InputText`, `Text`, `Date`, `Time`, `Datetime`, `InputDatetime`, `Sensor<String>`, `Sensor<Timestamp>`, `Button`, `InputButton`, `Scene`, `Event`, made handles, `GenericEntity`, `EntityId` | only the first row |
//!
//! These are methods of the handle types themselves, so nothing has to be imported for
//! them. [`DOMAIN_CONDITIONS`] and [`HANDLE_CONDITIONS`] are the same table for the code
//! generator: a service with one of these names becomes a method with a trailing `_`
//! (`on_`), because the handle's own method would be called instead.
//!
//! For code that is generic over the handle type, the first row is also here as functions:
//! [`is`], [`state_is`], [`has_value`], [`unavailable`], [`unknown`], [`not_loaded`] and
//! [`missing`].
//!
//! # What does not compile
//!
//! A condition is a method of the handle type, so a question that makes no sense for a
//! domain is not there (E0599). A switch has no level, a cover is not on, and a light has no
//! options. The twin of each asks what the domain can be asked:
//!
//! ```
//! use crabode::entity::{Cover, Sensor};
//!
//! let _ = Sensor::<f64>::new("sensor.attic_temperature").above(28.0);
//! let _ = Cover::new("cover.garage").open();
//! ```
//!
//! ```compile_fail,E0599
//! use crabode::entity::Switch;
//!
//! let _ = Switch::new("switch.heater").above(28.0); // does not compile
//! ```
//!
//! ```compile_fail,E0599
//! use crabode::entity::Cover;
//!
//! let _ = Cover::new("cover.garage").on(); // does not compile
//! ```
//!
//! ```compile_fail,E0599
//! use crabode::entity::Light;
//!
//! let _ = Light::new("light.porch").option_is("warm"); // does not compile
//! ```
//!
//! The type a sensor is read as decides too: a number can be compared, text cannot
//! (E0599: `above` exists for `Sensor<f64>` and `Sensor<i64>`).
//!
//! ```compile_fail,E0599
//! use crabode::entity::Sensor;
//!
//! let _ = Sensor::<String>::new("sensor.washer_state").above(3.0); // does not compile
//! ```
//!
//! The closure of [`when`] is given the readings of exactly the entities it names, as the type
//! of each says. A closure for one entity cannot be given two (E0308), and a number is not
//! text (E0277). The twin takes two and compares numbers:
//!
//! ```
//! use crabode::condition::when;
//! use crabode::entity::Sensor;
//!
//! const ATTIC: Sensor<f64> = Sensor::new("sensor.attic_temperature");
//! const CELLAR: Sensor<f64> = Sensor::new("sensor.cellar_temperature");
//! let _ = when((ATTIC, CELLAR), |(attic, cellar)| attic.is_and(|a| cellar.is_and(|c| a.value() > c.value())));
//! ```
//!
//! ```compile_fail,E0308
//! use crabode::condition::when;
//! use crabode::entity::Sensor;
//!
//! const ATTIC: Sensor<f64> = Sensor::new("sensor.attic_temperature");
//! const CELLAR: Sensor<f64> = Sensor::new("sensor.cellar_temperature");
//! let _ = when((ATTIC, CELLAR), |(attic,)| attic.is_unavailable()); // does not compile
//! ```
//!
//! ```compile_fail,E0277
//! use crabode::condition::when;
//! use crabode::entity::Sensor;
//!
//! const ATTIC: Sensor<f64> = Sensor::new("sensor.attic_temperature");
//! let _ = when(ATTIC, |attic| attic.is_and(|attic| *attic.value() == "warm")); // does not compile
//! ```

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use crate::cache::StateView;
use crate::entity::{
    AlarmControlPanel, Automation, BinarySensor, Calendar, Counter, Cover, DeviceTracker, Entity,
    EntityId, Fan, GenericEntity, Humidifier, InputBoolean, InputNumber, InputSelect, LawnMower,
    Light, Lock, MediaPlayer, Number, Person, Remote, Schedule, Script, Select, Sensor, Sun,
    Switch, Timer, Todo, Update, Vacuum, WaterHeater, Zone,
};
use crate::state::{Reading, SensorValue, TextState, WaterHeaterMode};

/// A question about the states that is true or false at any moment. See the
/// [module documentation](self) for how one is made and what is true when.
///
/// Cloning is cheap: the clones share one description.
///
/// # Examples
///
/// ```
/// use crabode::entity::{BinarySensor, Light};
///
/// const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
/// const PORCH: Light = Light::new("light.porch");
///
/// // Conditions combine, and know which entities they look at.
/// let wanted = PORCH_MOTION.on().and(PORCH.off());
/// assert_eq!(wanted.entities().len(), 2);
/// ```
#[derive(Clone)]
#[must_use = "a condition does nothing until it is waited for or asked with `holds`"]
pub struct Condition {
    node: Arc<Node>,
}

enum Node {
    Test(Test),
    Not(Condition),
    All(Box<[Condition]>),
    Any(Box<[Condition]>),
}

/// A test over the states of some entities.
#[expect(clippy::struct_field_names)]
struct Test {
    entities: Box<[EntityId]>,
    /// The name of the constructor, for `Debug`.
    name: &'static str,
    /// What the constructor was given besides the entities, for `Debug`.
    argument: Option<String>,
    test: Box<TestFn>,
}

/// What a [`Test`] asks of the states.
type TestFn = dyn Fn(&dyn StateView) -> bool + Send + Sync;

impl Condition {
    fn new(node: Node) -> Self {
        Self {
            node: Arc::new(node),
        }
    }

    /// Whether the condition is true in `states`: the whole [`StateCache`](crate::StateCache),
    /// or the view of a [`Watch`](crate::live::Watch) that follows at least
    /// [the entities of this condition](Self::entities).
    ///
    /// ```
    /// use crabode::StateCache;
    /// use crabode::entity::Light;
    /// use serde_json::json;
    ///
    /// const PORCH: Light = Light::new("light.porch");
    ///
    /// let mut cache = StateCache::new();
    /// assert!(PORCH.missing().holds(&cache));
    /// cache.apply(&json!({"a": {"light.porch": {"s": "on", "a": {}, "lc": 1.0}}}))?;
    /// assert!(PORCH.on().holds(&cache));
    /// assert!(!PORCH.off().holds(&cache));
    /// # Ok::<(), crabode::cache::CacheError>(())
    /// ```
    #[must_use]
    pub fn holds(&self, states: &dyn StateView) -> bool {
        match &*self.node {
            Node::Test(test) => (test.test)(states),
            Node::Not(condition) => !condition.holds(states),
            Node::All(conditions) => conditions.iter().all(|condition| condition.holds(states)),
            Node::Any(conditions) => conditions.iter().any(|condition| condition.holds(states)),
        }
    }

    /// The entities the condition reads: nothing else can change its answer.
    #[must_use]
    pub fn entities(&self) -> BTreeSet<EntityId> {
        let mut entities = BTreeSet::new();
        self.collect(&mut entities);
        entities
    }

    fn collect(&self, entities: &mut BTreeSet<EntityId>) {
        match &*self.node {
            Node::Test(test) => entities.extend(test.entities.iter().copied()),
            Node::Not(condition) => condition.collect(entities),
            Node::All(conditions) | Node::Any(conditions) => {
                for condition in conditions {
                    condition.collect(entities);
                }
            }
        }
    }

    /// True while both are true.
    pub fn and(self, other: Condition) -> Condition {
        all([self, other])
    }

    /// True while at least one of the two is true.
    pub fn or(self, other: Condition) -> Condition {
        any([self, other])
    }
}

impl std::ops::Not for Condition {
    type Output = Condition;

    /// The same as [`not`].
    fn not(self) -> Condition {
        not(self)
    }
}

impl fmt::Display for Condition {
    /// The condition as it was built, with the ids of its entities:
    /// `all(on(binary_sensor.porch_motion), not(on(light.porch)))`. A closure is shown as
    /// `..`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn list(f: &mut fmt::Formatter<'_>, name: &str, conditions: &[Condition]) -> fmt::Result {
            write!(f, "{name}(")?;
            for (index, condition) in conditions.iter().enumerate() {
                if index > 0 {
                    f.write_str(", ")?;
                }
                fmt::Display::fmt(condition, f)?;
            }
            f.write_str(")")
        }

        match &*self.node {
            Node::Test(test) => {
                write!(f, "{}(", test.name)?;
                let entities = test
                    .entities
                    .iter()
                    .map(|entity| -> &str { entity.as_str() });
                for (index, part) in entities.chain(test.argument.as_deref()).enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    f.write_str(part)?;
                }
                f.write_str(")")
            }
            Node::Not(condition) => write!(f, "not({condition})"),
            Node::All(conditions) => list(f, "all", conditions),
            Node::Any(conditions) => list(f, "any", conditions),
        }
    }
}

impl fmt::Debug for Condition {
    /// Like `Display`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

// ---------------------------------------------------------------------------------------
// Several conditions
// ---------------------------------------------------------------------------------------

/// True while every one of `conditions` is true. With no condition at all it is true.
///
/// ```
/// use crabode::condition::all;
/// use crabode::entity::Light;
///
/// const SPOT_A: Light = Light::new("light.studio_spot_a");
/// const SPOT_B: Light = Light::new("light.studio_spot_b");
///
/// let both_lost_power = all([SPOT_A.unavailable(), SPOT_B.unavailable()]);
/// let all_off = all([SPOT_A, SPOT_B].map(Light::off));
/// # let _ = (both_lost_power, all_off);
/// ```
pub fn all(conditions: impl IntoIterator<Item = Condition>) -> Condition {
    Condition::new(Node::All(conditions.into_iter().collect()))
}

/// True while at least one of `conditions` is true. With no condition at all it is false.
pub fn any(conditions: impl IntoIterator<Item = Condition>) -> Condition {
    Condition::new(Node::Any(conditions.into_iter().collect()))
}

/// True while `condition` is false, whatever the reason.
///
/// A condition about a value is false without a value, so `not(PORCH.on())` is true while
/// the light is off and also while it is unavailable, unknown, not loaded or missing. To
/// ask whether the light is off, use `PORCH.off()`.
///
/// `!condition` is the same.
pub fn not(condition: Condition) -> Condition {
    Condition::new(Node::Not(condition))
}

// ---------------------------------------------------------------------------------------
// A closure over some entities
// ---------------------------------------------------------------------------------------

/// The entities a [`when`] condition reads: one handle, a tuple of up to eight handles (of
/// any types), or an array, a `Vec` or a `&'static` slice of handles of one type.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not something a condition can read",
    label = "not an entity handle, or a tuple, an array, a `Vec` or a slice of them",
    note = "a handle is `Copy`: pass it as it is, not by reference (`(PORCH, HALL)`, not \
            `(&PORCH, &HALL)`)",
    note = "a tuple holds two to eight handles"
)]
pub trait Entities {
    /// What the closure is given: the [`Reading`] of each entity, in the same shape (a
    /// tuple for a tuple, an array for an array, a `Vec` for a `Vec` and for a slice).
    type Readings;

    /// The ids of the entities.
    fn ids(&self) -> Vec<EntityId>;

    /// Reads every entity from `states`.
    fn read(&self, states: &dyn StateView) -> Self::Readings;
}

fn read<E: Entity>(entity: E, states: &dyn StateView) -> Reading<E::State> {
    Reading::from_raw(states.get_raw(entity.id()))
}

impl<E: Entity> Entities for E {
    type Readings = Reading<E::State>;

    fn ids(&self) -> Vec<EntityId> {
        vec![self.id()]
    }

    fn read(&self, states: &dyn StateView) -> Self::Readings {
        read(*self, states)
    }
}

macro_rules! entities_for_tuples {
    ($( ($($entity:ident),+); )+) => {
        $(
            impl<$($entity: Entity),+> Entities for ($($entity,)+) {
                type Readings = ($(Reading<$entity::State>,)+);

                fn ids(&self) -> Vec<EntityId> {
                    #[expect(non_snake_case)]
                    let ($($entity,)+) = self;
                    vec![$($entity.id()),+]
                }

                fn read(&self, states: &dyn StateView) -> Self::Readings {
                    #[expect(non_snake_case)]
                    let ($($entity,)+) = self;
                    ($(read(*$entity, states),)+)
                }
            }
        )+
    };
}

entities_for_tuples! {
    (A, B);
    (A, B, C);
    (A, B, C, D);
    (A, B, C, D, E);
    (A, B, C, D, E, F);
    (A, B, C, D, E, F, G);
    (A, B, C, D, E, F, G, H);
}

impl<E: Entity, const N: usize> Entities for [E; N] {
    type Readings = [Reading<E::State>; N];

    fn ids(&self) -> Vec<EntityId> {
        self.iter().map(Entity::id).collect()
    }

    fn read(&self, states: &dyn StateView) -> Self::Readings {
        self.map(|entity| read(entity, states))
    }
}

impl<E: Entity> Entities for Vec<E> {
    type Readings = Vec<Reading<E::State>>;

    fn ids(&self) -> Vec<EntityId> {
        self.iter().map(Entity::id).collect()
    }

    fn read(&self, states: &dyn StateView) -> Self::Readings {
        self.iter().map(|entity| read(*entity, states)).collect()
    }
}

impl<E: Entity> Entities for &'static [E] {
    type Readings = Vec<Reading<E::State>>;

    fn ids(&self) -> Vec<EntityId> {
        self.iter().map(Entity::id).collect()
    }

    fn read(&self, states: &dyn StateView) -> Self::Readings {
        self.iter().map(|entity| read(*entity, states)).collect()
    }
}

/// A condition from a closure over the readings of some entities: true while `test` says
/// so.
///
/// `entities` is everything the condition reads, and `test` is given exactly their
/// [`Reading`]s, so it cannot depend on an entity that a wait would not follow. A reading
/// says whether there is a value, and nothing is decided for the closure: an entity that
/// is unavailable or missing comes as that.
///
/// ```
/// use crabode::condition::when;
/// use crabode::entity::{Light, Sensor};
///
/// const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");
/// const CELLAR_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.cellar_temperature");
/// const STUDIO_SPOTS: [Light; 3] = [
///     Light::new("light.studio_spot_a"),
///     Light::new("light.studio_spot_b"),
///     Light::new("light.studio_spot_c"),
/// ];
///
/// // Two entities compared with each other.
/// let attic_much_warmer = when(
///     (ATTIC_TEMPERATURE, CELLAR_TEMPERATURE),
///     |(attic, cellar)| match (attic.value(), cellar.value()) {
///         (Some(attic), Some(cellar)) => attic.value() - cellar.value() > 5.0,
///         _ => false,
///     },
/// );
/// // A count over a list.
/// let two_spots_on = when(STUDIO_SPOTS, |spots| {
///     spots.iter().filter(|spot| spot.is_and(|spot| spot.is_on())).count() >= 2
/// });
/// // One entity, when the reason it has no value matters.
/// let gone_or_off = when(STUDIO_SPOTS[0], |spot| {
///     spot.is_unavailable() || spot.is_and(|spot| spot.is_off())
/// });
/// # let _ = (attic_much_warmer, two_spots_on, gone_or_off);
/// ```
///
/// `test` should be quick and must not wait or block: a wait calls it after every change
/// to one of the entities.
pub fn when<S>(entities: S, test: impl Fn(S::Readings) -> bool + Send + Sync + 'static) -> Condition
where
    S: Entities + Send + Sync + 'static,
{
    Condition::new(Node::Test(Test {
        entities: entities.ids().into(),
        name: "when",
        argument: Some("..".to_owned()),
        test: Box::new(move |states| test(entities.read(states))),
    }))
}

/// A condition over the reading of one entity, with the name it is shown by.
fn reading_is<E: Entity>(
    entity: E,
    name: &'static str,
    argument: Option<String>,
    test: impl Fn(Reading<E::State>) -> bool + Send + Sync + 'static,
) -> Condition {
    Condition::new(Node::Test(Test {
        entities: [entity.id()].into(),
        name,
        argument,
        test: Box::new(move |states| test(read(entity, states))),
    }))
}

/// A condition over the value of one entity: false without a value.
fn value_is<E: Entity>(
    entity: E,
    name: &'static str,
    argument: Option<String>,
    test: impl Fn(&E::State) -> bool + Send + Sync + 'static,
) -> Condition {
    reading_is(entity, name, argument, move |reading| reading.is_and(&test))
}

// ---------------------------------------------------------------------------------------
// The conditions every entity has
// ---------------------------------------------------------------------------------------

/// True while `entity` has a value and `test` holds for it. The same as the method `is` of
/// every handle type, for code that is generic over the handle.
///
/// Without a value (unavailable, unknown, not loaded, missing, or a state that cannot be
/// read as the handle's type) the condition is false and `test` is not called.
pub fn is<E: Entity>(
    entity: E,
    test: impl Fn(&E::State) -> bool + Send + Sync + 'static,
) -> Condition {
    value_is(entity, "is", Some("..".to_owned()), test)
}

/// True while the state of `entity`, as text, is exactly `state`. The same as the method
/// `state_is` of every handle type.
///
/// The text is compared as Home Assistant has it, whatever type the handle reads it as. An
/// entity without a value has no state to compare: the condition is never true for
/// `unavailable` and `unknown`, which are asked for with [`unavailable`] and [`unknown`].
pub fn state_is(entity: impl Entity, state: impl Into<String>) -> Condition {
    let state = state.into();
    let entity = entity.id();
    reading_is(
        entity,
        "state_is",
        Some(format!("{state:?}")),
        move |reading: Reading<TextState>| reading.is_and(|text| text.state() == state),
    )
}

/// True while `entity` has a value: a state that reads as the handle's type. The same as
/// the method `has_value` of every handle type.
pub fn has_value(entity: impl Entity) -> Condition {
    reading_is(entity, "has_value", None, |reading| reading.has_value())
}

/// True while the state of `entity` is `unavailable` and the entity is loaded. The same as
/// the method `unavailable` of every handle type.
///
/// False for an entity that Home Assistant has only restored from its registry (see
/// [`not_loaded`]), so a restart of Home Assistant does not look like devices dropping
/// off. False for an entity that is missing.
pub fn unavailable(entity: impl Entity) -> Condition {
    // Availability does not depend on the type the state is read as.
    reading_is(entity.id(), "unavailable", None, |reading| {
        reading.is_unavailable()
    })
}

/// True while the state of `entity` is `unknown`: the entity is there and has no value
/// (yet). The same as the method `unknown` of every handle type.
pub fn unknown(entity: impl Entity) -> Condition {
    reading_is(entity.id(), "unknown", None, |reading| reading.is_unknown())
}

/// True while Home Assistant has only restored `entity` from its registry.
///
/// That is: the integration has not loaded (state `unavailable` with the attribute
/// `restored: true`). The same as the method `not_loaded` of every handle type.
pub fn not_loaded(entity: impl Entity) -> Condition {
    reading_is(entity.id(), "not_loaded", None, |reading| {
        reading.is_not_loaded()
    })
}

/// True while Home Assistant has no entity with the id of `entity`. The same as the method
/// `missing` of every handle type.
pub fn missing(entity: impl Entity) -> Condition {
    reading_is(entity.id(), "missing", None, |reading| reading.is_missing())
}

/// The names of the conditions that every handle type has as methods (see the
/// [module documentation](self#which-handle-has-which-condition)). Sorted.
///
/// For the code generator: a service of one of these names would not be reached as a
/// method of a handle.
pub const HANDLE_CONDITIONS: &[&str] = &[
    "has_value",
    "is",
    "missing",
    "not_loaded",
    "state_is",
    "unavailable",
    "unknown",
];

/// The conditions that every handle type has, as methods: the body of an `impl` block.
///
/// Used by the handle types of this crate and by [`define_handle!`](crate::define_handle).
/// Every path is written out, because the type it expands in may be called `String` or
/// `Send`.
#[doc(hidden)]
#[macro_export]
macro_rules! __handle_conditions {
    () => {
        /// A condition that is true while this entity has a value and `test` holds for it.
        ///
        /// Without a value (unavailable, unknown, not loaded, missing, or a state that
        /// cannot be read as this handle's type) the condition is false and `test` is not
        /// called. See `crabode_runtime::condition`.
        pub fn is(
            self,
            test: impl ::core::ops::Fn(&<Self as $crate::entity::Entity>::State) -> bool
            + ::core::marker::Send
            + ::core::marker::Sync
            + 'static,
        ) -> $crate::condition::Condition {
            $crate::condition::is(self, test)
        }

        /// A condition that is true while the state of this entity, as text, is exactly
        /// `state`.
        ///
        /// Never true for `unavailable` and `unknown`: an entity without a value has no
        /// state to compare. Ask for those with `unavailable()` and `unknown()`.
        pub fn state_is(
            self,
            state: impl ::core::convert::Into<::std::string::String>,
        ) -> $crate::condition::Condition {
            $crate::condition::state_is(self, state)
        }

        /// A condition that is true while this entity has a value: a state that reads as
        /// this handle's type.
        pub fn has_value(self) -> $crate::condition::Condition {
            $crate::condition::has_value(self)
        }

        /// A condition that is true while the state of this entity is `unavailable` and
        /// the entity is loaded.
        ///
        /// False while Home Assistant has only restored the entity from its registry (see
        /// `not_loaded()`), and false for an entity that is missing.
        pub fn unavailable(self) -> $crate::condition::Condition {
            $crate::condition::unavailable(self)
        }

        /// A condition that is true while the state of this entity is `unknown`.
        pub fn unknown(self) -> $crate::condition::Condition {
            $crate::condition::unknown(self)
        }

        /// A condition that is true while Home Assistant has only restored this entity
        /// from its registry: its integration has not loaded.
        pub fn not_loaded(self) -> $crate::condition::Condition {
            $crate::condition::not_loaded(self)
        }

        /// A condition that is true while Home Assistant has no entity with this id.
        pub fn missing(self) -> $crate::condition::Condition {
            $crate::condition::missing(self)
        }
    };
}

// The handle types made by a macro get these where they are defined (`entity`).
impl EntityId {
    crate::__handle_conditions!();
}

impl GenericEntity {
    crate::__handle_conditions!();
}

impl<T: SensorValue> Sensor<T> {
    crate::__handle_conditions!();
}

// ---------------------------------------------------------------------------------------
// The conditions of each domain
// ---------------------------------------------------------------------------------------

/// The names of the conditions that the handle type of a domain has as methods besides
/// [`HANDLE_CONDITIONS`], as `(domain, names)`: both sorted. A domain that is not listed
/// has none.
///
/// For the code generator, like [`HANDLE_CONDITIONS`]. For a reader, the table in the
/// [module documentation](self#which-handle-has-which-condition) says the same.
pub const DOMAIN_CONDITIONS: &[(&str, &[&str])] = &[
    (
        "alarm_control_panel",
        &[
            "armed",
            "armed_away",
            "armed_custom_bypass",
            "armed_home",
            "armed_night",
            "armed_vacation",
            "disarmed",
            "triggered",
        ],
    ),
    ("automation", &["off", "on"]),
    ("binary_sensor", &["off", "on"]),
    ("calendar", &["event_active"]),
    ("counter", &["above", "below", "between"]),
    ("cover", &["closed", "open"]),
    (
        "device_tracker",
        &["home", "in_zone", "not_home", "not_in_zone"],
    ),
    ("fan", &["off", "on"]),
    (
        "humidifier",
        &["drying", "humidifying", "mode_is", "off", "on"],
    ),
    ("input_boolean", &["off", "on"]),
    ("input_number", &["above", "below", "between"]),
    ("input_select", &["option_is"]),
    (
        "lawn_mower",
        &["docked", "error", "idle", "mowing", "paused", "returning"],
    ),
    ("light", &["off", "on"]),
    ("lock", &["locked", "unlocked"]),
    ("media_player", &["off", "playing"]),
    ("number", &["above", "below", "between"]),
    ("person", &["home", "in_zone", "not_home", "not_in_zone"]),
    ("remote", &["off", "on"]),
    ("schedule", &["off", "on"]),
    ("script", &["off", "on"]),
    ("select", &["option_is"]),
    ("sensor", &["above", "below", "between"]),
    ("sun", &["above_horizon", "below_horizon"]),
    ("switch", &["off", "on"]),
    ("timer", &["active", "idle"]),
    ("todo", &["above", "all_completed", "below", "between"]),
    ("update", &["off", "on"]),
    ("vacuum", &["cleaning", "docked"]),
    ("water_heater", &["mode_is", "off", "on"]),
    ("zone", &["occupied", "unoccupied"]),
];

/// Conditions that are a predicate of the state type: `$name()` is true while the entity
/// has a value and its `$predicate()` is true.
macro_rules! predicates {
    (@one $handle:ty => { $( $(#[$doc:meta])* $name:ident = $predicate:ident; )+ }) => {
        impl $handle {
            $(
                $(#[$doc])*
                ///
                /// False while the entity has no value: unavailable, unknown, not loaded
                /// or missing. See [`condition`](crate::condition).
                pub fn $name(self) -> Condition {
                    value_is(self, stringify!($name), None, |state| state.$predicate())
                }
            )+
        }
    };
    ($($handle:ty),+ => $methods:tt) => {
        $( predicates!(@one $handle => $methods); )+
    };
}

predicates!(
    Light, Switch, BinarySensor, InputBoolean, Fan, Script, Automation, Remote, Update, Humidifier,
    WaterHeater, Schedule => {
        /// A condition that is true while this entity is on.
        on = is_on;
        /// A condition that is true while this entity is off.
        ///
        /// Not the same as `not(on())`, which is also true while there is no value.
        off = is_off;
    }
);

predicates!(Person, DeviceTracker => {
    /// A condition that is true while they are home.
    home = is_home;
    /// A condition that is true while they are away and in no zone (`not_home`).
    ///
    /// Not the same as `not(home())`, which is also true in another zone and while there
    /// is no value.
    not_home = is_not_home;
});

predicates!(MediaPlayer => {
    /// A condition that is true while the player is playing.
    playing = is_playing;
    /// A condition that is true while the player is off.
    off = is_off;
});

predicates!(Cover => {
    /// A condition that is true while the cover is open (not: opening). This asks; the
    /// service that opens a cover is `open_cover`.
    open = is_open;
    /// A condition that is true while the cover is closed (not: closing).
    closed = is_closed;
});

predicates!(Lock => {
    /// A condition that is true while the lock is locked. Everything else, `jammed`
    /// included, is not.
    locked = is_locked;
    /// A condition that is true while the lock is unlocked (not: unlocking, open or
    /// jammed).
    unlocked = is_unlocked;
});

predicates!(Vacuum => {
    /// A condition that is true while the vacuum is cleaning.
    cleaning = is_cleaning;
    /// A condition that is true while the vacuum is in its dock.
    docked = is_docked;
});

predicates!(AlarmControlPanel => {
    /// A condition that is true while the panel is armed in any of the five ways (not:
    /// arming or pending).
    armed = is_armed;
    /// A condition that is true while it is armed with someone home.
    armed_home = is_armed_home;
    /// A condition that is true while it is armed with nobody home.
    armed_away = is_armed_away;
    /// A condition that is true while it is armed for the night.
    armed_night = is_armed_night;
    /// A condition that is true while it is armed for a holiday.
    armed_vacation = is_armed_vacation;
    /// A condition that is true while it is armed with some zones left out.
    armed_custom_bypass = is_armed_custom_bypass;
    /// A condition that is true while it is disarmed (not: disarming).
    disarmed = is_disarmed;
    /// A condition that is true while the alarm has gone off.
    triggered = is_triggered;
});

predicates!(Humidifier => {
    /// A condition that is true while it is adding moisture (its `action`).
    humidifying = is_humidifying;
    /// A condition that is true while it is removing moisture (its `action`).
    drying = is_drying;
});

predicates!(LawnMower => {
    /// A condition that is true while the mower is mowing.
    mowing = is_mowing;
    /// A condition that is true while it is paused.
    paused = is_paused;
    /// A condition that is true while it is in its dock.
    docked = is_docked;
    /// A condition that is true while it is on its way back to the dock.
    returning = is_returning;
    /// A condition that is true while it stands still, not docked.
    idle = is_idle;
    /// A condition that is true while it is stuck or failing.
    error = is_error;
});

predicates!(Calendar => {
    /// A condition that is true while one of its events is going on.
    event_active = is_event_active;
});

predicates!(Todo => {
    /// A condition that is true while no item needs doing.
    all_completed = is_all_completed;
});

predicates!(Zone => {
    /// A condition that is true while someone (a `person`) is in the zone.
    occupied = is_occupied;
    /// A condition that is true while nobody is in the zone.
    ///
    /// Not the same as `not(occupied())`, which is also true while there is no value.
    unoccupied = is_unoccupied;
});

predicates!(Sun => {
    /// A condition that is true while the sun is up.
    above_horizon = is_above_horizon;
    /// A condition that is true while the sun is down.
    below_horizon = is_below_horizon;
});

predicates!(Timer => {
    /// A condition that is true while the timer is running.
    active = is_active;
    /// A condition that is true while the timer is neither running nor paused.
    idle = is_idle;
});

/// A sensor value that can be compared with a number: `f64` and `i64`. A `Sensor` of one
/// of these has the conditions `above`, `below` and `between`.
pub trait Numeric: SensorValue + sealed::Sealed {
    /// The value as a float.
    fn to_f64(&self) -> f64;
}

impl Numeric for f64 {
    fn to_f64(&self) -> f64 {
        *self
    }
}

impl Numeric for i64 {
    /// The nearest float: exact up to 2^53.
    #[expect(clippy::cast_precision_loss)]
    fn to_f64(&self) -> f64 {
        *self as f64
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for f64 {}
    impl Sealed for i64 {}
}

/// The conditions on a number, for a handle whose value `$value` turns into an `f64`.
macro_rules! numeric {
    ([$($generics:tt)*] $handle:ty, $state:ident => $value:expr) => {
        impl<$($generics)*> $handle {
            /// A condition that is true while the value is greater than `limit`.
            ///
            /// False while there is no value, which includes a state that is not a number.
            /// See [`condition`](crate::condition).
            pub fn above(self, limit: f64) -> Condition {
                value_is(self, "above", Some(limit.to_string()), move |$state| {
                    $value > limit
                })
            }

            /// A condition that is true while the value is less than `limit`.
            ///
            /// False while there is no value, which includes a state that is not a number.
            /// Not the same as `not(above(limit))`, which is also true at exactly `limit`
            /// and while there is no value.
            pub fn below(self, limit: f64) -> Condition {
                value_is(self, "below", Some(limit.to_string()), move |$state| {
                    $value < limit
                })
            }

            /// A condition that is true while the value is from `low` to `high`, both
            /// included.
            ///
            /// False while there is no value, which includes a state that is not a number.
            pub fn between(self, low: f64, high: f64) -> Condition {
                let argument = format!("{low}, {high}");
                value_is(self, "between", Some(argument), move |$state| {
                    (low..=high).contains(&$value)
                })
            }
        }
    };
}

numeric!([T: Numeric] Sensor<T>, state => state.value().to_f64());
numeric!([] Number, state => state.value());
numeric!([] InputNumber, state => state.value());
numeric!([] Counter, state => Numeric::to_f64(&state.value()));
numeric!([] Todo, state => f64::from(state.incomplete()));

/// The condition on the chosen option.
macro_rules! option_is {
    ($($handle:ty),+) => {
        $(
            impl $handle {
                /// A condition that is true while the chosen option is exactly `option`.
                ///
                /// False while there is no value. See [`condition`](crate::condition).
                pub fn option_is(self, option: impl Into<String>) -> Condition {
                    let option = option.into();
                    let argument = format!("{option:?}");
                    value_is(self, "option_is", Some(argument), move |state| {
                        state.option() == option
                    })
                }
            }
        )+
    };
}

option_is!(Select, InputSelect);

impl WaterHeater {
    /// A condition that is true while the water heater is in `mode`.
    ///
    /// False while there is no value. See [`condition`](crate::condition).
    pub fn mode_is(self, mode: WaterHeaterMode) -> Condition {
        let argument = mode.to_string();
        value_is(self, "mode_is", Some(argument), move |state| {
            *state.mode() == mode
        })
    }
}

impl Humidifier {
    /// A condition that is true while the humidifier's mode is exactly `mode`.
    ///
    /// False while there is no value. See [`condition`](crate::condition).
    pub fn mode_is(self, mode: impl Into<String>) -> Condition {
        let mode = mode.into();
        let argument = format!("{mode:?}");
        value_is(self, "mode_is", Some(argument), move |state| {
            state.mode() == Some(mode.as_str())
        })
    }
}

/// The conditions on the zones someone is in.
macro_rules! in_zone {
    ($($handle:ty),+) => {
        $(
            impl $handle {
                /// A condition that is true while they are in `zone`, by the attribute
                /// `in_zones` (Home Assistant 2026.5 and later; never true before).
                ///
                /// False while there is no value. See [`condition`](crate::condition).
                pub fn in_zone(self, zone: Zone) -> Condition {
                    value_is(self, "in_zone", Some(zone.to_string()), move |state| {
                        state.is_in_zone(zone)
                    })
                }

                /// A condition that is true while they are not in `zone`, by the attribute
                /// `in_zones` (Home Assistant 2026.5 and later; always true before).
                ///
                /// Not the same as `not(in_zone(zone))`, which is also true while there is no
                /// value.
                pub fn not_in_zone(self, zone: Zone) -> Condition {
                    value_is(self, "not_in_zone", Some(zone.to_string()), move |state| {
                        !state.is_in_zone(zone)
                    })
                }
            }
        )+
    };
}

in_zone!(Person, DeviceTracker);
