//! Typed service calls: `services.rs` and `prelude.rs`. See the documentation of [`super`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use proc_macro2::{Literal, TokenStream};
use quote::quote;
use serde_json::Value;

use super::features;
use super::names::{self, Kind, Name, Why};
use super::{
    Domain, Handle, Note, NoteKind, blank_line, doc_code, doc_text, ident, inner_docs,
    note_renamed, outer_doc, separated,
};
use crate::schema::{EntityId, Field, ResponseKind, Selector, Service, Snapshot};

/// The names a service module writes without a path. A service or a choice with one of these
/// names would stand in front of it.
const RESERVED_TYPES: &[&str] = &[
    "Default",
    "Into",
    "IntoIterator",
    "Iterator",
    "None",
    "Option",
    "Some",
    "String",
    "Vec",
];

/// What a service struct has besides the setters of its fields: `new`, its own `target` field, the
/// methods of the `Service` trait, and the methods of the traits it derives or gets from the
/// standard library. A setter of that name would be called instead of them.
const RESERVED_METHODS: &[&str] = &[
    "borrow",
    "borrow_mut",
    "clone",
    "clone_from",
    "data",
    "default",
    "eq",
    "fmt",
    "from",
    "into",
    "ne",
    "new",
    "target",
    "to_owned",
    "try_from",
    "try_into",
    "type_id",
];

/// The methods that handles, arrays, slices and vectors of handles have already, their own and the
/// ones of the usual traits. Their own would be called instead of a service of the same name,
/// without a word from the compiler.
const RESERVED_ON_HANDLES: &[&str] = &[
    // The handle types and the traits of the runtime.
    "as_target",
    "cast",
    "from_id",
    "id",
    "into_target",
    "new",
    // The conditions every handle makes (`crabode_runtime::condition::HANDLE_CONDITIONS`).
    "has_value",
    "is",
    "missing",
    "not_loaded",
    "state_is",
    "unavailable",
    "unknown",
    // The traits every handle and every list has.
    "as_mut",
    "as_ref",
    "borrow",
    "borrow_mut",
    "clamp",
    "clone",
    "clone_from",
    "cmp",
    "default",
    "eq",
    "fmt",
    "from",
    "ge",
    "gt",
    "hash",
    "into",
    "into_iter",
    "le",
    "lt",
    "max",
    "min",
    "ne",
    "partial_cmp",
    "serialize",
    "to_owned",
    "to_string",
    "try_from",
    "try_into",
    "type_id",
    // Arrays, slices and vectors.
    "append",
    "as_mut_slice",
    "as_slice",
    "binary_search",
    "capacity",
    "chunks",
    "clear",
    "concat",
    "contains",
    "dedup",
    "drain",
    "each_ref",
    "ends_with",
    "extend",
    "fill",
    "first",
    "get",
    "insert",
    "is_empty",
    "is_sorted",
    "iter",
    "iter_mut",
    "join",
    "last",
    "leak",
    "len",
    "map",
    "pop",
    "push",
    "remove",
    "repeat",
    "reserve",
    "resize",
    "retain",
    "reverse",
    "rotate_left",
    "rotate_right",
    "shrink_to_fit",
    "sort",
    "splice",
    "split",
    "split_at",
    "split_first",
    "split_last",
    "split_off",
    "starts_with",
    "swap",
    "swap_remove",
    "to_vec",
    "truncate",
    "windows",
];

/// The conditions that the runtime's handle type of a domain makes besides the ones of every handle:
/// `light::PORCH.on()`. They are methods of the handle type, so in that domain they are reserved
/// like [`RESERVED_ON_HANDLES`]: `crabode_runtime::condition::DOMAIN_CONDITIONS`, kept here so that this
/// library does not depend on the runtime. A domain that is not listed has none.
const CONDITIONS_ON_HANDLES: &[(&str, &[&str])] = &[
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

/// The names of the services `ids` of `domain` as methods of its handles: the id, unless a handle
/// or a list of handles has a method of that name already.
fn method_names(domain: &str, ids: &[&str]) -> Vec<Name> {
    let kind = Kind::Function {
        reserved: RESERVED_ON_HANDLES,
    };
    let conditions = CONDITIONS_ON_HANDLES
        .iter()
        .find(|(of, _)| *of == domain)
        .map_or(&[][..], |(_, conditions)| conditions);
    let candidates = ids
        .iter()
        .map(|id| {
            let mut name = names::candidate(id, kind);
            // Only a name that is still the id can be one of these.
            if name.why.is_none() && conditions.contains(&name.text.as_str()) {
                name.text.push('_');
                name.why = Some(Why::Reserved);
            }
            name
        })
        .collect();
    names::settle(ids, candidates, kind, &mut BTreeSet::new())
}

/// The selectors whose value is a string.
const TEXT_SELECTORS: &[&str] = &[
    "addon",
    "app",
    "assist_pipeline",
    "attribute",
    "automation_behavior",
    "backup_location",
    "config_entry",
    "conversation_agent",
    "country",
    "device",
    "device_class",
    "file",
    "icon",
    "language",
    "serial_port",
    "state",
    "state_class",
    "statistic",
    "template",
    "text",
    "theme",
    "unit_of_measurement",
];

/// The selectors whose value has a shape of its own, which is passed on as JSON.
const JSON_SELECTORS: &[&str] = &[
    "action",
    "choose",
    "condition",
    "location",
    "media",
    "numeric_threshold",
    "object",
    "qr_code",
    "trigger",
];

// ---------------------------------------------------------------------------------------------
// The model
// ---------------------------------------------------------------------------------------------

/// The services of one domain: a module of `services.rs`.
pub(super) struct ServiceDomain<'a> {
    domain: &'a str,
    module: Name,
    /// The handle type of the domain, when there is one: what its services are methods of.
    handle: Option<HandleRef>,
    services: Vec<ServiceModel<'a>>,
}

struct ServiceModel<'a> {
    id: &'a str,
    service: &'a Service,
    name: Name,
    /// What the service can be aimed at. `None` for a service without a target.
    accepted: Option<Accepted<'a>>,
    /// Whether the handles of the domain get this service as a method: it is aimed at exactly
    /// the domain it belongs to, and that domain has a handle type.
    is_method: bool,
    fields: Vec<FieldModel<'a>>,
    enums: Vec<EnumModel>,
}

/// What the target of a service is restricted to.
struct Accepted<'a> {
    /// The domains, sorted. `None` when entities of every domain are taken.
    domains: Option<Vec<&'a str>>,
    /// The handle types of those domains, in their order. A domain whose id is no id has none.
    handles: Vec<HandleRef>,
    /// Whether Home Assistant restricts the target further, in ways that are not checked.
    by_integration: bool,
    by_device_class: bool,
    /// A restriction by features that cannot be checked: no domain, or not numbers.
    unchecked_features: bool,
    /// The sets of features an entity of a domain must report every bit of one of, by domain.
    features: Vec<(&'a str, Vec<u64>)>,
}

/// What an entity must support for a field to be taken: one of the bits, or an attribute with one
/// of the values. Checked for entities of `domain`.
struct FieldNeed {
    domain: String,
    features: u64,
    attributes: Vec<(String, Vec<String>)>,
}

/// The handle type of a domain, as generated code names it.
#[derive(Debug, Clone)]
enum HandleRef {
    /// One of the runtime's, by its name: `entity::Light`.
    Runtime(&'static str),
    /// `entity::Sensor<T>`.
    Sensor,
    /// The one the domain's module of `entities.rs` makes: `entities::camera::Camera`.
    Own { module: Name, type_name: Name },
}

impl HandleRef {
    fn of(domain: &str, domains: &[Domain<'_>]) -> Option<Self> {
        match Handle::of(domain) {
            Handle::Typed(type_name) => Some(Self::Runtime(type_name)),
            Handle::Sensor => Some(Self::Sensor),
            Handle::Own => domains
                .iter()
                .find(|known| known.domain == domain)
                .map(|known| Self::Own {
                    module: known.module.clone(),
                    type_name: known.type_name.clone(),
                }),
        }
    }

    /// The name of the type, without a path.
    fn type_name(&self) -> &str {
        match self {
            Self::Runtime(type_name) => type_name,
            Self::Sensor => "Sensor",
            Self::Own { type_name, .. } => &type_name.text,
        }
    }

    /// The type where `entities` is the path of the generated `entities` module (with `::` at its
    /// end) and `value` the type parameter that stands for what a sensor is read as.
    fn path(&self, entities: &TokenStream, value: &TokenStream) -> TokenStream {
        match self {
            Self::Runtime(type_name) => {
                let type_name = ident(type_name);
                quote! { entity::#type_name }
            }
            Self::Sensor => quote! { entity::Sensor<#value> },
            Self::Own { module, type_name } => {
                let (module, type_name) = (module.ident(), type_name.ident());
                quote! { #entities #module::#type_name }
            }
        }
    }
}

struct FieldModel<'a> {
    key: &'a str,
    field: &'a Field,
    /// The name of the setter, of the struct's field and of the parameter of `new`.
    name: Name,
    kind: FieldKind,
    /// Whether the field takes a list of values.
    multiple: bool,
    /// What an entity must support for the field, when Home Assistant says so in a way that can
    /// be checked.
    need: Option<FieldNeed>,
}

#[derive(Debug, Clone, PartialEq)]
enum FieldKind {
    Bool,
    Number,
    Text,
    /// One of the choices of an enum: the index in [`ServiceModel::enums`].
    Choice(usize),
    Entity,
    Area,
    Floor,
    Label,
    Target,
    Rgb,
    ColorTemp,
    Duration,
    /// A duration that can be negative.
    SignedDuration,
    Time,
    Date,
    DateTime,
    /// A value that is always the same: the setter takes no argument.
    Constant(Constant),
    Json,
}

#[derive(Debug, Clone, PartialEq)]
enum Constant {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

struct EnumModel {
    name: Name,
    /// The variants with the value each stands for and the label Home Assistant shows, if any.
    variants: Vec<(Name, String, Option<String>)>,
}

/// What a selector says about the type of a field, before the enum of a choice has a name.
enum Shape {
    Plain(FieldKind),
    Choice(Vec<(String, Option<String>)>),
}

/// The domains that services are aimed at, as far as their ids are ids: each needs a handle type.
pub(super) fn target_domains(snapshot: &Snapshot) -> BTreeSet<&str> {
    let mut domains = BTreeSet::new();
    for service in snapshot.services.values().flat_map(BTreeMap::values) {
        if let Some(target) = &service.target {
            domains.extend(
                restrictions(target)
                    .domains
                    .into_iter()
                    .flatten()
                    .filter(|domain| is_domain(domain)),
            );
        }
    }
    domains
}

/// Whether `domain` is shaped like the domain of an entity id.
fn is_domain(domain: &str) -> bool {
    EntityId::new(&format!("{domain}.x")).is_some()
}

pub(super) fn model<'a>(
    snapshot: &'a Snapshot,
    entity_domains: &[Domain<'_>],
    notes: &mut Vec<Note>,
) -> Vec<ServiceDomain<'a>> {
    let domain_ids: Vec<&str> = snapshot
        .services
        .iter()
        .filter(|(_, services)| !services.is_empty())
        .map(|(domain, _)| domain.as_str())
        .collect();
    let modules = names::assign(&domain_ids, Kind::Module);
    let mut domains = Vec::new();
    for (domain, module) in domain_ids.into_iter().zip(modules) {
        note_renamed(
            notes,
            &module,
            "",
            format_args!("the service domain {domain:?}"),
            format_args!("the module `services::{}`", module.written()),
        );
        let services = &snapshot.services[domain];
        let ids: Vec<&str> = services.keys().map(String::as_str).collect();
        let mut taken = BTreeSet::new();
        let types = Kind::Type {
            reserved: RESERVED_TYPES,
        };
        let candidates = ids.iter().map(|id| names::candidate(id, types)).collect();
        let structs = names::settle(&ids, candidates, types, &mut taken);
        let mut models = Vec::new();
        for ((id, service), name) in services.iter().zip(structs) {
            let path = format!("services::{}::{}", module.written(), name.text);
            note_renamed(
                notes,
                &name,
                "the generated code uses that name itself",
                format_args!("the service `{}`", shown(domain, id)),
                format_args!("`{path}`"),
            );
            let mut model = service_model(domain, id, service, name, &path, notes);
            if let Some(target) = &service.target {
                let accepted = accepted(target, entity_domains);
                model.is_method =
                    accepted.domains.as_deref() == Some(&[domain]) && !accepted.handles.is_empty();
                let checked = match accepted.domains.as_deref() {
                    Some([only]) => Some(*only),
                    Some(domains) if domains.contains(&domain) => Some(domain),
                    _ => None,
                };
                if let Some(checked) = checked {
                    for field in &mut model.fields {
                        field.need = field
                            .field
                            .filter
                            .as_ref()
                            .and_then(|filter| field_need(filter, checked));
                    }
                }
                model.accepted = Some(accepted);
            }
            models.push(model);
        }
        // The enums come after every struct of the module has its name: `<Struct><Field>`.
        for model in &mut models {
            name_enums(domain, &module, model, &mut taken, notes);
        }
        domains.push(ServiceDomain {
            domain,
            module,
            handle: HandleRef::of(domain, entity_domains),
            services: models,
        });
    }
    domains
}

/// `light.turn_on` for a note. Ids are whatever Home Assistant made them, so an odd one is quoted.
fn shown(domain: &str, service: &str) -> String {
    let plain = |id: &str| {
        !id.is_empty()
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    };
    if plain(domain) && plain(service) {
        format!("{domain}.{service}")
    } else {
        format!("{domain:?}.{service:?}")
    }
}

fn service_model<'a>(
    domain: &str,
    id: &'a str,
    service: &'a Service,
    name: Name,
    path: &str,
    notes: &mut Vec<Note>,
) -> ServiceModel<'a> {
    let keys: Vec<&str> = service.fields.keys().map(String::as_str).collect();
    let setters = names::assign(
        &keys,
        Kind::Function {
            reserved: RESERVED_METHODS,
        },
    );
    let mut fields = Vec::new();
    let mut enums = Vec::new();
    for ((key, field), setter) in service.fields.iter().zip(setters) {
        note_renamed(
            notes,
            &setter,
            "a service type has something of that name already",
            format_args!("the field {key:?} of `{}`", shown(domain, id)),
            format_args!("`{}` in `{path}`", setter.written()),
        );
        let (shape, multiple, untyped) = shape(field.selector.as_ref());
        if let Some(why) = untyped {
            notes.push(Note {
                kind: NoteKind::UntypedField,
                text: format!(
                    "the field {key:?} of `{}` takes any JSON value: {why}",
                    shown(domain, id)
                ),
            });
        }
        let kind = match shape {
            Shape::Plain(kind) => kind,
            Shape::Choice(options) => {
                // Named later; until then the candidate keeps the key of the field.
                enums.push((key.as_str(), options));
                FieldKind::Choice(enums.len() - 1)
            }
        };
        fields.push(FieldModel {
            key,
            field,
            name: setter,
            kind,
            multiple,
            need: None,
        });
    }
    let enums = enums
        .into_iter()
        .map(|(key, options)| EnumModel {
            // A placeholder that `name_enums` replaces: the key of the field.
            name: Name {
                text: key.to_owned(),
                raw: false,
                why: None,
            },
            variants: variants(&options),
        })
        .collect();
    ServiceModel {
        id,
        service,
        name,
        // `model` fills these in: they need the handle types.
        accepted: None,
        is_method: false,
        fields,
        enums,
    }
}

/// The variants of an enum, in the order of the options.
fn variants(options: &[(String, Option<String>)]) -> Vec<(Name, String, Option<String>)> {
    let values: Vec<&str> = options.iter().map(|(value, _)| value.as_str()).collect();
    let names = names::assign(&values, Kind::Type { reserved: &[] });
    names
        .into_iter()
        .zip(options.iter())
        .map(|(name, (value, label))| (name, value.clone(), label.clone()))
        .collect()
}

/// Gives the enums of a service their names, `<Struct><Field>`, apart from everything in `taken`.
fn name_enums(
    domain: &str,
    module: &Name,
    model: &mut ServiceModel<'_>,
    taken: &mut BTreeSet<String>,
    notes: &mut Vec<Note>,
) {
    let types = Kind::Type {
        reserved: RESERVED_TYPES,
    };
    let keys: Vec<String> = model
        .enums
        .iter()
        .map(|choice| choice.name.text.clone())
        .collect();
    let candidates = keys
        .iter()
        .map(|key| {
            // The struct has its final name by now: the enum starts with it. Underscores where
            // the two meet would not be camel case to the compiler.
            let field = names::candidate(key, Kind::Type { reserved: &[] });
            let mut text = format!(
                "{}{}",
                model.name.text.trim_end_matches('_'),
                field.text.trim_matches('_')
            );
            text.truncate(names::MAX_LENGTH);
            let reserved = RESERVED_TYPES.contains(&text.as_str());
            if reserved {
                text.push('_');
            }
            // A key that is a name as it is comes before one that had to be changed.
            Name {
                text,
                raw: false,
                why: reserved.then_some(Why::Reserved).or(field.why),
            }
        })
        .collect();
    // Ordered by the service and the field: no key of another service is the same.
    let sort_keys: Vec<String> = keys
        .iter()
        .map(|key| format!("{}\u{0}{key}", model.id))
        .collect();
    let sort_keys: Vec<&str> = sort_keys.iter().map(String::as_str).collect();
    let settled = names::settle(&sort_keys, candidates, types, taken);
    for ((choice, name), key) in model.enums.iter_mut().zip(settled).zip(&keys) {
        if name.why == Some(Why::Collision) {
            notes.push(Note {
                kind: NoteKind::Disambiguated,
                text: format!(
                    "the choices of the field {key:?} of `{}` are `services::{}::{}`: another type \
                     in the same module has the plain name",
                    shown(domain, model.id),
                    module.written(),
                    name.text
                ),
            });
        }
        for (variant, value, _) in &choice.variants {
            if variant.why == Some(Why::Collision) {
                notes.push(Note {
                    kind: NoteKind::Disambiguated,
                    text: format!(
                        "the choice {value:?} of the field {key:?} of `{}` is `{}::{}`: another \
                         choice gives the same name",
                        shown(domain, model.id),
                        name.text,
                        variant.text
                    ),
                });
            }
        }
        choice.name = name;
    }
}

/// What the target description of a service restricts it to.
struct Restrictions<'a> {
    /// The domains, sorted. `None` for any.
    domains: Option<Vec<&'a str>>,
    by_integration: bool,
    by_device_class: bool,
    unchecked_features: bool,
    /// The sets of features by domain, for the domains every filter of which asks for some.
    features: Vec<(&'a str, Vec<u64>)>,
}

/// The numbers of a `supported_features` filter: one, or a list. `None` if any is not a number.
fn feature_numbers(value: &Value) -> Option<Vec<u64>> {
    match value {
        Value::Number(number) => Some(vec![number.as_u64()?]),
        Value::Array(list) => list.iter().map(Value::as_u64).collect(),
        _ => None,
    }
}

/// Reads the target description of a service.
fn restrictions(target: &Value) -> Restrictions<'_> {
    // A list of filters, or a single one as older descriptions have it.
    let filters: Vec<&Value> = match target.get("entity") {
        Some(Value::Array(filters)) => filters.iter().collect(),
        Some(filter @ Value::Object(_)) => vec![filter],
        _ => Vec::new(),
    };
    let mut domains = BTreeSet::new();
    let mut any = filters.is_empty();
    let mut by_integration = false;
    let mut by_device_class = false;
    let mut unchecked_features = false;
    // `None`: some filter of the domain asks for no feature.
    let mut features: BTreeMap<&str, Option<Vec<u64>>> = BTreeMap::new();
    for filter in filters {
        let named: Vec<&str> = match filter.get("domain") {
            Some(Value::String(domain)) => vec![domain.as_str()],
            Some(Value::Array(list)) if !list.is_empty() && list.iter().all(Value::is_string) => {
                list.iter().filter_map(Value::as_str).collect()
            }
            _ => {
                any = true;
                Vec::new()
            }
        };
        domains.extend(named.iter().copied());
        by_integration |= filter.get("integration").is_some();
        by_device_class |= filter.get("device_class").is_some();
        let sets = match filter.get("supported_features") {
            None => None,
            Some(value) => {
                let sets = feature_numbers(value);
                if sets.is_none() || named.is_empty() {
                    unchecked_features = true;
                }
                sets
            }
        };
        for domain in named {
            let entry = features.entry(domain).or_insert_with(|| Some(Vec::new()));
            match (entry.as_mut(), &sets) {
                (Some(known), Some(sets)) => known.extend(sets),
                _ => *entry = None,
            }
        }
    }
    Restrictions {
        domains: (!any).then(|| domains.into_iter().collect()),
        by_integration,
        by_device_class,
        unchecked_features,
        features: features
            .into_iter()
            .filter_map(|(domain, sets)| Some((domain, sets.filter(|sets| !sets.is_empty())?)))
            .collect(),
    }
}

/// What a field's `filter` asks of an entity of `domain`. `None` when it asks for nothing, and when it
/// asks for something that cannot be checked.
///
/// The frontend shows a field when an entity has one of the feature bits or an attribute with one
/// of the values (`_filterField`), and Core checks no field. So a part of the filter that is not
/// understood (a feature that is not a number, an attribute whose values are not all text) leaves
/// the field unchecked: a half of the filter would refuse entities that the frontend accepts.
fn field_need(filter: &Value, domain: &str) -> Option<FieldNeed> {
    let features = match filter.get("supported_features") {
        None => 0,
        Some(value) => feature_numbers(value)?
            .into_iter()
            .fold(0, |all, bit| all | bit),
    };
    let mut attributes: Vec<(String, Vec<String>)> = Vec::new();
    if let Some(wanted) = filter.get("attribute") {
        for (attribute, values) in wanted.as_object()? {
            let values: Option<Vec<String>> = values
                .as_array()?
                .iter()
                .map(|value| value.as_str().map(str::to_owned))
                .collect();
            attributes.push((attribute.clone(), values?));
        }
    }
    (features != 0 || !attributes.is_empty()).then(|| FieldNeed {
        domain: domain.to_owned(),
        features,
        attributes,
    })
}

fn accepted<'a>(target: &'a Value, entity_domains: &[Domain<'_>]) -> Accepted<'a> {
    let restrictions = restrictions(target);
    let handles = restrictions
        .domains
        .iter()
        .flatten()
        .filter(|domain| is_domain(domain))
        .filter_map(|domain| HandleRef::of(domain, entity_domains))
        .collect();
    Accepted {
        domains: restrictions.domains,
        handles,
        by_integration: restrictions.by_integration,
        by_device_class: restrictions.by_device_class,
        unchecked_features: restrictions.unchecked_features,
        features: restrictions.features,
    }
}

/// The type a selector stands for, whether the field takes a list, and for a field that ends up
/// as JSON without being meant to, the reason.
fn shape(selector: Option<&Selector>) -> (Shape, bool, Option<String>) {
    let json = |why: Option<String>| (Shape::Plain(FieldKind::Json), false, why);
    let Some(selector) = selector else {
        return json(None);
    };
    let config = |key: &str| selector.config.get(key);
    let multiple = config("multiple") == Some(&Value::Bool(true));
    let kind = match selector.kind.as_str() {
        "boolean" => FieldKind::Bool,
        // Whatever its step: Home Assistant puts a step of 1 on every number that has none, so
        // the step says how the field is shown, not what the service takes.
        "number" => FieldKind::Number,
        "select" => {
            let options = choices(config("options"));
            let custom = config("custom_value") == Some(&Value::Bool(true));
            return match options {
                Some(options) if !custom => (Shape::Choice(options), multiple, None),
                _ => (Shape::Plain(FieldKind::Text), multiple, None),
            };
        }
        "entity" => FieldKind::Entity,
        "area" => FieldKind::Area,
        "floor" => FieldKind::Floor,
        "label" => FieldKind::Label,
        "target" => FieldKind::Target,
        "color_rgb" => FieldKind::Rgb,
        "color_temp" => FieldKind::ColorTemp,
        "duration" if config("allow_negative") == Some(&Value::Bool(true)) => {
            FieldKind::SignedDuration
        }
        "duration" => FieldKind::Duration,
        "time" => FieldKind::Time,
        "date" => FieldKind::Date,
        "datetime" => FieldKind::DateTime,
        "constant" => match config("value") {
            Some(Value::Bool(value)) => FieldKind::Constant(Constant::Bool(*value)),
            Some(Value::String(value)) => FieldKind::Constant(Constant::Text(value.clone())),
            Some(Value::Number(value)) => match (value.as_i64(), value.as_f64()) {
                (Some(value), _) => FieldKind::Constant(Constant::Int(value)),
                (None, Some(value)) if value.is_finite() => {
                    FieldKind::Constant(Constant::Float(value))
                }
                _ => {
                    return json(Some(
                        "its constant is not a value a field can have".to_owned(),
                    ));
                }
            },
            _ => {
                return json(Some(
                    "its constant is not a value a field can have".to_owned(),
                ));
            }
        },
        kind if TEXT_SELECTORS.contains(&kind) => FieldKind::Text,
        kind if JSON_SELECTORS.contains(&kind) => return json(None),
        kind => {
            return json(Some(format!(
                "the generator does not know the selector {kind:?}"
            )));
        }
    };
    let lists = matches!(
        kind,
        FieldKind::Text | FieldKind::Entity | FieldKind::Area | FieldKind::Floor | FieldKind::Label
    );
    if multiple && !lists {
        return json(Some(format!(
            "the generator has no type for several values of the selector {:?}",
            selector.kind
        )));
    }
    (Shape::Plain(kind), multiple, None)
}

/// The options of a `select` as `(value, label)`, without repeats. `None` when there are none, or
/// when one of them is not a string or a `{label, value}` pair: then the field is text.
fn choices(options: Option<&Value>) -> Option<Vec<(String, Option<String>)>> {
    let mut seen = BTreeSet::new();
    let mut choices = Vec::new();
    for option in options?.as_array()? {
        let (value, label) = match option {
            Value::String(value) => (value, None),
            Value::Object(option) => (
                match option.get("value")? {
                    Value::String(value) => value,
                    _ => return None,
                },
                option.get("label").and_then(Value::as_str),
            ),
            _ => return None,
        };
        if seen.insert(value.as_str()) {
            choices.push((value.clone(), label.map(str::to_owned)));
        }
    }
    (!choices.is_empty()).then_some(choices)
}

// ---------------------------------------------------------------------------------------------
// Types and expressions
// ---------------------------------------------------------------------------------------------

impl ServiceModel<'_> {
    fn required(&self) -> impl Iterator<Item = &FieldModel<'_>> {
        self.fields.iter().filter(|field| field.is_parameter())
    }
}

impl FieldModel<'_> {
    fn is_constant(&self) -> bool {
        matches!(self.kind, FieldKind::Constant(_))
    }

    /// A required field is a parameter of `new`. A required constant is neither a parameter nor a
    /// field of the struct: it is always sent.
    fn is_parameter(&self) -> bool {
        self.field.required && !self.is_constant()
    }

    /// The type of one value. `enums` is the path to the enums of the service, with `::` at its end.
    fn value_type(
        &self,
        model: &ServiceModel<'_>,
        enums: &TokenStream,
        runtime: &TokenStream,
    ) -> TokenStream {
        match &self.kind {
            FieldKind::Bool | FieldKind::Constant(_) => quote! { bool },
            FieldKind::Number => quote! { f64 },
            FieldKind::Text => quote! { String },
            FieldKind::Choice(index) => {
                let name = model.enums[*index].name.ident();
                quote! { #enums #name }
            }
            FieldKind::Entity => quote! { entity::EntityId },
            FieldKind::Area => quote! { #runtime::AreaId },
            FieldKind::Floor => quote! { #runtime::FloorId },
            FieldKind::Label => quote! { #runtime::LabelId },
            FieldKind::Target => quote! { service::Target },
            FieldKind::Rgb => quote! { service::Rgb },
            FieldKind::ColorTemp => quote! { u32 },
            FieldKind::Duration => quote! { ::core::time::Duration },
            FieldKind::SignedDuration => quote! { service::SignedDuration },
            FieldKind::Time => quote! { service::Time },
            FieldKind::Date => quote! { service::Date },
            FieldKind::DateTime => quote! { service::DateTime },
            FieldKind::Json => quote! { service::Value },
        }
    }

    /// The type that is stored: the value, or a list of them.
    fn stored_type(
        &self,
        model: &ServiceModel<'_>,
        enums: &TokenStream,
        runtime: &TokenStream,
    ) -> TokenStream {
        let value = self.value_type(model, enums, runtime);
        if self.multiple {
            quote! { Vec<#value> }
        } else {
            value
        }
    }

    /// The type a setter or `new` takes.
    fn parameter_type(
        &self,
        model: &ServiceModel<'_>,
        enums: &TokenStream,
        runtime: &TokenStream,
    ) -> TokenStream {
        let value = self.value_type(model, enums, runtime);
        let one = match self.kind {
            FieldKind::Number => quote! { impl Into<f64> },
            FieldKind::Text => quote! { impl Into<String> },
            FieldKind::Entity => quote! { impl entity::Entity },
            FieldKind::Target => quote! { impl service::IntoTarget },
            FieldKind::Rgb => quote! { impl Into<service::Rgb> },
            FieldKind::Json => quote! { impl Into<service::Value> },
            _ => value,
        };
        if self.multiple {
            quote! { impl IntoIterator<Item = #one> }
        } else {
            one
        }
    }

    /// Whether what is stored is something else than the parameter as it is.
    fn converts(&self) -> bool {
        self.multiple
            || matches!(
                self.kind,
                FieldKind::Number
                    | FieldKind::Text
                    | FieldKind::Rgb
                    | FieldKind::Json
                    | FieldKind::Entity
                    | FieldKind::Target
            )
    }

    /// The expression that turns the parameter `name` into what is stored.
    fn stored(&self, name: &proc_macro2::Ident) -> TokenStream {
        let one = |value: TokenStream| match self.kind {
            FieldKind::Number | FieldKind::Text | FieldKind::Rgb | FieldKind::Json => {
                Some(quote! { #value.into() })
            }
            FieldKind::Entity => Some(quote! { entity::Entity::id(&#value) }),
            FieldKind::Target => Some(quote! { service::IntoTarget::into_target(#value) }),
            _ => None,
        };
        if self.multiple {
            if let Some(convert) = one(quote! { value }) {
                quote! { #name.into_iter().map(|value| #convert).collect() }
            } else {
                quote! { #name.into_iter().collect() }
            }
        } else {
            one(quote! { #name }).unwrap_or_else(|| quote! { #name })
        }
    }
}

impl Constant {
    /// The constant as the reference that `service::codegen::put` takes.
    fn reference(&self) -> TokenStream {
        match self {
            Self::Bool(value) => quote! { &#value },
            Self::Int(value) => {
                let value = Literal::i64_suffixed(*value);
                quote! { &#value }
            }
            Self::Float(value) => {
                let value = Literal::f64_suffixed(*value);
                quote! { &#value }
            }
            Self::Text(value) => quote! { #value },
        }
    }

    fn shown(&self) -> String {
        match self {
            Self::Bool(value) => format!("`{value}`"),
            Self::Int(value) => format!("`{value}`"),
            Self::Float(value) => format!("`{value}`"),
            Self::Text(value) => doc_code(value),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Doc comments
// ---------------------------------------------------------------------------------------------

/// A number of a selector, without `.0` when it is whole.
fn number(value: &Value) -> Option<String> {
    let number = value.as_f64()?;
    Some(if number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{number:.0}")
    } else {
        number.to_string()
    })
}

/// `0–300 seconds`, `from 0`, `up to 100 %`.
fn range(config: &Value, unit: Option<&str>) -> Option<String> {
    let bound = |key: &str| config.get(key).and_then(number);
    let range = match (bound("min"), bound("max")) {
        (Some(min), Some(max)) => Some(format!("{min}–{max}")),
        (Some(min), None) => Some(format!("from {min}")),
        (None, Some(max)) => Some(format!("up to {max}")),
        (None, None) => None,
    };
    let unit = unit.and_then(|unit| doc_text(unit, false));
    match (range, unit) {
        (Some(range), Some(unit)) => Some(format!("{range} {unit}")),
        (Some(text), None) | (None, Some(text)) => Some(text),
        (None, None) => None,
    }
}

/// ``Transition · Duration it takes to get to the next state. · 0–300 seconds``
fn field_doc(field: &FieldModel<'_>) -> String {
    let mut parts = Vec::new();
    let described = field.field;
    parts.extend(
        described
            .name
            .as_deref()
            .and_then(|name| doc_text(name, true)),
    );
    if parts.is_empty() || field.name.why.is_some() {
        parts.push(format!("field {}", doc_code(field.key)));
    }
    parts.extend(
        described
            .description
            .as_deref()
            .and_then(|description| doc_text(description, false)),
    );
    let empty = Value::Null;
    let config = described
        .selector
        .as_ref()
        .map_or(&empty, |selector| &selector.config);
    let text = |key: &str| config.get(key).and_then(Value::as_str);
    match &field.kind {
        FieldKind::Number => {
            parts.extend(range(config, text("unit_of_measurement")));
        }
        FieldKind::ColorTemp => {
            let unit = match text("unit") {
                Some("kelvin") => "K",
                Some("mired") | None => "mireds",
                Some(_) => "",
            };
            parts.extend(range(config, Some(unit).filter(|unit| !unit.is_empty())));
        }
        FieldKind::Constant(constant) => parts.push(format!("sends {}", constant.shown())),
        FieldKind::Duration => parts.push("whole milliseconds".to_owned()),
        FieldKind::SignedDuration => {
            parts.push("whole milliseconds, negative to go back".to_owned());
        }
        FieldKind::Time => parts.push("whole seconds".to_owned()),
        FieldKind::DateTime => {
            parts.push("whole seconds, in the time zone of Home Assistant".to_owned());
        }
        FieldKind::Entity => {
            let domains: Vec<String> = match config.get("domain") {
                Some(Value::String(domain)) => vec![doc_code(domain)],
                Some(Value::Array(domains)) => domains
                    .iter()
                    .filter_map(Value::as_str)
                    .map(doc_code)
                    .collect(),
                _ => Vec::new(),
            };
            if !domains.is_empty() {
                parts.push(format!(
                    "of the domain {} (any entity is taken: the compiler does not check this)",
                    domains.join(" or ")
                ));
            }
        }
        FieldKind::Json => {
            if let Some(selector) = &described.selector {
                parts.push(format!(
                    "JSON for the selector {}",
                    doc_code(&selector.kind)
                ));
            }
        }
        _ => {}
    }
    if described.advanced {
        parts.push("advanced".to_owned());
    }
    if let Some(section) = &described.section {
        parts.push(format!("section {}", doc_code(section)));
    }
    match &field.need {
        Some(need) => parts.push(need_doc(need)),
        None if described.filter.is_some() => {
            parts.push("only for entities that support it".to_owned());
        }
        None => {}
    }
    parts.join(" · ")
}

/// What a field needs, for its doc comment: `only for entities that report TRANSITION: …`.
fn need_doc(need: &FieldNeed) -> String {
    let mut ways = Vec::new();
    if need.features != 0 {
        ways.push(format!(
            "report {}",
            features::describe(&need.domain, need.features, " or ")
        ));
    }
    for (attribute, values) in &need.attributes {
        let values: Vec<String> = values.iter().map(|value| doc_code(value)).collect();
        ways.push(format!(
            "have {} {}",
            doc_code(attribute),
            values.join(" or ")
        ));
    }
    format!(
        "only for entities that {}; checked before the call is sent",
        ways.join(", or ")
    )
}

/// `` `light.turn_on` `` in a doc comment.
fn service_code(domain: &str, id: &str) -> String {
    doc_code(&format!("{domain}.{id}"))
}

/// The first lines of the documentation of a service: its name, its id and its description.
fn service_doc(domain: &str, model: &ServiceModel<'_>) -> String {
    let mut doc = String::new();
    if let Some(name) = model
        .service
        .name
        .as_deref()
        .and_then(|name| doc_text(name, true))
    {
        doc.push_str(&name);
        doc.push_str(" · ");
    }
    doc.push_str(&service_code(domain, model.id));
    if let Some(description) = model
        .service
        .description
        .as_deref()
        .and_then(|description| doc_text(description, true))
    {
        doc.push_str("\n\n");
        doc.push_str(&description);
    }
    doc
}

/// What a service can be aimed at, a sentence per line. The first is what the types say, the
/// others what they cannot.
fn target_doc(accepted: &Accepted<'_>) -> Vec<String> {
    let mut doc = vec![match &accepted.domains {
        Some(domains) => {
            let list: Vec<String> = domains.iter().map(|domain| doc_code(domain)).collect();
            format!(
                "entities of the {} {}, or areas, floors and labels.",
                if list.len() == 1 { "domain" } else { "domains" },
                list.join(", ")
            )
        }
        None => "entities of any domain, areas, floors and labels.".to_owned(),
    }];
    for (domain, sets) in &accepted.features {
        let needs: Vec<String> = sets
            .iter()
            .map(|set| features::describe(domain, *set, " and "))
            .collect();
        let whose = if accepted
            .domains
            .as_ref()
            .is_some_and(|domains| domains.len() > 1)
        {
            format!("of the domain {} ", doc_code(domain))
        } else {
            String::new()
        };
        doc.push(format!(
            "Each entity {whose}it names must report {}: a call that names one that does not is \
             refused before it is sent.",
            needs.join(", or ")
        ));
    }
    let mut unchecked = Vec::new();
    if accepted.by_integration {
        unchecked.push("of one integration");
    }
    if accepted.by_device_class {
        unchecked.push("of some device classes");
    }
    if accepted.unchecked_features {
        unchecked.push("that support this");
    }
    let further = (!unchecked.is_empty()).then(|| unchecked.join(" and "));
    if let Some(further) = further {
        doc.push(format!(
            "Home Assistant takes only entities {further}: the compiler does not check that."
        ));
    }
    doc
}

fn response_doc(response: ResponseKind) -> Option<&'static str> {
    match response {
        ResponseKind::None => None,
        ResponseKind::Optional => Some("Answers with data when it is asked to."),
        ResponseKind::Required => Some("Answers with data, and only works when it is asked to."),
    }
}

// ---------------------------------------------------------------------------------------------
// services.rs
// ---------------------------------------------------------------------------------------------

pub(super) fn services_file(domains: &[ServiceDomain<'_>], runtime: &TokenStream) -> TokenStream {
    let docs = inner_docs(
        "One type per service, in a module per domain.

A value of such a type is one call: what it is aimed at and the fields that were set.
`new` takes the target and the fields the service requires, and every other field has a
method of its name. Nothing is sent from here: the types implement the `Service` trait of
the runtime, which turns them into the call that goes to Home Assistant.

What a service can be aimed at is part of its type: `light::TurnOn::new` takes lights, lists
of lights, and what the compiler cannot check (an entity id, an area, a floor, a label, a
`Target`), and it does not take a switch. A field with a fixed list of choices has an enum
named after the service and the field. A field that takes an entity takes one of any domain:
there the compiler checks nothing.

A number is given as a whole number or with a fraction (`.transition(2)`, `.transition(0.5)`),
and a whole number is sent as one. A number that is none (NaN, an infinity) is sent as
`null`, and whatever sends the call refuses it with an error that names the field
(`ServiceCall::null_fields`). A call that is aimed at a list with nothing in it is not sent
either (`ServiceCall::has_empty_target`): there is nothing to do.",
    );
    let modules = domains.iter().map(|domain| {
        let module = domain.module.ident();
        let doc = outer_doc(&format!(
            "The services of the {} domain.",
            doc_code(domain.domain)
        ));
        let uses_entities = domain.services.iter().any(|model| {
            model.accepted.is_some()
                || model
                    .fields
                    .iter()
                    .any(|field| field.kind == FieldKind::Entity)
        });
        let import = if uses_entities {
            quote! { use #runtime::{entity, service}; }
        } else {
            quote! { use #runtime::service; }
        };
        let services = domain
            .services
            .iter()
            .map(|model| service_items(domain.domain, model, runtime));
        quote! {
            #doc
            pub mod #module {
                #import
                #(#services)*
            }
        }
    });
    separated(&docs, modules)
}

/// The struct of one service with everything that belongs to it.
fn service_items(domain: &str, model: &ServiceModel<'_>, runtime: &TokenStream) -> TokenStream {
    let blank = blank_line();
    let name = model.name.ident();
    let here = TokenStream::new();

    let mut doc = service_doc(domain, model);
    if let Some(accepted) = &model.accepted {
        let _ = write!(doc, "\n\nAimed at {}", target_doc(accepted).join("\n"));
    }
    if let Some(response) = response_doc(model.service.response) {
        let _ = write!(doc, "\n\n{response}");
    }
    let doc = outer_doc(&doc);

    // The struct.
    let has_parameters = model.accepted.is_some() || model.required().next().is_some();
    let derives = if has_parameters {
        quote! { #[derive(Debug, Clone, PartialEq)] }
    } else {
        quote! { #[derive(Debug, Clone, Default, PartialEq)] }
    };
    let target_member = model
        .accepted
        .as_ref()
        .map(|_| quote! { target: service::Target, });
    let members = model
        .fields
        .iter()
        .filter(|field| !(field.is_constant() && field.field.required))
        .map(|field| {
            let member = field.name.ident();
            let stored = field.stored_type(model, &here, runtime);
            if field.is_constant() || field.field.required {
                quote! { #member: #stored, }
            } else {
                quote! { #member: Option<#stored>, }
            }
        });

    // `new`.
    let target_parameter = model
        .accepted
        .as_ref()
        .map(|_| quote! { target: impl service::TargetFor<Self>, });
    let parameters = model.required().map(|field| {
        let parameter = field.name.ident();
        let parameter_type = field.parameter_type(model, &here, runtime);
        quote! { #parameter: #parameter_type, }
    });
    let target_value = model
        .accepted
        .as_ref()
        .map(|_| quote! { target: service::IntoTarget::into_target(target), });
    let values = model
        .fields
        .iter()
        .filter(|field| !(field.is_constant() && field.field.required))
        .map(|field| {
            let member = field.name.ident();
            if field.is_constant() {
                quote! { #member: false, }
            } else if field.field.required {
                let stored = field.stored(&member);
                if field.converts() {
                    quote! { #member: #stored, }
                } else {
                    quote! { #member, }
                }
            } else {
                quote! { #member: None, }
            }
        });
    let mut new_doc = match &model.accepted {
        Some(accepted) => format!("A call aimed at `target`: {}", target_doc(accepted)[0]),
        None => "A call with nothing set but what the service requires.".to_owned(),
    };
    for field in model.required() {
        let _ = write!(
            new_doc,
            "\n\n- `{}`: {}",
            field.name.written(),
            field_doc(field)
        );
    }
    let new_doc = outer_doc(&new_doc);
    let new_body = if has_parameters {
        quote! { Self { #target_value #(#values)* } }
    } else {
        quote! { Self::default() }
    };

    // The setters.
    let setters = model
        .fields
        .iter()
        .filter(|field| !field.field.required)
        .map(|field| {
            let setter = field.name.ident();
            let doc = outer_doc(&field_doc(field));
            if field.is_constant() {
                quote! {
                    #blank
                    #doc
                    #[must_use]
                    pub fn #setter(mut self) -> Self {
                        self.#setter = true;
                        self
                    }
                }
            } else {
                let parameter_type = field.parameter_type(model, &here, runtime);
                let stored = field.stored(&ident("value"));
                quote! {
                    #blank
                    #doc
                    #[must_use]
                    pub fn #setter(mut self, value: #parameter_type) -> Self {
                        self.#setter = Some(#stored);
                        self
                    }
                }
            }
        });

    // The `Service` trait.
    let service_id = Literal::string(model.id);
    let response = ident(match model.service.response {
        ResponseKind::None => "None",
        ResponseKind::Optional => "Optional",
        ResponseKind::Required => "Required",
    });
    let target = if model.accepted.is_some() {
        quote! { Some(&self.target) }
    } else {
        quote! { None }
    };
    let puts: Vec<TokenStream> = model
        .fields
        .iter()
        .map(|field| {
            let key = Literal::string(field.key);
            let member = field.name.ident();
            match &field.kind {
                FieldKind::Constant(constant) => {
                    let constant = constant.reference();
                    if field.field.required {
                        quote! { service::codegen::put(&mut data, #key, #constant); }
                    } else {
                        quote! {
                            if self.#member {
                                service::codegen::put(&mut data, #key, #constant);
                            }
                        }
                    }
                }
                _ if field.field.required => {
                    quote! { service::codegen::put(&mut data, #key, &self.#member); }
                }
                _ => quote! { service::codegen::put_some(&mut data, #key, &self.#member); },
            }
        })
        .collect();
    let data = if puts.is_empty() {
        quote! { service::Map::new() }
    } else {
        quote! {
            let mut data = service::Map::new();
            #(#puts)*
            data
        }
    };

    // What an entity must support.
    let mut always: Vec<TokenStream> = model
        .accepted
        .iter()
        .flat_map(|accepted| &accepted.features)
        .map(|(domain, sets)| {
            let domain = Literal::string(domain);
            let sets = sets.iter().map(|set| Literal::u64_unsuffixed(*set));
            quote! { service::Requirement::service(#domain, &[#(#sets),*]) }
        })
        .collect();
    let mut when_set = Vec::new();
    for field in &model.fields {
        let Some(need) = &field.need else {
            continue;
        };
        let key = Literal::string(field.key);
        let domain = Literal::string(&need.domain);
        let features = (need.features != 0).then(|| {
            let bits = Literal::u64_unsuffixed(need.features);
            quote! { .features(#bits) }
        });
        let attributes = need.attributes.iter().map(|(attribute, values)| {
            let attribute = Literal::string(attribute);
            let values = values.iter().map(|value| Literal::string(value));
            quote! { .attribute(#attribute, &[#(#values),*]) }
        });
        let requirement =
            quote! { service::Requirement::field(#key, #domain) #features #(#attributes)* };
        let member = field.name.ident();
        if field.field.required {
            always.push(requirement);
        } else if field.is_constant() {
            when_set.push(quote! { if self.#member { needs.push(#requirement); } });
        } else {
            when_set.push(quote! { if self.#member.is_some() { needs.push(#requirement); } });
        }
    }
    let requirements = match (always.is_empty(), when_set.is_empty()) {
        (true, true) => None,
        (_, true) => Some(quote! { Vec::from([#(#always),*]) }),
        (true, false) => Some(quote! {
            let mut needs = Vec::new();
            #(#when_set)*
            needs
        }),
        (false, false) => Some(quote! {
            let mut needs = Vec::from([#(#always),*]);
            #(#when_set)*
            needs
        }),
    };
    let requirements = requirements.map(|body| {
        quote! {
            #blank
            fn requirements(&self) -> Vec<service::Requirement> {
                #body
            }
        }
    });

    // What it can be aimed at. The type parameters have names that no service can have.
    let accepts = model.accepted.as_ref().map(|accepted| {
        if accepted.domains.is_none() {
            quote! { impl<__E: entity::Entity> service::Accepts<__E> for #name {} }
        } else {
            // From `<here>::services::<domain>` up to `<here>`.
            let entities = quote! { super::super::entities:: };
            let typed = accepted.handles.iter().map(|handle| {
                let path = handle.path(&entities, &quote! { __T });
                let generics = matches!(handle, HandleRef::Sensor).then(|| quote! { <__T> });
                quote! { impl #generics service::Accepts<#path> for #name {} }
            });
            quote! {
                #(#typed)*
                impl service::Accepts<entity::EntityId> for #name {}
            }
        }
    });

    let enums = model.fields.iter().filter_map(|field| {
        let FieldKind::Choice(index) = field.kind else {
            return None;
        };
        let choice = model.enums.get(index)?;
        Some(enum_items(domain, model, field, choice))
    });
    let domain = Literal::string(domain);

    quote! {
        #blank
        #doc
        #derives
        pub struct #name {
            #target_member
            #(#members)*
        }
        #blank
        impl #name {
            #new_doc
            #[must_use]
            pub fn new(#target_parameter #(#parameters)*) -> Self {
                #new_body
            }
            #(#setters)*
        }
        #blank
        impl service::Service for #name {
            const DOMAIN: &'static str = #domain;
            const SERVICE: &'static str = #service_id;
            const RESPONSE: service::ResponseKind = service::ResponseKind::#response;
            #blank
            fn target(&self) -> Option<&service::Target> {
                #target
            }
            #blank
            fn data(&self) -> service::Map<String, service::Value> {
                #data
            }
            #requirements
        }
        #accepts
        #(#enums)*
    }
}

/// The enum of a field with a fixed list of choices.
fn enum_items(
    domain: &str,
    model: &ServiceModel<'_>,
    field: &FieldModel<'_>,
    choice: &EnumModel,
) -> TokenStream {
    let blank = blank_line();
    let name = choice.name.ident();
    let doc = outer_doc(&format!(
        "The choices of the field {} of {}.",
        doc_code(field.key),
        service_code(domain, model.id)
    ));
    let variants = choice.variants.iter().map(|(variant, value, label)| {
        let variant = variant.ident();
        let mut doc = String::new();
        if let Some(label) = label.as_deref().and_then(|label| doc_text(label, true)) {
            doc.push_str(&label);
            doc.push_str(" · ");
        }
        doc.push_str(&doc_code(value));
        let doc = outer_doc(&doc);
        quote! { #doc #variant, }
    });
    let arms = choice.variants.iter().map(|(variant, value, _)| {
        let variant = variant.ident();
        let value = Literal::string(value);
        quote! { Self::#variant => #value, }
    });
    quote! {
        #blank
        #doc
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum #name {
            #(#variants)*
        }
        #blank
        impl #name {
            #[doc = " The choice as Home Assistant writes it."]
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    #(#arms)*
                }
            }
        }
        #blank
        impl service::codegen::FieldValue for #name {
            fn to_value(&self) -> service::Value {
                service::Value::from(self.as_str())
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// prelude.rs
// ---------------------------------------------------------------------------------------------

/// How many service types, enums and extension methods there are: for the summary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServiceCounts {
    /// Services, each a struct.
    pub services: usize,
    /// Enums of fields with a fixed list of choices.
    pub enums: usize,
    /// Methods on handle types, in the extension traits of the prelude.
    pub extension_methods: usize,
}

pub(super) fn counts(domains: &[ServiceDomain<'_>]) -> ServiceCounts {
    let mut counts = ServiceCounts::default();
    for domain in domains {
        for model in &domain.services {
            counts.services += 1;
            counts.enums += model.enums.len();
            counts.extension_methods += usize::from(model.is_method);
        }
    }
    counts
}

pub(super) fn prelude_file(
    domains: &[ServiceDomain<'_>],
    runtime: &TokenStream,
    notes: &mut Vec<Note>,
) -> TokenStream {
    let docs = inner_docs(
        "The services of each domain as methods of its handles: `use generated::prelude::*;`.

With the traits of this module in scope, a service that is aimed at the entities of its own
domain is a method of the handle type of that domain, and of everything that is a list of
such handles: an array, a slice, a `Vec`, owned or borrowed. `light::PORCH.turn_on()` is
`services::light::TurnOn::new(light::PORCH)`. The fields the service requires are the
arguments of the method, and the others follow as methods of what it returns. The handle or
the list is only looked at, so `self.lights.turn_off()` works on a field.",
    );
    // The domains whose handles get methods, each with those services.
    let extended: Vec<(&ServiceDomain<'_>, &HandleRef, Vec<&ServiceModel<'_>>)> = domains
        .iter()
        .filter_map(|domain| {
            let methods: Vec<_> = domain
                .services
                .iter()
                .filter(|model| model.is_method)
                .collect();
            Some((domain, domain.handle.as_ref()?, methods)).filter(|(.., m)| !m.is_empty())
        })
        .collect();
    // A trait per handle type, named after it. Two domains can give one name (`media_player`
    // and `media__player`).
    let traits = Kind::Type { reserved: &[] };
    let keys: Vec<&str> = extended.iter().map(|(domain, ..)| domain.domain).collect();
    let candidates = extended
        .iter()
        .map(|(_, handle, _)| Name {
            text: format!("{}Ext", handle.type_name().trim_end_matches('_')),
            raw: false,
            why: None,
        })
        .collect();
    let trait_names = names::settle(&keys, candidates, traits, &mut BTreeSet::new());

    let mut items: BTreeMap<String, TokenStream> = BTreeMap::new();
    let mut runtime_handles = false;
    for ((domain, handle, methods), trait_name) in extended.into_iter().zip(trait_names) {
        note_renamed(
            notes,
            &trait_name,
            "",
            format_args!(
                "the trait with the methods of the domain `{}`",
                domain.domain
            ),
            format_args!("`prelude::{}`", trait_name.text),
        );
        runtime_handles |= !matches!(handle, HandleRef::Own { .. });
        let ids: Vec<&str> = methods.iter().map(|model| model.id).collect();
        let method_names = method_names(domain.domain, &ids);
        let type_name = handle.type_name();
        let module = domain.module.ident();
        // From `<here>::prelude` up to `<here>`.
        let enums = quote! { super::services::#module:: };
        let kind = handle.path(&quote! { super::entities:: }, &quote! { __V });
        let blank = blank_line();
        let methods = methods.iter().zip(method_names).enumerate().map(
            |(index, (model, method))| {
                note_renamed(
                    notes,
                    &method,
                    "handles and lists of handles have a method of that name already",
                    format_args!(
                        "the service `{}` as a method",
                        shown(domain.domain, model.id)
                    ),
                    format_args!("`{}` in `prelude::{}`", method.written(), trait_name.text),
                );
                let method = method.ident();
                let service = model.name.ident();
                let mut doc = service_doc(domain.domain, model);
                for field in model.required() {
                    let _ = write!(
                        doc,
                        "\n\n- `{}`: {}",
                        field.name.written(),
                        field_doc(field)
                    );
                }
                let doc = outer_doc(&doc);
                let parameters = model.required().map(|field| {
                    let parameter = field.name.ident();
                    let parameter_type = field.parameter_type(model, &enums, runtime);
                    quote! { #parameter: #parameter_type, }
                });
                let arguments = model.required().map(|field| field.name.ident());
                let blank = (index > 0).then(blank_line);
                // The target is taken as a `Target`, which every service takes: that these are
                // handles of the right domain is what the trait is implemented for.
                quote! {
                    #blank
                    #doc
                    #[must_use]
                    fn #method(&self, #(#parameters)*) -> #enums #service {
                        #enums #service::new(service::AsTarget::as_target(self), #(#arguments),*)
                    }
                }
            },
        );
        let doc = outer_doc(&format!(
            "The services of the {} domain as methods of `{type_name}` handles and of lists of \
             them.",
            doc_code(domain.domain)
        ));
        let trait_name = trait_name.ident();
        // The type parameters have names that no generated type can have.
        let (generics, implement) = match handle {
            HandleRef::Sensor => (
                quote! { <__V> },
                quote! {
                    impl<__V, __T: service::AsTarget<Kind = #kind> + ?Sized> #trait_name<__V>
                        for __T {}
                },
            ),
            _ => (
                TokenStream::new(),
                quote! {
                    impl<__T: service::AsTarget<Kind = #kind> + ?Sized> #trait_name for __T {}
                },
            ),
        };
        items.insert(
            trait_name.to_string(),
            quote! {
                #doc
                pub trait #trait_name #generics: service::AsTarget<Kind = #kind> {
                    #(#methods)*
                }
                #blank
                #implement
            },
        );
    }
    let import = (!items.is_empty()).then(|| {
        let blank = blank_line();
        if runtime_handles {
            quote! {
                #blank
                use #runtime::{entity, service};
            }
        } else {
            quote! {
                #blank
                use #runtime::service;
            }
        }
    });
    let docs = quote! { #docs #import };
    separated(&docs, items.into_values())
}

#[cfg(test)]
mod tests {
    use super::{CONDITIONS_ON_HANDLES, RESERVED_ON_HANDLES, method_names};
    use crate::generate::names::Why;

    /// The generator has its own copy of both tables, so that the library does not need the
    /// runtime.
    #[test]
    fn the_conditions_of_handles_are_the_ones_of_the_runtime() {
        assert_eq!(
            CONDITIONS_ON_HANDLES,
            crabode_runtime::condition::DOMAIN_CONDITIONS
        );
        for condition in crabode_runtime::condition::HANDLE_CONDITIONS {
            assert!(RESERVED_ON_HANDLES.contains(condition), "{condition}");
        }
    }

    #[test]
    fn a_service_named_like_a_condition_of_its_domain_gets_out_of_the_way() {
        let written = |domain: &str, ids: &[&str]| -> Vec<(String, Option<Why>)> {
            method_names(domain, ids)
                .into_iter()
                .map(|name| (name.written(), name.why))
                .collect()
        };
        let plain = |name: &str| (name.to_owned(), None);
        let reserved = |name: &str| (name.to_owned(), Some(Why::Reserved));
        // What every handle has is reserved in every domain, a made one included.
        assert_eq!(
            written("light", &["is", "unavailable", "turn_on", "id"]),
            [
                reserved("is_"),
                reserved("unavailable_"),
                plain("turn_on"),
                reserved("id_")
            ]
        );
        assert_eq!(
            written("camera", &["state_is", "snapshot"]),
            [reserved("state_is_"), plain("snapshot")]
        );
        // What only the handles of some domains have is reserved there, and free elsewhere:
        // a lock has `open` for its service, a cover has it as a condition.
        assert_eq!(
            written("cover", &["open", "open_cover", "closed"]),
            [reserved("open_"), plain("open_cover"), reserved("closed_")]
        );
        assert_eq!(
            written("lock", &["open", "lock", "locked"]),
            [plain("open"), plain("lock"), reserved("locked_")]
        );
        assert_eq!(
            written("camera", &["on", "off", "above"]),
            [plain("on"), plain("off"), plain("above")]
        );
        assert_eq!(
            written("sensor", &["above", "on"]),
            [reserved("above_"), plain("on")]
        );
        // The name with the `_` may be taken by another service: the usual number.
        assert_eq!(
            written("light", &["on", "on_", "off"]),
            [
                ("on__2".to_owned(), Some(Why::Collision)),
                plain("on_"),
                reserved("off_")
            ]
        );
    }
}
