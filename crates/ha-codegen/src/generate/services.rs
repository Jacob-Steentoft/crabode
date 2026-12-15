//! Typed service calls: `services.rs` and `prelude.rs`. See the documentation of [`super`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use proc_macro2::{Literal, TokenStream};
use quote::quote;
use serde_json::Value;

use super::names::{self, Kind, Name, Why};
use super::{
    Handle, Note, NoteKind, blank_line, doc_code, doc_text, ident, inner_docs, note_renamed,
    outer_doc, separated,
};
use crate::schema::{Field, ResponseKind, Selector, Service, Snapshot};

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
    "cast",
    "from_id",
    "id",
    "into_target",
    "new",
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

/// The selectors whose value is a string.
const TEXT_SELECTORS: &[&str] = &[
    "addon",
    "assist_pipeline",
    "attribute",
    "backup_location",
    "config_entry",
    "conversation_agent",
    "country",
    "device",
    "icon",
    "language",
    "state",
    "statistic",
    "template",
    "text",
    "theme",
];

/// The selectors whose value has a shape of its own, which is passed on as JSON.
const JSON_SELECTORS: &[&str] = &[
    "action",
    "condition",
    "location",
    "media",
    "object",
    "trigger",
];

// ---------------------------------------------------------------------------------------------
// The model
// ---------------------------------------------------------------------------------------------

/// The services of one domain: a module of `services.rs`.
pub(super) struct ServiceDomain<'a> {
    domain: &'a str,
    module: Name,
    services: Vec<ServiceModel<'a>>,
}

struct ServiceModel<'a> {
    id: &'a str,
    service: &'a Service,
    name: Name,
    /// What the service can be aimed at. `None` for a service without a target.
    accepted: Option<Accepted>,
    fields: Vec<FieldModel<'a>>,
    enums: Vec<EnumModel>,
}

/// What the target of a service is restricted to.
struct Accepted {
    /// The domains, sorted. `None` when entities of every domain are taken.
    domains: Option<Vec<String>>,
    /// Whether Home Assistant restricts the target further, in ways a type cannot show.
    by_integration: bool,
    by_features: bool,
}

struct FieldModel<'a> {
    key: &'a str,
    field: &'a Field,
    /// The name of the setter, of the struct's field and of the parameter of `new`.
    name: Name,
    kind: FieldKind,
    /// Whether the field takes a list of values.
    multiple: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum FieldKind {
    Bool,
    Int,
    Float,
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

pub(super) fn model<'a>(snapshot: &'a Snapshot, notes: &mut Vec<Note>) -> Vec<ServiceDomain<'a>> {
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
            models.push(service_model(domain, id, service, name, &path, notes));
        }
        // The enums come after every struct of the module has its name: `<Struct><Field>`.
        for model in &mut models {
            name_enums(domain, &module, model, &mut taken, notes);
        }
        domains.push(ServiceDomain {
            domain,
            module,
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
            variants: variants(options),
        })
        .collect();
    ServiceModel {
        id,
        service,
        name,
        accepted: service.target.as_ref().map(accepted),
        fields,
        enums,
    }
}

/// The variants of an enum, in the order of the options.
fn variants(options: Vec<(String, Option<String>)>) -> Vec<(Name, String, Option<String>)> {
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

/// Reads the target description of a service.
fn accepted(target: &Value) -> Accepted {
    // A list of filters, or a single one as older descriptions have it.
    let filters: Vec<&Value> = match target.get("entity") {
        Some(Value::Array(filters)) => filters.iter().collect(),
        Some(filter @ Value::Object(_)) => vec![filter],
        _ => Vec::new(),
    };
    let mut domains = BTreeSet::new();
    let mut any = filters.is_empty();
    let mut by_integration = false;
    let mut by_features = false;
    for filter in filters {
        match filter.get("domain") {
            Some(Value::String(domain)) => {
                domains.insert(domain.clone());
            }
            Some(Value::Array(list)) if !list.is_empty() && list.iter().all(Value::is_string) => {
                domains.extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            _ => any = true,
        }
        by_integration |= filter.get("integration").is_some();
        by_features |=
            filter.get("supported_features").is_some() || filter.get("device_class").is_some();
    }
    Accepted {
        domains: (!any).then(|| domains.into_iter().collect()),
        by_integration,
        by_features,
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
        "number" => {
            if whole_numbers(&selector.config) {
                FieldKind::Int
            } else {
                FieldKind::Float
            }
        }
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

/// Whether a `number` selector describes whole numbers: its step is a whole number (without a step,
/// it has both bounds), and the bounds it has are whole numbers.
fn whole_numbers(config: &Value) -> bool {
    let whole = |value: &Value| value.as_f64().is_some_and(|number| number.fract() == 0.0);
    let bounds: Vec<&Value> = ["min", "max"]
        .iter()
        .filter_map(|key| config.get(key))
        .collect();
    let step = match config.get("step") {
        Some(step @ Value::Number(_)) => whole(step) && step.as_f64() != Some(0.0),
        Some(_) => false,
        None => bounds.len() == 2,
    };
    step && bounds.into_iter().all(whole)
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

    /// Whether the methods of a handle type get this service: it is aimed at exactly the domain it
    /// belongs to, and that domain has a handle type.
    fn extends(&self, domain: &str) -> bool {
        Handle::of(domain) != Handle::Generic
            && self
                .accepted
                .as_ref()
                .and_then(|accepted| accepted.domains.as_deref())
                .is_some_and(|domains| domains == [domain])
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
            FieldKind::Int => quote! { i64 },
            FieldKind::Float => quote! { f64 },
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
                FieldKind::Text
                    | FieldKind::Rgb
                    | FieldKind::Json
                    | FieldKind::Entity
                    | FieldKind::Target
            )
    }

    /// The expression that turns the parameter `name` into what is stored.
    fn stored(&self, name: &proc_macro2::Ident) -> TokenStream {
        let one = |value: TokenStream| match self.kind {
            FieldKind::Text | FieldKind::Rgb | FieldKind::Json => Some(quote! { #value.into() }),
            FieldKind::Entity => Some(quote! { entity::Entity::id(&#value) }),
            FieldKind::Target => Some(quote! { service::IntoTarget::into_target(#value) }),
            _ => None,
        };
        if self.multiple {
            match one(quote! { value }) {
                Some(convert) => quote! { #name.into_iter().map(|value| #convert).collect() },
                None => quote! { #name.into_iter().collect() },
            }
        } else {
            one(quote! { #name }).unwrap_or_else(|| quote! { #name })
        }
    }
}

impl Constant {
    /// The constant as the reference that `service::put` takes.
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
        FieldKind::Int | FieldKind::Float => {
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
                parts.push(format!("of the domain {}", domains.join(" or ")));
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
    if described.filter.is_some() {
        parts.push("only for entities that support it".to_owned());
    }
    parts.join(" · ")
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
fn target_doc(accepted: &Accepted) -> Vec<String> {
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
    if let Some(domains) = &accepted.domains {
        let untyped: Vec<String> = domains
            .iter()
            .filter(|domain| Handle::of(domain) == Handle::Generic)
            .map(|domain| doc_code(domain))
            .collect();
        if !untyped.is_empty() {
            doc.push(format!(
                "The runtime has no handle type for {}: a `GenericEntity` of any domain is taken.",
                untyped.join(", ")
            ));
        }
    }
    let further = match (accepted.by_integration, accepted.by_features) {
        (true, true) => Some("of one integration that support this"),
        (true, false) => Some("of one integration"),
        (false, true) => Some("that support this"),
        (false, false) => None,
    };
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
named after the service and the field.",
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
    separated(docs, modules)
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
    let target = match model.accepted {
        Some(_) => quote! { Some(&self.target) },
        None => quote! { None },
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
                        quote! { service::put(&mut data, #key, #constant); }
                    } else {
                        quote! {
                            if self.#member {
                                service::put(&mut data, #key, #constant);
                            }
                        }
                    }
                }
                _ if field.field.required => {
                    quote! { service::put(&mut data, #key, &self.#member); }
                }
                _ => quote! { service::put_some(&mut data, #key, &self.#member); },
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

    // What it can be aimed at.
    let accepts = model
        .accepted
        .as_ref()
        .map(|accepted| match &accepted.domains {
            None => quote! { impl<E: entity::Entity> service::Accepts<E> for #name {} },
            Some(domains) => {
                let handles: BTreeSet<Handle> =
                    domains.iter().map(|domain| Handle::of(domain)).collect();
                let typed = handles.iter().map(|handle| match handle {
                    Handle::Sensor => {
                        quote! { impl<T> service::Accepts<entity::Sensor<T>> for #name {} }
                    }
                    handle => {
                        let handle = ident(handle.type_name());
                        quote! { impl service::Accepts<entity::#handle> for #name {} }
                    }
                });
                quote! {
                    #(#typed)*
                    impl service::Accepts<entity::EntityId> for #name {}
                }
            }
        });

    let enums = model.enums.iter().enumerate().map(|(index, choice)| {
        let field = model
            .fields
            .iter()
            .find(|field| field.kind == FieldKind::Choice(index))
            .expect("every enum belongs to a field");
        enum_items(domain, model, field, choice)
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
        impl service::FieldValue for #name {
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
            counts.extension_methods += usize::from(model.extends(domain.domain));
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
domain is a method of the handle type of that domain, and of arrays, slices and vectors of
such handles: `light::PORCH.turn_on()` is `services::light::TurnOn::new(light::PORCH)`. The
fields the service requires are the arguments of the method, and the others follow as
methods of what it returns.",
    );
    // By handle type: the trait is named after it.
    let mut traits: BTreeMap<&'static str, TokenStream> = BTreeMap::new();
    let mut any = false;
    for domain in domains {
        let handle = Handle::of(domain.domain);
        let extending: Vec<&ServiceModel<'_>> = domain
            .services
            .iter()
            .filter(|model| model.extends(domain.domain))
            .collect();
        if extending.is_empty() {
            continue;
        }
        any = true;
        let ids: Vec<&str> = extending.iter().map(|model| model.id).collect();
        let methods = names::assign(
            &ids,
            Kind::Function {
                reserved: RESERVED_ON_HANDLES,
            },
        );
        let type_name = handle.type_name();
        let trait_name = ident(&format!("{type_name}Ext"));
        let handle_type = ident(type_name);
        let module = domain.module.ident();
        let enums = quote! { super::services::#module:: };
        let blank = blank_line();
        let methods = extending
            .iter()
            .zip(methods)
            .enumerate()
            .map(|(index, (model, method))| {
                note_renamed(
                    notes,
                    &method,
                    "handles and lists of handles have a method of that name already",
                    format_args!(
                        "the service `{}` as a method",
                        shown(domain.domain, model.id)
                    ),
                    format_args!("`{}` in `prelude::{trait_name}`", method.written()),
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
                quote! {
                    #blank
                    #doc
                    #[must_use]
                    fn #method(self, #(#parameters)*) -> #enums #service {
                        #enums #service::new(self, #(#arguments),*)
                    }
                }
            });
        let doc = outer_doc(&format!(
            "The services of the {} domain as methods of `{type_name}` handles and of lists of \
             them.",
            doc_code(domain.domain)
        ));
        let (generics, kind) = match handle {
            Handle::Sensor => (quote! { <V> }, quote! { entity::Sensor<V> }),
            _ => (TokenStream::new(), quote! { entity::#handle_type }),
        };
        let implement = match handle {
            Handle::Sensor => quote! {
                impl<V, T: service::IntoTarget<Kind = #kind>> #trait_name<V> for T {}
            },
            _ => quote! {
                impl<T: service::IntoTarget<Kind = #kind>> #trait_name for T {}
            },
        };
        traits.insert(
            type_name,
            quote! {
                #doc
                pub trait #trait_name #generics: service::IntoTarget<Kind = #kind> + Sized {
                    #(#methods)*
                }
                #blank
                #implement
            },
        );
    }
    let import = any.then(|| {
        let blank = blank_line();
        quote! {
            #blank
            use #runtime::{entity, service};
        }
    });
    let docs = quote! { #docs #import };
    separated(docs, traits.into_values())
}
