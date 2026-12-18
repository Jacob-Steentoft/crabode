//! The state cache: every entity's current state, kept up to date from the events of Home
//! Assistant's `subscribe_entities` command.
//!
//! [`StateCache`] is a plain data structure: no I/O, no locks, no clock. Feed it each event
//! with [`apply`](StateCache::apply) and read it. [`LiveStates`](crate::live::LiveStates)
//! does the feeding from a connection.
//!
//! # The event format
//!
//! One event is a JSON object with any of three keys:
//!
//! - `"a"`: entities added, as `{entity_id: state}`. The first event of a subscription is
//!   the full snapshot in this form.
//! - `"c"`: entities changed, as `{entity_id: {"+": changes, "-": {"a": [removed keys]}}}`.
//! - `"r"`: entities removed, as a list of ids.
//!
//! A state is compressed: `s` state string, `a` attributes, `c` context (the id as a bare
//! string, or an object with `id`, `parent_id`, `user_id`), `lc` last changed and `lu` last
//! updated, as seconds since the Unix epoch. An added state leaves `lu` out when it equals
//! `lc`. A `lu` or `lc` of `0` in a change or an added `lu` of `0` counts as absent, as in the
//! JavaScript client. A change carries `s` and `lc` when the state string changed (last updated is then
//! the same instant), otherwise `lu`; its `a` holds only the attributes that were added or
//! changed.
//!
//! Keys this module does not know are ignored.
//!
//! # A change for an entity the cache does not have
//!
//! Home Assistant leaves a state that it cannot write as JSON out of the snapshot, and still
//! sends the later changes of that entity. Such a change has nothing to apply to, so it is
//! skipped (as Home Assistant's own frontend does), counted, and named in what
//! [`apply`](StateCache::apply) returns. The entity stays [missing](Reading::Missing).

use std::collections::{BTreeMap, HashMap};
use std::ops::Bound;
use std::sync::Arc;

use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::entity::{Entity, EntityId, InvalidEntityId, TypedEntity};
use crate::features::{Features, HasFeatures};
use crate::state::{Context, RawState, Reading, TypedState};

/// An event that the cache could not apply.
///
/// The message names the place and the entity and says what is wrong. It never quotes a
/// state, an attribute or any other value from the event.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CacheError {
    /// The event, or one of its `a`, `c`, `r` parts, has the wrong JSON type.
    #[error("the `{part}` of a subscribe_entities event is not {expected}")]
    Event {
        /// `event`, `a`, `c` or `r`.
        part: &'static str,
        /// What it should be.
        expected: &'static str,
    },
    /// A key of `a` or `c`, or an element of `r`, is not an entity id.
    #[error("an entity id in the `{part}` of a subscribe_entities event is malformed: {problem}")]
    EntityId {
        /// `a`, `c` or `r`.
        part: &'static str,
        /// What is wrong with it.
        #[source]
        problem: InvalidEntityId,
    },
    /// The entry of one entity is malformed.
    #[error("subscribe_entities event, {entity}: {problem}")]
    Entity {
        /// The entity the entry is about.
        entity: EntityId,
        /// What is wrong with it.
        problem: EntryProblem,
    },
}

/// What is wrong with the entry of one entity in an event. See [`CacheError::Entity`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EntryProblem {
    /// A required field is absent.
    #[error("`{field}` is missing")]
    Missing {
        /// The field, such as `s`.
        field: &'static str,
    },
    /// A field has the wrong JSON type.
    #[error("`{field}` is not {expected}")]
    WrongType {
        /// The field, such as `lc` or `+.a`.
        field: &'static str,
        /// What it should be.
        expected: &'static str,
    },
    /// A time is not a number of seconds that is a point in time.
    #[error("`{field}` is not a point in time")]
    InvalidTime {
        /// The field: `lc` or `lu`.
        field: &'static str,
    },
}

/// One entity's state before and after one step of an event.
///
/// Cloning is cheap: the states are shared.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// The entity.
    pub entity: EntityId,
    /// The state before. `None`: the entity was not in the cache (it was added).
    pub old: Option<Arc<RawState>>,
    /// The state after. `None`: the entity was removed.
    pub new: Option<Arc<RawState>>,
}

impl Change {
    /// Whether the entity appeared: there was no state before.
    #[must_use]
    pub fn is_addition(&self) -> bool {
        self.old.is_none() && self.new.is_some()
    }

    /// Whether the entity disappeared: there is no state after.
    #[must_use]
    pub fn is_removal(&self) -> bool {
        self.new.is_none()
    }

    /// Whether the entity was there before and after, with another state string.
    /// False for an addition and for a removal.
    #[must_use]
    pub fn state_changed(&self) -> bool {
        matches!((&self.old, &self.new), (Some(old), Some(new)) if old.state != new.state)
    }

    /// Whether the entity was there before and after, with other attributes.
    /// False for an addition and for a removal. The state string may have changed as well:
    /// see [`only_attributes_changed`](Self::only_attributes_changed).
    #[must_use]
    pub fn attributes_changed(&self) -> bool {
        matches!(
            (&self.old, &self.new),
            (Some(old), Some(new)) if old.attributes != new.attributes
        )
    }

    /// Whether the attributes changed and the state string did not.
    #[must_use]
    pub fn only_attributes_changed(&self) -> bool {
        self.attributes_changed() && !self.state_changed()
    }

    /// The state before, read as an `S`. [`Reading::Missing`] for an addition.
    pub fn old_as<S: TypedState>(&self) -> Reading<S> {
        Reading::from_raw(self.old.as_ref())
    }

    /// The state after, read as an `S`. [`Reading::Missing`] for a removal.
    pub fn new_as<S: TypedState>(&self) -> Reading<S> {
        Reading::from_raw(self.new.as_ref())
    }

    /// The readings before and after, typed by a handle. `None` if this change is about
    /// another entity than `entity`.
    ///
    /// ```
    /// use crabode::cache::StateCache;
    /// use crabode::entity::Light;
    /// use serde_json::json;
    ///
    /// const PORCH: Light = Light::new("light.porch");
    /// const GARAGE: Light = Light::new("light.garage");
    ///
    /// let mut cache = StateCache::new();
    /// cache.apply(&json!({"a": {"light.porch": {"s": "unavailable", "a": {}, "lc": 1.0}}}))?;
    /// let applied = cache.apply(&json!({"c": {"light.porch": {"+": {"s": "on", "lc": 2.0}}}}))?;
    /// let change = &applied.changes[0];
    ///
    /// // "The porch light came back, and it is on."
    /// let came_back_on = change
    ///     .transition(PORCH)
    ///     .is_some_and(|(before, now)| before.is_unavailable() && now.is_and(|porch| porch.is_on()));
    /// assert!(came_back_on);
    /// assert!(change.transition(GARAGE).is_none());
    /// # Ok::<(), crabode::cache::CacheError>(())
    /// ```
    #[must_use]
    pub fn transition<E: Entity>(&self, entity: E) -> Option<Transition<E::State>> {
        (self.entity == entity.id()).then(|| (self.old_as(), self.new_as()))
    }
}

/// The readings of one entity before and after a change, in that order. See
/// [`Change::transition`].
pub type Transition<S> = (Reading<S>, Reading<S>);

/// What one event did to a [`StateCache`]. See [`StateCache::apply`].
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Applied {
    /// What changed, in the order it was applied.
    pub changes: Vec<Change>,
    /// The entities whose change was skipped because the cache does not have them, once
    /// per skipped change. Empty nearly always. See the
    /// [module documentation](self#a-change-for-an-entity-the-cache-does-not-have).
    pub skipped: Vec<EntityId>,
}

/// A set of entity states that can be read: the whole [`StateCache`], or the consistent
/// view of a [`Watch`](crate::live::Watch).
///
/// A condition is best written as a function of `&impl StateView`: it then reads every
/// entity from the same moment, wherever that view comes from.
///
/// ```
/// use crabode::StateView;
/// use crabode::entity::{BinarySensor, Light};
///
/// const PORCH: Light = Light::new("light.porch");
/// const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
///
/// fn lit_for_nobody(states: &impl StateView) -> bool {
///     states.get(PORCH).is_and(|porch| porch.is_on())
///         && states.get(PORCH_MOTION).is_and(|motion| motion.is_off())
/// }
/// # assert!(!lit_for_nobody(&crabode::StateCache::new()));
/// ```
pub trait StateView {
    /// The state of an entity as Home Assistant reported it. `None` if the view has no
    /// such entity.
    fn get_raw(&self, entity: EntityId) -> Option<&Arc<RawState>>;

    /// Reads an entity through its typed view.
    fn get<E: Entity>(&self, entity: E) -> Reading<E::State>
    where
        Self: Sized,
    {
        Reading::from_raw(self.get_raw(entity.id()))
    }
}

impl StateView for StateCache {
    fn get_raw(&self, entity: EntityId) -> Option<&Arc<RawState>> {
        self.get_raw(entity)
    }
}

/// The current state of every entity.
///
/// See the [module documentation](self) for the events it is built from.
///
/// The [view of a `Watch`](crate::live::Watch::view) is a `StateCache` too: one that holds
/// only the watched entities.
#[derive(Debug, Clone, Default)]
pub struct StateCache {
    states: BTreeMap<EntityId, Arc<RawState>>,
    skipped_changes: u64,
}

impl StateCache {
    /// An empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies one `subscribe_entities` event and returns what it changed, in the order it
    /// was applied: additions, then removals, then changes (the order Home Assistant's own
    /// frontend uses).
    ///
    /// Every added entity is a [`Change`] with no old state, the entities of the first
    /// snapshot included. An added entity that the cache already has replaces it. Removing
    /// an entity that the cache does not have changes nothing and returns nothing for it.
    ///
    /// A change (a `c` entry) for an entity that the cache does not have is skipped: it is
    /// named in [`Applied::skipped`] and counted in
    /// [`skipped_changes`](Self::skipped_changes), and the rest of the event is applied.
    /// Its content is not looked at.
    ///
    /// An entry for an entity with a new id that [`EntityId::parse`] no longer keeps
    /// ([`InvalidEntityId::TooMany`]) is left out and counted in
    /// [`skipped_changes`](Self::skipped_changes) too, the rest of the event is applied, and
    /// the limit is logged once at error level.
    ///
    /// # Errors
    ///
    /// A malformed event is refused as a whole: the cache is as it was before the call,
    /// and nothing is counted. After an error the cache may no longer mirror Home
    /// Assistant; the way back is a new subscription, whose first event is a full snapshot
    /// for a new cache.
    pub fn apply(&mut self, event: &Value) -> Result<Applied, CacheError> {
        let event = event.as_object().ok_or(CacheError::Event {
            part: "event",
            expected: "an object",
        })?;
        let mut pending = Pending {
            cache: &self.states,
            staged: HashMap::new(),
            changes: Vec::new(),
            skipped: Vec::new(),
            unkept: 0,
        };

        if let Some(added) = event.get("a") {
            let added = added.as_object().ok_or(CacheError::Event {
                part: "a",
                expected: "an object",
            })?;
            for (id, compressed) in added {
                let Some(entity) = pending.entity("a", id)? else {
                    continue;
                };
                let state =
                    added_state(compressed).map_err(|problem| in_entity(entity, problem))?;
                pending.set(entity, Some(Arc::new(state)));
            }
        }
        if let Some(removed) = event.get("r") {
            let removed = removed.as_array().ok_or(CacheError::Event {
                part: "r",
                expected: "an array",
            })?;
            for id in removed {
                let id = id.as_str().ok_or(CacheError::Event {
                    part: "r",
                    expected: "an array of strings",
                })?;
                let Some(entity) = pending.entity("r", id)? else {
                    continue;
                };
                if pending.current(entity).is_some() {
                    pending.set(entity, None);
                }
            }
        }
        if let Some(changed) = event.get("c") {
            let changed = changed.as_object().ok_or(CacheError::Event {
                part: "c",
                expected: "an object",
            })?;
            for (id, diff) in changed {
                let Some(entity) = pending.entity("c", id)? else {
                    continue;
                };
                let Some(old) = pending.current(entity) else {
                    pending.skipped.push(entity);
                    continue;
                };
                let state =
                    changed_state(old, diff).map_err(|problem| in_entity(entity, problem))?;
                pending.set(entity, Some(Arc::new(state)));
            }
        }

        let Pending {
            changes,
            skipped,
            unkept,
            ..
        } = pending;
        for change in &changes {
            self.apply_change(change);
        }
        self.skipped_changes += skipped.len() as u64 + unkept;
        Ok(Applied { changes, skipped })
    }

    /// How many changes were skipped, over the life of this cache, because they were for an
    /// entity that the cache does not have. See the
    /// [module documentation](self#a-change-for-an-entity-the-cache-does-not-have).
    #[must_use]
    pub fn skipped_changes(&self) -> u64 {
        self.skipped_changes
    }

    /// Makes the state of one entity what `change` says it is after.
    pub(crate) fn apply_change(&mut self, change: &Change) {
        match &change.new {
            Some(new) => self.states.insert(change.entity, Arc::clone(new)),
            None => self.states.remove(&change.entity),
        };
    }

    /// A cache with the same states (shared, not copied) and nothing skipped.
    pub(crate) fn snapshot(&self) -> Self {
        Self {
            states: self.states.clone(),
            skipped_changes: 0,
        }
    }

    /// A cache with only these entities, as far as this cache has them.
    pub(crate) fn subset<'a>(&self, entities: impl IntoIterator<Item = &'a EntityId>) -> Self {
        let states = entities
            .into_iter()
            .filter_map(|entity| Some((*entity, Arc::clone(self.states.get(entity)?))))
            .collect();
        Self {
            states,
            skipped_changes: 0,
        }
    }

    /// The state of an entity as Home Assistant reported it. `None` if the cache has no
    /// such entity.
    #[must_use]
    pub fn get_raw(&self, entity: EntityId) -> Option<&Arc<RawState>> {
        self.states.get(&entity)
    }

    /// Like [`get_raw`](Self::get_raw), for an id that is not an [`EntityId`] (yet). Unlike
    /// [`EntityId::parse`], looking up an id this way keeps nothing in memory.
    #[must_use]
    pub fn get_raw_by_str(&self, entity_id: &str) -> Option<(EntityId, &Arc<RawState>)> {
        let (entity, state) = self.states.get_key_value(entity_id)?;
        Some((*entity, state))
    }

    /// Reads an entity through its typed view.
    ///
    /// ```
    /// use crabode::cache::StateCache;
    /// use crabode::entity::Light;
    /// use serde_json::json;
    ///
    /// const PORCH: Light = Light::new("light.porch");
    ///
    /// let mut cache = StateCache::new();
    /// assert!(cache.get(PORCH).is_missing());
    /// cache.apply(&json!({"a": {"light.porch": {"s": "on", "a": {}, "c": "01J0", "lc": 1.0}}}))?;
    /// assert!(cache.get(PORCH).is_and(|light| light.is_on()));
    /// # Ok::<(), crabode::cache::CacheError>(())
    /// ```
    pub fn get<E: Entity>(&self, entity: E) -> Reading<E::State> {
        Reading::from_raw(self.get_raw(entity.id()))
    }

    /// What an entity can do: its `supported_features` as the flags of its domain. `None`
    /// if the cache has no such entity or the entity reports no features. Read whatever the
    /// state is, `unavailable` included, as Home Assistant keeps the attribute then.
    ///
    /// ```
    /// use crabode::cache::StateCache;
    /// use crabode::entity::Cover;
    /// use crabode::features::CoverFeatures;
    /// use serde_json::json;
    ///
    /// const GATE: Cover = Cover::new("cover.gate");
    ///
    /// let mut cache = StateCache::new();
    /// cache.apply(&json!({"a": {"cover.gate": {"s": "unavailable", "a": {"supported_features": 3}, "c": "01J0", "lc": 1.0}}}))?;
    /// assert_eq!(cache.supported_features(GATE), Some(CoverFeatures::OPEN | CoverFeatures::CLOSE));
    /// # Ok::<(), crabode::cache::CacheError>(())
    /// ```
    #[must_use]
    pub fn supported_features<E: HasFeatures>(&self, entity: E) -> Option<E::Features> {
        let bits = self.get_raw(entity.id())?.supported_features()?;
        Some(<E::Features as Features>::from_bits(bits))
    }

    /// Whether the cache has this entity.
    #[must_use]
    pub fn contains(&self, entity: EntityId) -> bool {
        self.states.contains_key(&entity)
    }

    /// The number of entities.
    #[must_use]
    pub fn len(&self) -> usize {
        self.states.len()
    }

    /// Whether the cache has no entity.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }

    /// Every entity and its state, ordered by entity id.
    pub fn iter(&self) -> impl Iterator<Item = (EntityId, &Arc<RawState>)> {
        self.states.iter().map(|(entity, state)| (*entity, state))
    }

    /// Every entity of one domain and its state, ordered by entity id.
    pub fn domain<'a>(
        &'a self,
        domain: &str,
    ) -> impl Iterator<Item = (EntityId, &'a Arc<RawState>)> + use<'a> {
        // Every id of the domain sorts from `domain.` up to, not including, `domain/`
        // (`/` is the character after `.`).
        let first = format!("{domain}.");
        let end = format!("{domain}/");
        self.states
            .range::<str, _>((
                Bound::Included(first.as_str()),
                Bound::Excluded(end.as_str()),
            ))
            .map(|(entity, state)| (*entity, state))
    }

    /// Every entity of the domain of the handle type `E`, as handle and typed reading,
    /// ordered by entity id: `cache.entities::<Light>()`.
    pub fn entities<E: TypedEntity>(&self) -> impl Iterator<Item = (E, Reading<E::State>)> + '_ {
        self.domain(E::DOMAIN).filter_map(|(entity, state)| {
            let handle = E::from_id(entity).ok()?;
            Some((handle, Reading::from_raw(Some(state))))
        })
    }
}

/// The steps of one event before they are committed: reads see the steps so far.
struct Pending<'a> {
    cache: &'a BTreeMap<EntityId, Arc<RawState>>,
    staged: HashMap<EntityId, Option<Arc<RawState>>>,
    changes: Vec<Change>,
    skipped: Vec<EntityId>,
    unkept: u64,
}

impl Pending<'_> {
    /// The id of an entity named in the `part` of the event. An entity that the cache
    /// already has, which is nearly every one, is found there without asking the interner.
    ///
    /// `None` when the interner keeps no more ids ([`InvalidEntityId::TooMany`]): the entry is
    /// left out and counted, and the rest of the event goes on.
    fn entity(&mut self, part: &'static str, id: &str) -> Result<Option<EntityId>, CacheError> {
        match self.cache.get_key_value(id) {
            Some((known, _)) => Ok(Some(*known)),
            None => match EntityId::parse(id) {
                Ok(entity) => Ok(Some(entity)),
                Err(InvalidEntityId::TooMany) => {
                    self.unkept += 1;
                    Ok(None)
                }
                Err(problem) => Err(CacheError::EntityId { part, problem }),
            },
        }
    }

    fn current(&self, entity: EntityId) -> Option<&Arc<RawState>> {
        match self.staged.get(&entity) {
            Some(staged) => staged.as_ref(),
            None => self.cache.get(&entity),
        }
    }

    fn set(&mut self, entity: EntityId, new: Option<Arc<RawState>>) {
        let old = self.current(entity).cloned();
        self.staged.insert(entity, new.clone());
        self.changes.push(Change { entity, old, new });
    }
}

fn in_entity(entity: EntityId, problem: EntryProblem) -> CacheError {
    CacheError::Entity { entity, problem }
}

fn wrong_type(field: &'static str, expected: &'static str) -> EntryProblem {
    EntryProblem::WrongType { field, expected }
}

/// A compressed state from the `a` part of an event.
fn added_state(compressed: &Value) -> Result<RawState, EntryProblem> {
    let compressed = compressed
        .as_object()
        .ok_or(wrong_type("the entry", "an object"))?;
    let state = match compressed.get("s") {
        Some(state) => state.as_str().ok_or(wrong_type("s", "a string"))?,
        None => return Err(EntryProblem::Missing { field: "s" }),
    };
    let last_changed = match compressed.get("lc") {
        Some(seconds) => time("lc", seconds)?,
        None => return Err(EntryProblem::Missing { field: "lc" }),
    };
    let last_updated = match compressed.get("lu").filter(|seconds| !is_zero(seconds)) {
        Some(seconds) => time("lu", seconds)?,
        None => last_changed,
    };
    let attributes = match compressed.get("a") {
        Some(attributes) => attributes
            .as_object()
            .ok_or(wrong_type("a", "an object"))?
            .clone(),
        None => Map::new(),
    };
    let mut context = Context::default();
    if let Some(compressed_context) = compressed.get("c") {
        merge_context(&mut context, compressed_context, "c")?;
    }
    Ok(RawState {
        state: state.to_owned(),
        attributes,
        last_changed,
        last_updated,
        context,
    })
}

/// The state after applying one entry of the `c` part of an event to `old`.
fn changed_state(old: &RawState, diff: &Value) -> Result<RawState, EntryProblem> {
    let diff = diff
        .as_object()
        .ok_or(wrong_type("the entry", "an object"))?;
    let mut new = old.clone();

    if let Some(additions) = diff.get("+") {
        let additions = additions.as_object().ok_or(wrong_type("+", "an object"))?;
        if let Some(state) = additions.get("s") {
            state
                .as_str()
                .ok_or(wrong_type("+.s", "a string"))?
                .clone_into(&mut new.state);
        }
        if let Some(context) = additions.get("c") {
            merge_context(&mut new.context, context, "+.c")?;
        }
        if let Some(seconds) = additions.get("lc").filter(|seconds| !is_zero(seconds)) {
            new.last_changed = time("lc", seconds)?;
            new.last_updated = new.last_changed;
        } else if let Some(seconds) = additions.get("lu").filter(|seconds| !is_zero(seconds)) {
            new.last_updated = time("lu", seconds)?;
        }
        if let Some(attributes) = additions.get("a") {
            let attributes = attributes
                .as_object()
                .ok_or(wrong_type("+.a", "an object"))?;
            for (key, value) in attributes {
                new.attributes.insert(key.clone(), value.clone());
            }
        }
    }
    if let Some(removals) = diff.get("-") {
        let removals = removals.as_object().ok_or(wrong_type("-", "an object"))?;
        if let Some(keys) = removals.get("a") {
            let keys = keys.as_array().ok_or(wrong_type("-.a", "an array"))?;
            for key in keys {
                let key = key
                    .as_str()
                    .ok_or(wrong_type("-.a", "an array of strings"))?;
                new.attributes.remove(key);
            }
        }
    }
    Ok(new)
}

/// Applies a compressed context: a bare string is the id and leaves the rest as it is; an
/// object sets the keys it has (`null` clears one).
fn merge_context(
    context: &mut Context,
    compressed: &Value,
    field: &'static str,
) -> Result<(), EntryProblem> {
    const EXPECTED: &str = "a string or an object of strings";
    match compressed {
        Value::String(id) => context.id = Some(id.clone()),
        Value::Object(parts) => {
            let slots = [
                ("id", &mut context.id),
                ("parent_id", &mut context.parent_id),
                ("user_id", &mut context.user_id),
            ];
            for (key, slot) in slots {
                match parts.get(key) {
                    None => {}
                    Some(Value::Null) => *slot = None,
                    Some(Value::String(value)) => *slot = Some(value.clone()),
                    Some(_) => return Err(wrong_type(field, EXPECTED)),
                }
            }
        }
        _ => return Err(wrong_type(field, EXPECTED)),
    }
    Ok(())
}

/// Whether `seconds` is the number 0, which the JavaScript client reads as "not there"
/// (`if (toAdd.lc)`, `lu && lu !== lc`).
fn is_zero(seconds: &Value) -> bool {
    seconds.as_f64() == Some(0.0)
}

/// Seconds since the Unix epoch, as a float, to a point in time with microsecond precision
/// (which is what Home Assistant has; a float of this size carries no more).
#[expect(clippy::cast_possible_truncation)]
fn time(field: &'static str, seconds: &Value) -> Result<Timestamp, EntryProblem> {
    let seconds = seconds.as_f64().ok_or(wrong_type(field, "a number"))?;
    let microseconds = (seconds * 1e6).round();
    // Far inside what an `i64` holds, so the conversion is exact; `Timestamp` then checks
    // its own, narrower range. Not-a-number fails the range check too.
    if !(-1e18..=1e18).contains(&microseconds) {
        return Err(EntryProblem::InvalidTime { field });
    }
    Timestamp::from_microsecond(microseconds as i64)
        .map_err(|_| EntryProblem::InvalidTime { field })
}
