//! The generation step: from a [`Snapshot`] to Rust source.
//!
//! [`generate`] reads nothing but the snapshot and gives the same bytes for the same snapshot, on every
//! platform: everything is sorted, lines end in `\n`, and no time or path is written anywhere. The
//! result is a folder of modules, meant to be committed and mounted with `mod generated;`:
//!
//! - `mod.rs`: the module documentation, the lints that generated code is excused from, and the
//!   module declarations.
//! - `entities.rs`: a module per domain with a constant per entity (`entities::light::PORCH`) and
//!   `ALL`, the entities of the domain.
//! - `areas.rs`: a module per area with `AREA`, `NAME` and, per domain, the area's entities again
//!   (`areas::porch::light::PORCH` is `entities::light::PORCH`) with an `ALL` of their own.
//! - `floors.rs` and `labels.rs`: an id constant per floor and per label, when the snapshot has any.
//! - `services.rs`: a module per service domain with a type per service
//!   (`services::light::TurnOn`), when the snapshot has any service.
//! - `prelude.rs`: the services of a domain as methods of its handles (`light::PORCH.turn_on()`),
//!   for `use generated::prelude::*;`.
//!
//! # The type of a constant
//!
//! The domain decides: [`TYPED_DOMAINS`] names the handle type of each domain the runtime knows.
//! Every other domain gets a handle type of its own, made in its module of `entities.rs` with one
//! line (`::crabode::define_handle!(pub Camera, "camera");`): a thin handle like the runtime's,
//! of that domain alone, with the state read as text. So every domain has a type, a service for
//! cameras is not given a humidifier, and the services of the domain are methods of its handles.
//! The type is the domain in upper camel case, or with a number when a constant next to it has
//! that name (`e::E2` next to the entity `e.e`). A domain that a service is aimed at has its
//! module and its type also when no entity is in it. `GenericEntity` stays what the runtime has
//! for an id of any domain; generated code does not use it.
//!
//! A sensor is a `Sensor<f64>` when the snapshot says its
//! state is a number, a `Sensor<Timestamp>` when its device class is `timestamp`, and a
//! `Sensor<String>` otherwise (a `date` too: the runtime reads no dates).
//!
//! Sensors of different types do not fit in one slice of handles, so `sensor::ALL` is a slice of entity
//! ids. That holds for every `sensor` module, also one whose sensors happen to be of one type today:
//! the type of `ALL` must not change when a sensor is added.
//!
//! # Services
//!
//! A service is a struct that is the whole call: its target and its fields. `new` takes the target
//! and the fields the service requires, in the order of their keys; every other field is a method of
//! its name that takes the value and returns the call. A service without a target and without a
//! required field has `new()` and `Default`. The struct implements the runtime's `Service` trait,
//! whose `data` gives the fields that were set under the keys Home Assistant has for them, whatever
//! the methods had to be called.
//!
//! **Targets.** From the target Home Assistant describes, a service gets an `Accepts` for the
//! handle type of every domain it is restricted to, and one for `EntityId`, which stands for
//! everything the compiler does not know the domain of: an entity id, an area, a floor, a label, a
//! `Target`. Those are the two ways around the check; a `GenericEntity` is not one, because the
//! compiler knows nothing about its domain. A target without a restriction by domain (no filter, a
//! filter without domains, or a description that is not understood) gives an `Accepts` for every
//! `Entity`. Restrictions by integration and by device class cannot be types: the doc comment
//! mentions them. What an entity must support (the `supported_features` of the target's filter, the
//! `filter` of a field) becomes the service's `requirements`, which the runtime checks against the
//! states before it sends the call. A call that is aimed at a list with nothing in it is
//! not sent: see `ServiceCall::has_empty_target` in the runtime.
//!
//! A *field* that takes an entity takes one of any domain, also where the selector names a domain:
//! that is a known gap, and the doc comment of the field says so.
//!
//! **Methods of handles.** A service that is aimed at exactly the domain it belongs to, where
//! that domain has a handle type (`light.turn_on`, not `homeassistant.turn_on`), is also a method
//! in the extension trait of that handle type (`LightExt`, `CameraExt`). The trait is implemented
//! for everything the runtime's `AsTarget` is, with that handle type as its kind: the handle, and
//! every list of such handles (an array, a slice, a `Vec`, owned or behind a reference). The
//! methods only look at what they are called on, so `self.lights.turn_off()` works on a field. A
//! method whose name a handle or a list has already (`id`, `new`, `len`, `clear`, …) gets a
//! trailing `_`: the other one would be called instead, without a word from the compiler. That
//! includes the conditions a handle makes: `is`, `unavailable` and the others of every handle in
//! every domain, and those of one domain's handle type in that domain only (`on` and `off` for a
//! light, `open` for a cover and not for a lock, whose service `lock.open` stays `open()`).
//!
//! **The type of a field** comes from its selector:
//!
//! | Selector | Type | Sent as |
//! |---|---|---|
//! | `boolean` | `bool` | |
//! | `number` | `f64` (takes `impl Into<f64>`: `2`, `0.5`) | a whole number as an integer, another as it is, NaN and the infinities as `null` |
//! | `text`, `template`, `icon`, `theme`, `state`, `attribute`, `config_entry`, `device`, `conversation_agent`, `assist_pipeline`, `addon`, `app`, `automation_behavior`, `backup_location`, `device_class`, `file`, `language`, `country`, `serial_port`, `state_class`, `statistic`, `unit_of_measurement` | `String` (takes `impl Into<String>`) | |
//! | `select` | an enum `<Service><Field>` with a variant per option | the value of the option |
//! | `select` with `custom_value`, without options, or with options that are not text | `String` | |
//! | `entity` | `EntityId` (takes `impl Entity`) | the entity id |
//! | `area`, `floor`, `label` | `AreaId`, `FloorId`, `LabelId` | the id |
//! | `target` | `Target` (takes `impl IntoTarget`) | `{"entity_id": [..], …}` |
//! | `color_rgb` | `Rgb` (takes `impl Into<Rgb>`: `[u8; 3]`, a tuple) | `[r, g, b]` |
//! | `color_temp` | `u32`, with the unit in the doc comment | |
//! | `duration` | `std::time::Duration` | `{"hours", "minutes", "seconds", "milliseconds"}` |
//! | `duration` with `allow_negative` | jiff's `SignedDuration` | the same, every part negative for a negative duration |
//! | `time`, `date`, `datetime` | jiff's civil `Time`, `Date`, `DateTime` | `"06:30:00"`, `"2026-01-05"`, `"2026-01-05 06:30:00"` |
//! | `constant` | no argument: the method sends the constant | the constant |
//! | `object`, `action`, `condition`, `trigger`, `location`, `media`, `choose`, `numeric_threshold`, `qr_code`, no selector | `serde_json::Value` (takes `impl Into<Value>`) | as it is |
//! | any other kind | `serde_json::Value`, with a [`NoteKind::UntypedField`] note | as it is |
//!
//! With `multiple: true`, the text kinds, `select`, `entity`, `area`, `floor` and `label` are a
//! `Vec` of that type and take any iterator; another kind with it is JSON, with a note. Ranges and
//! units, the section, `advanced` and whether Home Assistant offers the field only for some
//! entities are in the doc comment of the method.
//!
//! A number is an `f64` whatever the `step` of its selector: Home Assistant puts a step of 1 on
//! every number that has none, so the step says how the field is shown and not what the service
//! takes (`transition` is such a field, and half a second is a transition). A whole number is
//! written as an integer, because some services refuse `50.0` where they expect `50`. A number
//! that is none has no JSON: it is written as `null`, and `ServiceCall::null_fields` names the
//! field, so that whatever sends the call can refuse it.
//!
//! Home Assistant adds the parts of a duration up, so a negative one is written with every part
//! negative (`{"hours": -1, "minutes": -30, ..}`). That follows how its `time_period` validation
//! reads the object; it has not been tried against a running Home Assistant.
//!
//! # Names
//!
//! A constant is the object id in upper case, a module is the domain or the area id. A service is
//! its id in upper camel case (`TurnOn`), a field is its key, the enum of a field is
//! `<Service><Field>` and a choice is its value in upper camel case. A field or a method with the
//! name of a keyword is a raw identifier (`r#type`); one with a name the type has already (`new`,
//! `target`, `data`, `clone`, …) and a type with a name its module uses itself (`Option`,
//! `String`, …) get a trailing `_`. What happens to
//! an id that is not a Rust name, or to two ids with the same name, is deterministic and comes back as
//! a [`Note`]. The rules:
//!
//! 1. Every character that is not an ASCII letter, a digit or `_` becomes `_`; an id with no letter or
//!    digit is called `unnamed`.
//! 2. A leading digit gets an `_` in front: `sensor.3d_printer_power` is `_3D_PRINTER_POWER`. A name
//!    longer than 80 characters is cut off.
//! 3. An entity called `all` would be `ALL`, which is the list of its module: it becomes `ALL_`.
//!    (`AREA` and `NAME` are never in a module with entity constants, so they stay free.) A module
//!    with the name of a Rust keyword is a raw identifier (`areas::r#box`), or gets a trailing `_`
//!    where that is not allowed (`self_`, `super_`, `crate_`).
//! 4. Names that are still the same get `_2`, `_3`, … in the order of their ids. An id that no rule
//!    had to change always keeps its plain name; among the ids a rule did change, a new one can move
//!    another to the next number, which the notes and the diff then show.
//!
//! No name is longer than 80 characters: a longer id is cut off there (rule 2), because a module
//! becomes a folder in the output of `cargo doc`.
//!
//! # Text from Home Assistant
//!
//! Names of entities and areas are free text and end up in doc comments and string literals. In a
//! doc comment they are put on one line, the characters that would change the direction of the text
//! are dropped, and what Markdown would read as formatting is escaped. A string literal holds the
//! text exactly, escaped by `proc-macro2`.
//!
//! The source is built as tokens with `quote` and laid out by `prettyplease`, so that a name can never
//! end a comment or a string: text only ever enters as the value of a literal. The layout is
//! `prettyplease`'s, which this crate depends on at one exact version: the same generator always
//! writes the same bytes, and a new version of the generator may lay the same code out differently.
//!
//! # Lints
//!
//! `mod.rs` allows the few lints that generated code can set off in the crate it is mounted in:
//! `dead_code`, `unreachable_pub`, `non_snake_case`, `clippy::module_inception`,
//! `clippy::used_underscore_items`, `clippy::doc_markdown` and `rustdoc::bare_urls`, and for the
//! services `clippy::too_many_arguments`, `clippy::wrong_self_convention`,
//! `clippy::should_implement_trait`, `clippy::self_named_constructors`,
//! `clippy::enum_variant_names`, `clippy::redundant_closure_for_method_calls`,
//! `clippy::used_underscore_binding`, `clippy::struct_excessive_bools`,
//! `clippy::struct_field_names` and `clippy::too_many_lines`. An `allow` cannot
//! override a `forbid`, so a crate that forbids one of these does not compile with the generated
//! module in it: use `deny` for that lint instead. Lints from clippy's `restriction` group are not
//! covered; put an `allow` on the `mod generated;` line for those.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};

use proc_macro2::{Ident, Literal, Span, TokenStream};
use quote::quote;

use crate::error::noun;
use crate::schema::{Area, Entity, EntityId, Snapshot, StateKind};

mod features;
mod names;
mod services;
mod write;

use names::{Kind, Name, Why};
pub use services::ServiceCounts;
pub use write::{Removal, RemovalReason, WriteError, WriteMode, WriteReport, write};

/// How every generated file starts. A file that starts like this belongs to the generator: [`write()`]
/// overwrites it, and removes it when it is no longer produced.
pub const GENERATED_MARKER: &str = "// @generated by crabode-codegen";

/// `(domain, handle type name)` for every domain the runtime has a typed handle for.
///
/// It is a copy of `crabode_runtime::entity::TYPED_DOMAINS`, kept here so that this library does not
/// depend on the runtime. A test holds the two together.
pub const TYPED_DOMAINS: &[(&str, &str)] = &[
    ("light", "Light"),
    ("switch", "Switch"),
    ("binary_sensor", "BinarySensor"),
    ("climate", "Climate"),
    ("media_player", "MediaPlayer"),
    ("select", "Select"),
    ("input_select", "InputSelect"),
    ("input_boolean", "InputBoolean"),
    ("input_number", "InputNumber"),
    ("number", "Number"),
    ("input_text", "InputText"),
    ("button", "Button"),
    ("input_button", "InputButton"),
    ("event", "Event"),
    ("person", "Person"),
    ("device_tracker", "DeviceTracker"),
    ("vacuum", "Vacuum"),
    ("cover", "Cover"),
    ("fan", "Fan"),
    ("lock", "Lock"),
    ("scene", "Scene"),
    ("script", "Script"),
    ("automation", "Automation"),
    ("sun", "Sun"),
    ("weather", "Weather"),
    ("timer", "Timer"),
    ("remote", "Remote"),
    ("update", "Update"),
    ("alarm_control_panel", "AlarmControlPanel"),
    ("water_heater", "WaterHeater"),
    ("humidifier", "Humidifier"),
    ("lawn_mower", "LawnMower"),
    ("date", "Date"),
    ("time", "Time"),
    ("datetime", "Datetime"),
    ("text", "Text"),
    ("input_datetime", "InputDatetime"),
    ("counter", "Counter"),
    ("schedule", "Schedule"),
    ("zone", "Zone"),
    ("calendar", "Calendar"),
    ("todo", "Todo"),
    ("sensor", "Sensor"),
];

/// The names the generator puts next to entity constants itself.
const RESERVED_NEXT_TO_ENTITIES: &[&str] = &["ALL"];

/// A line that is replaced by an empty line once the code is laid out: `prettyplease` puts none
/// between items. It can only ever be a whole line where the generator put it: text from Home
/// Assistant is inside a doc comment or a string literal, never alone on a line.
const BLANK_LINE: &str = "__crabode_codegen_blank_line__!();";

/// What [`generate`] can be told.
///
/// Make one with [`Options::default`] and the `with_` methods, or set the fields of a default one.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Options {
    /// The path the generated code names the runtime by. It must mean the same in every module, so
    /// it starts with `::` or `crate`: `::crabode` (the default: the `crabode` crate, which
    /// re-exports the runtime), `::crabode_runtime` for a program that depends on the runtime
    /// directly, or `crate::ha` for a crate that re-exports one of them there.
    pub runtime_crate: String,
    /// The command that makes the files again, as the header of every file names it. `None` is
    /// `crabode-codegen generate`; a tool that wraps the library says its own, such as
    /// `cargo xtask codegen`. It is one line of text without a backtick or a control character.
    pub regenerate_command: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            runtime_crate: "::crabode".to_owned(),
            regenerate_command: None,
        }
    }
}

impl Options {
    /// Sets [`Options::runtime_crate`].
    #[must_use]
    pub fn with_runtime_crate(mut self, path: impl Into<String>) -> Self {
        self.runtime_crate = path.into();
        self
    }

    /// Sets [`Options::regenerate_command`].
    #[must_use]
    pub fn with_regenerate_command(mut self, command: impl Into<String>) -> Self {
        self.regenerate_command = Some(command.into());
        self
    }
}

/// The generated source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generated {
    /// The files: the path below the output folder (`mod.rs`, `entities.rs`, …) and the content.
    /// Every one starts with [`GENERATED_MARKER`], has `\n` line ends and ends with one.
    pub files: BTreeMap<String, String>,
    /// What did not go by the plain rules: names that had to be changed, and things left out.
    pub notes: Vec<Note>,
    /// How much was generated for the services.
    pub services: ServiceCounts,
}

impl Generated {
    /// What a person wants to see after a run: the counts of the services, the notes by kind, and each
    /// note, as lines of text that end in `\n`.
    ///
    /// The counts of the entities, areas and so on are [`Snapshot::summary`].
    ///
    /// # Examples
    ///
    /// ```
    /// use crabode_codegen::generate::{Options, generate};
    /// use crabode_codegen::schema::{Entity, EntityId, Snapshot};
    ///
    /// // An entity called `all` would be `ALL`, which the module uses itself.
    /// let mut snapshot = Snapshot::new("2026.1.0");
    /// snapshot.entities.insert(EntityId::new("light.all").unwrap(), Entity::default());
    ///
    /// let generated = generate(&snapshot, &Options::default())?;
    /// let summary = generated.summary();
    /// assert!(summary.contains("1 note\n"));
    /// assert!(summary.contains("note: `light.all` is `entities::light::ALL_`"));
    /// # Ok::<(), crabode_codegen::generate::GenerateError>(())
    /// ```
    #[must_use]
    pub fn summary(&self) -> String {
        let mut out = String::new();
        // Writing to a String cannot fail.
        let _ = writeln!(
            out,
            "{} {}: {} {} for fields with fixed choices, {} {} on handles",
            self.services.services,
            noun(self.services.services, "service", "services"),
            self.services.enums,
            noun(self.services.enums, "enum", "enums"),
            self.services.extension_methods,
            noun(self.services.extension_methods, "method", "methods")
        );
        let mut per_kind: BTreeMap<NoteKind, usize> = BTreeMap::new();
        for note in &self.notes {
            *per_kind.entry(note.kind).or_default() += 1;
        }
        let _ = writeln!(
            out,
            "{} {}",
            self.notes.len(),
            noun(self.notes.len(), "note", "notes")
        );
        for (kind, count) in &per_kind {
            let _ = writeln!(out, "  {count:>4}  {}", kind.summary());
        }
        for note in &self.notes {
            let _ = writeln!(out, "note: {note}");
        }
        out
    }
}

/// The kind of a [`Note`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum NoteKind {
    /// An id is not a Rust name as it is (a leading digit, a keyword, a name the generator uses), so
    /// the constant or module is called something else.
    Renamed,
    /// Two ids in one module gave the same name; one of them got a number.
    Disambiguated,
    /// An entity names an area that the snapshot does not have. It is generated under `entities`
    /// only.
    UnknownArea,
    /// A field of a service has a selector the generator has no type for. It takes any JSON value.
    UntypedField,
}

impl NoteKind {
    /// A short description for summaries.
    pub fn summary(self) -> &'static str {
        match self {
            Self::Renamed => "names changed to be valid Rust",
            Self::Disambiguated => "names told apart with a number",
            Self::UnknownArea => "entities in an area the snapshot does not have",
            Self::UntypedField => "service fields that take any JSON value",
        }
    }
}

/// Something about the generated code that the reader of the summary should know.
///
/// A note quotes ids and generated names, which are in the snapshot and in the output anyway, and
/// nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// The kind of note.
    pub kind: NoteKind,
    /// The note itself, one line.
    pub text: String,
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// Why nothing could be generated.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GenerateError {
    /// [`Options::runtime_crate`] is not a path that means the same in every module.
    #[error(
        "`{path}` cannot be used as the path of the runtime crate: it must be a plain path that \
         starts with `::` or `crate`, such as `::crabode`, `::crabode_runtime` or `crate::ha`"
    )]
    RuntimeCrate {
        /// The path that was given.
        path: String,
    },
    /// [`Options::regenerate_command`] is not one line of plain text.
    #[error(
        "`{command}` cannot be the command that regenerates the files: it must be one line of \
         text, not empty, without a backtick or a control character"
    )]
    RegenerateCommand {
        /// The text that was given.
        command: String,
    },
    /// The generator built something that is not Rust. A bug in this crate.
    #[error(
        "{file} came out as something that is not Rust ({message}): this is a bug in crabode-codegen"
    )]
    Internal {
        /// The file that was being built.
        file: &'static str,
        /// What the parser said. It names tokens, never text from the snapshot.
        message: String,
    },
}

/// Turns a snapshot into Rust source. See the [module documentation](self).
///
/// # Errors
///
/// [`GenerateError::RuntimeCrate`] if [`Options::runtime_crate`] is not a path that means the same
/// in every module, [`GenerateError::RegenerateCommand`] if [`Options::regenerate_command`] is not one
/// line of plain text, and [`GenerateError::Internal`] if the generator builds something that is
/// not Rust (a bug in this crate).
///
/// # Examples
///
/// ```
/// use crabode_codegen::generate::{Options, generate};
/// use crabode_codegen::schema::{Entity, EntityId, Snapshot};
///
/// let mut snapshot = Snapshot::new("2026.1.0");
/// snapshot.entities.insert(EntityId::new("light.porch").unwrap(), Entity::default());
///
/// let generated = generate(&snapshot, &Options::default())?;
/// let entities = &generated.files["entities.rs"];
/// assert!(entities.contains("pub const PORCH: Light = Light::new(\"light.porch\");"));
///
/// // A program that depends on `crabode-runtime` and not on `crabode` names it instead.
/// let options = Options::default().with_runtime_crate("::crabode_runtime");
/// let generated = generate(&snapshot, &options)?;
/// assert!(generated.files["entities.rs"].contains("use ::crabode_runtime::entity::Light;"));
/// # Ok::<(), crabode_codegen::generate::GenerateError>(())
/// ```
pub fn generate(snapshot: &Snapshot, options: &Options) -> Result<Generated, GenerateError> {
    let runtime = runtime_path(&options.runtime_crate)?;
    let regenerate = regenerate_command(options)?;
    let mut notes = Vec::new();
    // A domain that a service is aimed at has a handle type too, with or without entities.
    let aimed_at = services::target_domains(snapshot);
    let domains = domains(snapshot, &aimed_at, &mut notes);

    let mut files = BTreeMap::new();
    let mut add = |file: &'static str, tokens: TokenStream| {
        render(file, &regenerate, tokens).map(|text| files.insert(file.to_owned(), text))
    };
    add("entities.rs", entities_file(&domains, &runtime))?;
    add(
        "areas.rs",
        areas_file(snapshot, &domains, &runtime, &mut notes),
    )?;
    if !snapshot.floors.is_empty() {
        add("floors.rs", floors_file(snapshot, &runtime, &mut notes))?;
    }
    if !snapshot.labels.is_empty() {
        add("labels.rs", labels_file(snapshot, &runtime, &mut notes))?;
    }
    let service_domains = services::model(snapshot, &domains, &mut notes);
    if !service_domains.is_empty() {
        add(
            "services.rs",
            services::services_file(&service_domains, &runtime),
        )?;
        add(
            "prelude.rs",
            services::prelude_file(&service_domains, &runtime, &mut notes),
        )?;
    }

    let modules: Vec<&str> = files
        .keys()
        .filter_map(|file| file.strip_suffix(".rs"))
        .collect();
    let mod_file = mod_file(
        &snapshot.ha_version,
        &options.runtime_crate,
        &regenerate,
        &modules,
    );
    // Written by hand, not laid out: still checked to be Rust.
    syn::parse_file(&mod_file).map_err(|error| GenerateError::Internal {
        file: "mod.rs",
        message: error.to_string(),
    })?;
    files.insert("mod.rs".to_owned(), mod_file);
    Ok(Generated {
        files,
        notes,
        services: services::counts(&service_domains),
    })
}

// ---------------------------------------------------------------------------------------------
// The model: every entity with its name and type, by domain
// ---------------------------------------------------------------------------------------------

/// How the state of a sensor is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SensorValue {
    Number,
    Timestamp,
    Text,
}

/// Domains without a handle type in the runtime whose state is `on` or `off`: their handle is made
/// with `define_handle!(.., toggles)`, so that test tools accept `on()` and `off()` for it.
const TOGGLE_DOMAINS: &[&str] = &["siren"];

/// The handle type of a domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Handle {
    /// A domain of [`TYPED_DOMAINS`] other than `sensor`, with the name of its type.
    Typed(&'static str),
    /// `sensor`: `Sensor<T>`, with a `T` per entity.
    Sensor,
    /// Every other domain: a handle type of its own, made in its module of `entities.rs`.
    Own,
}

impl Handle {
    fn of(domain: &str) -> Self {
        match TYPED_DOMAINS.iter().find(|(name, _)| *name == domain) {
            Some((_, "Sensor")) => Self::Sensor,
            Some((_, type_name)) => Self::Typed(type_name),
            None => Self::Own,
        }
    }
}

/// One entity and its constant.
struct Constant<'a> {
    id: &'a EntityId,
    entity: &'a Entity,
    name: Name,
    /// For a sensor, how its state is read.
    value: Option<SensorValue>,
    /// The entity's area, when the snapshot has that area: its id and the area.
    area: Option<(&'a str, &'a Area)>,
}

/// The entities of one domain: a module of `entities.rs`.
#[expect(clippy::struct_field_names)]
struct Domain<'a> {
    domain: &'a str,
    module: Name,
    handle: Handle,
    /// The name of the handle type, without the `T` of a sensor: the runtime's, or the one this
    /// module makes for itself.
    type_name: Name,
    constants: Vec<Constant<'a>>,
}

/// The domains that get a module in `entities.rs`: the ones with entities, and of `aimed_at` (the
/// domains that services are aimed at) the ones the runtime has no handle type for, which need one.
fn domains<'a>(
    snapshot: &'a Snapshot,
    aimed_at: &BTreeSet<&'a str>,
    notes: &mut Vec<Note>,
) -> Vec<Domain<'a>> {
    let mut by_domain: BTreeMap<&str, Vec<(&EntityId, &Entity)>> = BTreeMap::new();
    for (id, entity) in &snapshot.entities {
        by_domain.entry(id.domain()).or_default().push((id, entity));
    }
    for domain in aimed_at {
        if Handle::of(domain) == Handle::Own {
            by_domain.entry(domain).or_default();
        }
    }
    let domain_ids: Vec<&str> = by_domain.keys().copied().collect();
    let modules = names::assign(&domain_ids, Kind::Module);

    let mut domains = Vec::new();
    for ((domain, entities), module) in by_domain.into_iter().zip(modules) {
        note_name(
            notes,
            &module,
            RESERVED_NEXT_TO_ENTITIES,
            format_args!("the domain `{domain}`"),
            format_args!("the module `entities::{}`", module.written()),
        );
        let handle = Handle::of(domain);
        let object_ids: Vec<&str> = entities.iter().map(|(id, _)| id.object_id()).collect();
        let names = names::assign(
            &object_ids,
            Kind::Constant {
                reserved: RESERVED_NEXT_TO_ENTITIES,
            },
        );
        let mut constants = Vec::new();
        for ((id, entity), name) in entities.into_iter().zip(names) {
            note_name(
                notes,
                &name,
                RESERVED_NEXT_TO_ENTITIES,
                format_args!("`{id}`"),
                format_args!("`entities::{}::{}`", module.written(), name.text),
            );
            let area_id = entity.area_id.as_deref();
            if let Some(area_id) = area_id
                && !snapshot.areas.contains_key(area_id)
            {
                notes.push(Note {
                    kind: NoteKind::UnknownArea,
                    text: format!(
                        "`{id}` is in the area {area_id:?}, which the snapshot does not have: it is \
                         generated under `entities` only"
                    ),
                });
            }
            constants.push(Constant {
                id,
                entity,
                name,
                value: (handle == Handle::Sensor).then(|| sensor_value(entity)),
                area: area_id.and_then(|area_id| {
                    let (area_id, area) = snapshot.areas.get_key_value(area_id)?;
                    Some((area_id.as_str(), area))
                }),
            });
        }
        let type_name = match handle {
            Handle::Typed(type_name) => plain_name(type_name),
            Handle::Sensor => plain_name("Sensor"),
            Handle::Own => {
                // Not the name of a constant next to it: a `use` of the two would be one name.
                let mut taken: BTreeSet<String> =
                    constants.iter().map(|c| c.name.text.clone()).collect();
                taken.extend(
                    RESERVED_NEXT_TO_ENTITIES
                        .iter()
                        .map(|&name| name.to_owned()),
                );
                let kind = Kind::Type { reserved: &[] };
                let candidate = names::candidate(domain, kind);
                let name = names::settle(&[domain], vec![candidate], kind, &mut taken).remove(0);
                note_renamed(
                    notes,
                    &name,
                    "",
                    format_args!("the handle type of the domain `{domain}`"),
                    format_args!("`entities::{}::{}`", module.written(), name.text),
                );
                name
            }
        };
        domains.push(Domain {
            domain,
            module,
            handle,
            type_name,
            constants,
        });
    }
    domains
}

/// A name that is what it is: one of the runtime's.
fn plain_name(text: &str) -> Name {
    Name {
        text: text.to_owned(),
        raw: false,
        why: None,
    }
}

fn sensor_value(entity: &Entity) -> SensorValue {
    if entity.state_kind == Some(StateKind::Numeric) {
        SensorValue::Number
    } else if entity.device_class.as_deref() == Some("timestamp") {
        SensorValue::Timestamp
    } else {
        SensorValue::Text
    }
}

/// Adds a note when `name` is not simply the id.
fn note_name(
    notes: &mut Vec<Note>,
    name: &Name,
    reserved: &[&str],
    what: fmt::Arguments<'_>,
    becomes: fmt::Arguments<'_>,
) {
    let reserved = format!(
        "the generator uses {} itself in that module",
        reserved
            .iter()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    note_renamed(notes, name, &reserved, what, becomes);
}

/// Adds a note when `name` is not simply the id. `reserved` is the reason for a name that had to
/// make way for one the generated code uses itself.
fn note_renamed(
    notes: &mut Vec<Note>,
    name: &Name,
    reserved: &str,
    what: fmt::Arguments<'_>,
    becomes: fmt::Arguments<'_>,
) {
    let Some(why) = name.why else { return };
    let (kind, reason) = match why {
        Why::NotAnIdentifier => (
            NoteKind::Renamed,
            "the id is not a Rust name as it is".to_owned(),
        ),
        Why::LeadingDigit => (
            NoteKind::Renamed,
            "a Rust name cannot start with a digit".to_owned(),
        ),
        Why::TooLong => (
            NoteKind::Renamed,
            format!(
                "the id is longer than {} characters, so the name is cut off there",
                names::MAX_LENGTH
            ),
        ),
        Why::Reserved => (NoteKind::Renamed, reserved.to_owned()),
        Why::RawKeyword => (
            NoteKind::Renamed,
            "the id is a Rust keyword, so it is written as a raw identifier".to_owned(),
        ),
        Why::Keyword => (
            NoteKind::Renamed,
            "the id is a Rust keyword that cannot be a raw identifier".to_owned(),
        ),
        Why::Collision => (
            NoteKind::Disambiguated,
            "another id in the same module gives the same name".to_owned(),
        ),
    };
    notes.push(Note {
        kind,
        text: format!("{what} is {becomes}: {reason}"),
    });
}

// ---------------------------------------------------------------------------------------------
// The files
// ---------------------------------------------------------------------------------------------

fn entities_file(domains: &[Domain<'_>], runtime: &TokenStream) -> TokenStream {
    let docs = inner_docs(
        "One constant per entity, in a module per domain.

A constant is the entity's object id in upper case and has the handle type of its domain, so
reading it from the state cache gives that domain's typed state. A domain the runtime has no
handle type for has one in its module here (`camera::Camera`), with the state read as text, so
that every domain has a type of its own. A sensor is a `Sensor<f64>` when Home Assistant
describes its state as a number (it has a unit or a state class), a `Sensor<Timestamp>` when
its device class is `timestamp`, and a `Sensor<String>` otherwise; `cast` reads one as
another type.

Every module has an `ALL` with its entities in the order of this file. In `sensor` that is a
slice of entity ids, because sensors of different types do not fit in one slice of handles.",
    );
    let modules = domains.iter().map(|domain| {
        let module = domain.module.ident();
        let doc = outer_doc(&match domain.handle {
            Handle::Typed(type_name) => {
                format!("Entities of the `{}` domain: `{type_name}` handles.", domain.domain)
            }
            Handle::Sensor => format!(
                "Entities of the `{}` domain: `Sensor<f64>` for a number, `Sensor<Timestamp>` for a\n\
                 point in time, `Sensor<String>` for everything else.",
                domain.domain
            ),
            Handle::Own => format!(
                "Entities of the `{}` domain: `{}` handles, read as text. The runtime has no handle\n\
                 type for this domain, so the module has its own.",
                domain.domain, domain.type_name.text
            ),
        });
        let type_name = domain.type_name.ident();
        let has_timestamps = domain
            .constants
            .iter()
            .any(|constant| constant.value == Some(SensorValue::Timestamp));
        let imports = match domain.handle {
            Handle::Sensor if has_timestamps => quote! {
                use #runtime::Timestamp;
                use #runtime::entity::{EntityId, Sensor};
            },
            Handle::Sensor => quote! { use #runtime::entity::{EntityId, Sensor}; },
            Handle::Typed(_) => quote! { pub use #runtime::entity::#type_name; },
            Handle::Own => {
                let toggles = TOGGLE_DOMAINS
                    .contains(&domain.domain)
                    .then(|| quote! { , toggles });
                let features = features::type_name(domain.domain).map(|features| {
                    let features = ident(features);
                    quote! { , features = #features }
                });
                let domain = Literal::string(domain.domain);
                quote! { #runtime::define_handle!(pub #type_name, #domain #toggles #features); }
            }
        };
        let constants = domain.constants.iter().map(|constant| {
            let doc = outer_doc(&entity_doc(constant));
            let name = constant.name.ident();
            let parameter = constant.value.map(|value| match value {
                SensorValue::Number => quote! { <f64> },
                SensorValue::Timestamp => quote! { <Timestamp> },
                SensorValue::Text => quote! { <String> },
            });
            let id = Literal::string(constant.id.as_str());
            quote! { #doc pub const #name: #type_name #parameter = #type_name::new(#id); }
        });
        let all_doc = outer_doc(&match domain.handle {
            Handle::Sensor => format!(
                "Every entity of the `{}` domain as an entity id, in the order of this file.",
                domain.domain
            ),
            _ => format!(
                "Every entity of the `{}` domain, in the order of this file.",
                domain.domain
            ),
        });
        let all = all_constant(domain, domain.constants.iter());
        let blank = blank_line();
        // A domain that only a service names has no entity yet.
        let constants = (!domain.constants.is_empty()).then(|| quote! { #(#constants)* #blank });
        quote! {
            #doc
            pub mod #module {
                #imports
                #blank
                #constants
                #all_doc
                #all
            }
        }
    });
    separated(&docs, modules)
}

/// `pub const ALL: &[…] = &[…];` for some entities of one domain.
fn all_constant<'a>(
    domain: &Domain<'_>,
    constants: impl Iterator<Item = &'a Constant<'a>>,
) -> TokenStream {
    let names = constants.map(|constant| constant.name.ident());
    if domain.handle == Handle::Sensor {
        quote! { pub const ALL: &[EntityId] = &[#(#names.id()),*]; }
    } else {
        let type_name = domain.type_name.ident();
        quote! { pub const ALL: &[#type_name] = &[#(#names),*]; }
    }
}

/// ``Porch · `light.porch` · area: Porch · temperature, °C · hidden``
fn entity_doc(constant: &Constant<'_>) -> String {
    let entity = constant.entity;
    let mut parts = Vec::new();
    parts.extend(entity.name.as_deref().and_then(|name| doc_text(name, true)));
    parts.push(format!("`{}`", constant.id));
    if let Some((area_id, area)) = constant.area {
        parts.push(format!("area: {}", doc_text_or_id(&area.name, area_id)));
    }
    let kind: Vec<String> = [&entity.device_class, &entity.unit_of_measurement]
        .into_iter()
        .flatten()
        .filter_map(|text| doc_text(text, false))
        .collect();
    if !kind.is_empty() {
        parts.push(kind.join(", "));
    }
    if entity.hidden {
        parts.push("hidden".to_owned());
    }
    parts.join(" · ")
}

fn areas_file(
    snapshot: &Snapshot,
    domains: &[Domain<'_>],
    runtime: &TokenStream,
    notes: &mut Vec<Note>,
) -> TokenStream {
    let docs = inner_docs(
        "One module per area, named after the area id.

Each has `AREA`, the id of the area, `NAME`, its name in Home Assistant, and a module per
domain with the area's entities: the same constants as in `entities`, and an `ALL` with only
the ones of this area (entity ids for sensors, as in `entities`). An entity belongs to its own
area or else to the area of its device. Entities without an area are only in `entities`.",
    );
    let area_ids: Vec<&str> = snapshot.areas.keys().map(String::as_str).collect();
    let names = names::assign(&area_ids, Kind::Module);
    let mut modules = Vec::new();
    for ((area_id, area), name) in snapshot.areas.iter().zip(names) {
        note_name(
            notes,
            &name,
            &[],
            format_args!("the area {area_id:?}"),
            format_args!("the module `areas::{}`", name.written()),
        );
        let mut doc = format!(
            "{} · area {}",
            doc_text_or_id(&area.name, area_id),
            doc_code(area_id)
        );
        let floor = area.floor_id.as_ref().and_then(|floor_id| {
            let floor = snapshot.floors.get(floor_id)?;
            Some(doc_text_or_id(&floor.name, floor_id))
        });
        if let Some(floor) = floor {
            let _ = write!(doc, " · floor: {floor}");
        }
        let doc = outer_doc(&doc);
        let module = name.ident();
        let id = Literal::string(area_id);
        let area_name = Literal::string(&area.name);
        let blank = blank_line();
        let in_area =
            |constant: &&Constant<'_>| constant.area.is_some_and(|(id, _)| id == area_id.as_str());
        let domain_modules = domains
            .iter()
            .filter(|domain| domain.constants.iter().any(|constant| in_area(&constant)))
            .map(|domain| {
                let doc = outer_doc(&format!(
                    "This area's entities of the `{}` domain.",
                    domain.domain
                ));
                let module = domain.module.ident();
                let type_name = domain.type_name.ident();
                let import = match domain.handle {
                    Handle::Sensor => quote! { use #runtime::entity::EntityId; },
                    Handle::Typed(_) => quote! { use #runtime::entity::#type_name; },
                    // The domain's own type, from the module its constants come from.
                    Handle::Own => {
                        quote! { use super::super::super::entities::#module::#type_name; }
                    }
                };
                let constants = domain.constants.iter().filter(in_area);
                let names = constants.clone().map(|constant| constant.name.ident());
                let all_doc = outer_doc(&match domain.handle {
                    Handle::Sensor => format!(
                        "This area's entities of the `{}` domain as entity ids, in the order of this \
                         file.",
                        domain.domain
                    ),
                    _ => format!(
                        "This area's entities of the `{}` domain, in the order of this file.",
                        domain.domain
                    ),
                });
                let all = all_constant(domain, constants);
                let blank = blank_line();
                // From `<here>::areas::<area>::<domain>` up to `<here>`: wherever the generated
                // folder is mounted, `entities` is three modules up.
                quote! {
                    #blank
                    #doc
                    pub mod #module {
                        #import
                        #blank
                        #(pub use super::super::super::entities::#module::#names;)*
                        #blank
                        #all_doc
                        #all
                    }
                }
            });
        modules.push(quote! {
            #doc
            pub mod #module {
                use #runtime::AreaId;
                #blank
                #[doc = " The id of the area."]
                pub const AREA: AreaId = AreaId::new(#id);
                #[doc = " The name of the area in Home Assistant."]
                pub const NAME: &str = #area_name;
                #(#domain_modules)*
            }
        });
    }
    separated(&docs, modules.into_iter())
}

fn floors_file(snapshot: &Snapshot, runtime: &TokenStream, notes: &mut Vec<Note>) -> TokenStream {
    let docs = inner_docs("The id of every floor, as a constant named after it.");
    let ids: Vec<&str> = snapshot.floors.keys().map(String::as_str).collect();
    let names = names::assign(&ids, Kind::Constant { reserved: &[] });
    let constants = snapshot
        .floors
        .iter()
        .zip(names)
        .map(|((id, floor), name)| {
            note_name(
                notes,
                &name,
                &[],
                format_args!("the floor {id:?}"),
                format_args!("`floors::{}`", name.text),
            );
            let mut doc = format!(
                "{} · floor {}",
                doc_text_or_id(&floor.name, id),
                doc_code(id)
            );
            if let Some(level) = floor.level {
                let _ = write!(doc, " · level {level}");
            }
            let doc = outer_doc(&doc);
            let name = name.ident();
            let id = Literal::string(id);
            quote! { #doc pub const #name: FloorId = FloorId::new(#id); }
        });
    let blank = blank_line();
    quote! {
        #docs
        #blank
        use #runtime::FloorId;
        #blank
        #(#constants)*
    }
}

fn labels_file(snapshot: &Snapshot, runtime: &TokenStream, notes: &mut Vec<Note>) -> TokenStream {
    let docs = inner_docs("The id of every label, as a constant named after it.");
    let ids: Vec<&str> = snapshot.labels.keys().map(String::as_str).collect();
    let names = names::assign(&ids, Kind::Constant { reserved: &[] });
    let constants = snapshot
        .labels
        .iter()
        .zip(names)
        .map(|((id, label), name)| {
            note_name(
                notes,
                &name,
                &[],
                format_args!("the label {id:?}"),
                format_args!("`labels::{}`", name.text),
            );
            let doc = outer_doc(&format!(
                "{} · label {}",
                doc_text_or_id(&label.name, id),
                doc_code(id)
            ));
            let name = name.ident();
            let id = Literal::string(id);
            quote! { #doc pub const #name: LabelId = LabelId::new(#id); }
        });
    let blank = blank_line();
    quote! {
        #docs
        #blank
        use #runtime::LabelId;
        #blank
        #(#constants)*
    }
}

/// `mod.rs`. Nothing in it comes from Home Assistant but the version, so it is written as text, in
/// the form `rustfmt` leaves alone: the user's `cargo fmt` reads this file, and skips the others
/// because of the attribute on their declarations.
fn mod_file(ha_version: &str, runtime_crate: &str, regenerate: &str, modules: &[&str]) -> String {
    // A version is digits, letters and dots (`2026.12.2`, `2026.12.0b3`, `2026.12.0.dev0`). Anything
    // else has no business in a comment.
    let version: String = ha_version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        .take(40)
        .collect();
    let from = if version.is_empty() {
        " from a Home Assistant snapshot".to_owned()
    } else {
        format!(" from a Home Assistant {version} snapshot")
    };
    let mut text = header(&from, regenerate);
    text.push_str(
        "//! What one Home Assistant has, as Rust constants and types.\n\
         //!\n\
         //! - [`entities`]: a constant per entity, in a module per domain (`entities::light::PORCH`).\n\
         //! - [`areas`]: a module per area, with its id, its name and its entities by domain\n\
         //!   (`areas::porch::light::PORCH`).\n",
    );
    for (module, what) in [("floors", "floor"), ("labels", "label")] {
        if modules.contains(&module) {
            let _ = writeln!(text, "//! - [`{module}`]: the id of every {what}.");
        }
    }
    if modules.contains(&"services") {
        text.push_str(
            "//! - [`services`]: a type per service, in a module per domain \
             (`services::light::TurnOn`).\n\
             //! - [`prelude`]: the services of a domain as methods of its handles \
             (`light::PORCH.turn_on()`),\n\
             //!   with `use generated::prelude::*;`.\n",
        );
    }
    text.push_str(
        "//!\n\
         //! This folder belongs to the generator, which rewrites its files and removes the ones it no\n\
         //! longer produces. Mount it with `mod generated;`, anywhere in a crate.\n\
         //!\n",
    );
    if runtime_crate == "::crabode" {
        text.push_str(
            "//! This code names the crate `::crabode`. A program that depends on `crabode-runtime` and not on\n\
             //! `crabode` generates it with the runtime crate set to `::crabode_runtime`.\n",
        );
    } else {
        let _ = writeln!(
            text,
            "//! Generated with the runtime crate `{runtime_crate}`."
        );
    }
    text.push_str(
        "//!\n\
         //! The `allow` attributes below excuse this code from a few lints: most of it is unused in any\n\
         //! one program, and its names and doc comments follow Home Assistant's ids and names. An\n\
         //! `allow` cannot override a `forbid`: a crate that forbids one of these lints does not\n\
         //! compile with this module in it. Use `deny` for that lint instead.\n\
         \n",
    );
    for lint in ALLOWED_LINTS {
        let _ = writeln!(text, "#![allow({lint})]");
    }
    for module in modules {
        let _ = writeln!(text, "\n#[rustfmt::skip]\npub mod {module};");
    }
    text
}

/// The lints generated code is excused from: the ones it can set off, and no more, because an `allow`
/// is an error in a crate that forbids the lint. Each was seen on generated code with the list taken
/// away; the lints that never were (`unused_imports`, `non_upper_case_globals`, `missing_docs`) are not
/// here.
const ALLOWED_LINTS: &[&str] = &[
    // A program uses a few of the constants, and mounts the module privately.
    "dead_code",
    "unreachable_pub",
    // Ids decide the names: a module called `sun_room__2` is not snake case to the compiler.
    "non_snake_case",
    // An area with the name of one of its domains: `areas::sun::sun`.
    "clippy::module_inception",
    // `ALL` lists a constant whose id starts with a digit: `_3D_PRINTER_POWER`.
    "clippy::used_underscore_items",
    // Names from Home Assistant are free text: `FooBar` or a web address in one is not a mistake.
    "clippy::doc_markdown",
    "rustdoc::bare_urls",
    // A service takes its target and every field it requires in `new`.
    "clippy::too_many_arguments",
    // A field has a method of its name, whatever the name: `is_volume_muted`, `from_date`, `add`.
    "clippy::wrong_self_convention",
    "clippy::should_implement_trait",
    // A service called `new`, or a field with the name of its service.
    "clippy::self_named_constructors",
    // The choices of a field are Home Assistant's: `low_fan`, `high_fan`, `auto_fan`.
    "clippy::enum_variant_names",
    // A list field converts every value with `|value| value.into()`.
    "clippy::redundant_closure_for_method_calls",
    // A field called `_3d` has a setter and a member of that name.
    "clippy::used_underscore_binding",
    // A service with four yes-or-no fields.
    "clippy::struct_excessive_bools",
    // A field named after its service: `SetLevel` with a `set_level` field.
    "clippy::struct_field_names",
    // `Service::data` writes every field of one service, and `as_str` every choice of one enum.
    "clippy::too_many_lines",
];

// ---------------------------------------------------------------------------------------------
// From tokens to text
// ---------------------------------------------------------------------------------------------

/// A file: its inner docs, then the modules with an empty line between them.
fn separated(docs: &TokenStream, modules: impl Iterator<Item = TokenStream>) -> TokenStream {
    let blank = blank_line();
    let modules = modules.map(|module| quote! { #blank #module });
    quote! { #docs #(#modules)* }
}

/// The first lines of every generated file: the marker, what the file was made from, and what to do
/// instead of editing it. `from` is empty or starts with a space.
fn header(from: &str, regenerate: &str) -> String {
    format!("{GENERATED_MARKER}{from}. Do not edit by hand; regenerate with `{regenerate}`.\n\n")
}

/// The command the header names: [`Options::regenerate_command`], or the default.
fn regenerate_command(options: &Options) -> Result<String, GenerateError> {
    let Some(command) = &options.regenerate_command else {
        return Ok("crabode-codegen generate".to_owned());
    };
    let plain = |c: char| !c.is_control() && c != '`' && !changes_text_direction(c);
    if command.trim().is_empty() || command.trim() != command || !command.chars().all(plain) {
        return Err(GenerateError::RegenerateCommand {
            command: command.clone(),
        });
    }
    Ok(command.clone())
}

/// Lays the tokens out and puts the header on top.
fn render(
    file: &'static str,
    regenerate: &str,
    tokens: TokenStream,
) -> Result<String, GenerateError> {
    let parsed: syn::File = syn::parse2(tokens).map_err(|error| GenerateError::Internal {
        file,
        message: error.to_string(),
    })?;
    let laid_out = prettyplease::unparse(&parsed);
    let mut text = header("", regenerate);
    for line in laid_out.lines() {
        if line.trim() != BLANK_LINE {
            text.push_str(line);
        }
        text.push('\n');
    }
    Ok(text)
}

fn blank_line() -> TokenStream {
    quote! { __crabode_codegen_blank_line__!(); }
}

fn ident(name: &str) -> Ident {
    Ident::new(name, Span::call_site())
}

/// The path of the runtime crate as tokens.
fn runtime_path(path: &str) -> Result<TokenStream, GenerateError> {
    use syn::parse::Parser as _;

    let refused = || GenerateError::RuntimeCrate {
        path: path.to_owned(),
    };
    let parsed = syn::Path::parse_mod_style
        .parse_str(path)
        .map_err(|_| refused())?;
    // `self::` and `super::` mean something else in every module, and a bare name could be one of
    // the generated modules.
    let first = parsed.segments.first().ok_or_else(refused)?;
    if parsed.leading_colon.is_none() && first.ident != "crate" {
        return Err(refused());
    }
    // `crate` only at the very start, and no `self`, `super` or `Self` anywhere: the parser lets
    // them through, a `use` does not.
    let path_keyword = |ident: &Ident| {
        ["crate", "self", "super", "Self"]
            .iter()
            .any(|k| ident == k)
    };
    let rest = parsed
        .segments
        .iter()
        .skip(usize::from(parsed.leading_colon.is_none()));
    if rest.clone().any(|segment| path_keyword(&segment.ident)) {
        return Err(refused());
    }
    let tokens: TokenStream = path.parse().map_err(|_| refused())?;
    // The proof: the path as the generated code uses it.
    syn::parse2::<syn::ItemUse>(quote! { use #tokens::entity::Light; }).map_err(|_| refused())?;
    Ok(tokens)
}

/// `//!` lines for a file. An empty line in `text` is an empty doc line.
fn inner_docs(text: &str) -> TokenStream {
    let lines = text.lines().map(doc_line);
    quote! { #(#![doc = #lines])* }
}

/// `///` lines for an item.
fn outer_doc(text: &str) -> TokenStream {
    let lines = text.lines().map(doc_line);
    quote! { #(#[doc = #lines])* }
}

/// The value of a `doc` attribute that comes out as `/// line`.
fn doc_line(line: &str) -> String {
    if line.is_empty() {
        String::new()
    } else {
        format!(" {line}")
    }
}

/// An id in a code span. An id is whatever Home Assistant made it, so what would end the span or the
/// line is replaced.
fn doc_code(id: &str) -> String {
    let id: String = id
        .chars()
        .filter(|c| !changes_text_direction(*c))
        .map(|c| match c {
            '`' => '\'',
            c if c.is_whitespace() || c.is_control() => ' ',
            c => c,
        })
        .collect();
    format!("`{id}`")
}

/// A name for a doc comment, or the id in a code span when the name is empty.
fn doc_text_or_id(name: &str, id: &str) -> String {
    doc_text(name, true).unwrap_or_else(|| doc_code(id))
}

/// Characters that make text run the other way. The compiler refuses them in comments, and a reader
/// could not trust a line that has them.
fn changes_text_direction(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Free text from Home Assistant as part of one line of a doc comment: on one line (white space of
/// any kind, line ends and control characters included, becomes a single space), without the
/// characters that change the direction of the text, and with a backslash before what Markdown would
/// read as formatting, a link or HTML. `None` when nothing is left.
///
/// `starts_line` is for text that a doc line begins with, where `#`, `-`, `+` and `1.` would start a
/// heading or a list.
fn doc_text(text: &str, starts_line: bool) -> Option<String> {
    let mut plain: Vec<char> = Vec::new();
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() {
            space = true;
        } else if !changes_text_direction(c) {
            if space && !plain.is_empty() {
                plain.push(' ');
            }
            space = false;
            plain.push(c);
        }
    }
    if plain.is_empty() {
        return None;
    }

    let mut escaped = String::new();
    for (index, &c) in plain.iter().enumerate() {
        let before = index.checked_sub(1).map(|index| plain[index]);
        let after = plain.get(index + 1).copied();
        let escape = match c {
            '\\' | '`' | '*' | '[' | ']' | '<' | '>' | '~' => true,
            // Inside a word an underscore is only an underscore.
            '_' => {
                !(before.is_some_and(char::is_alphanumeric)
                    && after.is_some_and(char::is_alphanumeric))
            }
            // `&amp;` is a character reference, `Washer & dryer` is not.
            '&' => after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '#'),
            '#' | '-' | '+' => starts_line && index == 0,
            '.' | ')' => {
                starts_line && index > 0 && plain[..index].iter().all(char::is_ascii_digit)
            }
            _ => false,
        };
        if escape {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    Some(escaped)
}

#[cfg(test)]
mod tests {
    use super::{doc_code, doc_text};

    fn text(input: &str) -> String {
        doc_text(input, true).unwrap_or_default()
    }

    #[test]
    fn ordinary_names_are_left_alone() {
        for name in [
            "Porch",
            "Attic temperature",
            "3D printer Power",
            "Studio CO2 (hourly mean)",
            "garage_door",
            "Washer & dryer",
            "Køkken 🔥",
            "°C",
            "µg/m³",
            "Lamp #2",
            "Up-and-down",
            "50%",
            "Alex's phone: \"work\"",
        ] {
            assert_eq!(text(name), name);
        }
    }

    #[test]
    fn a_name_stays_on_one_line() {
        assert_eq!(
            text("  Porch\r\n\tlamp \u{2028} two\u{0} "),
            "Porch lamp two"
        );
        assert_eq!(text("a\u{a0}b"), "a b");
        assert_eq!(doc_text(" \n\t", true), None);
        assert_eq!(doc_text("", true), None);
    }

    #[test]
    fn characters_that_turn_the_text_around_are_dropped() {
        assert_eq!(
            text("Porch\u{202e}pmal\u{202c} \u{2066}x\u{2069}"),
            "Porchpmal x"
        );
        assert_eq!(doc_text("\u{202e}", true), None);
        assert_eq!(doc_code("a\u{202e}b"), "`ab`");
    }

    #[test]
    fn markdown_is_escaped() {
        assert_eq!(
            text("a `b` *c* [d] <e> ~f~ g\\"),
            "a \\`b\\` \\*c\\* \\[d\\] \\<e\\> \\~f\\~ g\\\\"
        );
        assert_eq!(text("_x_ and a_b and __"), "\\_x\\_ and a_b and \\_\\_");
        assert_eq!(text("&amp; &#38; & Q&A"), "\\&amp; \\&#38; & Q\\&A");
        assert_eq!(text("*/ end"), "\\*/ end");
    }

    #[test]
    fn what_would_start_a_block_is_escaped_at_the_start_of_a_line_only() {
        assert_eq!(text("# Heading"), "\\# Heading");
        assert_eq!(text("- item"), "\\- item");
        assert_eq!(text("+ item"), "\\+ item");
        assert_eq!(text("1. first"), "1\\. first");
        assert_eq!(text("12) twelfth"), "12\\) twelfth");
        assert_eq!(text("v1.2 (new)"), "v1.2 (new)");
        assert_eq!(doc_text("# 1. -", false).unwrap(), "# 1. -");
    }

    #[test]
    fn an_id_in_a_code_span_cannot_end_the_span_or_the_line() {
        assert_eq!(doc_code("porch"), "`porch`");
        assert_eq!(doc_code("a`b\nc"), "`a'b c`");
    }
}
