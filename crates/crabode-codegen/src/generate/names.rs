//! From Home Assistant's ids to Rust names. The same ids always give the same names.
//!
//! The rules, in this order:
//!
//! 1. Letters are made lower case for a module or a function and upper case for a constant. Every
//!    character that is not an ASCII letter, a digit or `_` becomes `_`. A type or a variant is
//!    written in upper camel case instead: the id is split at every character that is not a letter
//!    or a digit, each part gets a capital first letter, and a part that is all capitals keeps only
//!    the first one (`turn_on` is `TurnOn`, `HEAT_COOL` is `HeatCool`). What then has no letter or
//!    digit left is called `unnamed`.
//! 2. A leading digit gets an `_` in front, and a name longer than [`MAX_LENGTH`] characters is cut
//!    off there.
//! 3. A name the generator uses itself in the same place (`ALL` next to entity constants, `new` among
//!    the methods of a service) gets a trailing `_`. A module or a function with the name of a Rust
//!    keyword is written as a raw identifier (`r#type`), and with a trailing `_` for the four
//!    keywords that cannot be raw (`self`, `Self`, `super`, `crate`).
//! 4. Names that are the same after that are told apart with `_2`, `_3`, … in the order of their ids
//!    (a type gets the bare number, `TurnOn2`, which is still camel case to the compiler).
//!    An id that none of the rules had to change always keeps its plain name, whatever else is in the
//!    module. That does not hold for the ids a rule did change: among those the order of the ids
//!    decides, so a new id can move one of them to the next number (with `_3d` in the module, `3d` is
//!    `_3D_2`). Every such name is reported, so the change shows in the summary and in the diff.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Ident, Span};

/// Every word Rust reserves in some edition, the ones reserved for later included. Sorted.
const KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl",
    "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// The keywords that cannot be written as raw identifiers. (`Self` is the fourth: it is never asked
/// for here, because module names are lower case.)
const NEVER_RAW: &[&str] = &["crate", "self", "super"];

/// The longest name the generator writes. Ids are far shorter in practice; a module is a folder in the
/// output of `cargo doc`, where a very long name is more than a path can hold on some systems.
pub(crate) const MAX_LENGTH: usize = 80;

/// What kind of name is wanted.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Kind {
    /// A module: `snake_case`.
    Module,
    /// A constant: `SCREAMING_SNAKE`, and not one of the names the generator puts in the same module
    /// itself.
    Constant {
        /// Those names.
        reserved: &'static [&'static str],
    },
    /// A function, a field or a parameter: `snake_case` like a module, and not one of the names
    /// that mean something else in the same place.
    Function {
        /// Those names.
        reserved: &'static [&'static str],
    },
    /// A type or a variant: `UpperCamelCase`, and not one of the names the generated code uses
    /// itself next to it.
    Type {
        /// Those names.
        reserved: &'static [&'static str],
    },
}

/// Why a name is not simply the id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    /// The id has characters that a Rust name cannot have, or none that it can.
    NotAnIdentifier,
    /// The id starts with a digit.
    LeadingDigit,
    /// The id is longer than [`MAX_LENGTH`].
    TooLong,
    /// The name is one the generator uses itself.
    Reserved,
    /// The name is a Rust keyword and is written as a raw identifier.
    RawKeyword,
    /// The name is a Rust keyword that cannot be a raw identifier.
    Keyword,
    /// Another id in the same module got the same name.
    Collision,
}

/// The Rust name of one id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Name {
    /// The name, without `r#`.
    pub(crate) text: String,
    /// Whether it must be written as a raw identifier.
    pub(crate) raw: bool,
    /// Set when the name is not simply the id in the right case.
    pub(crate) why: Option<Why>,
}

impl Name {
    /// The name as it is written in Rust: `porch`, `r#type`.
    pub(crate) fn written(&self) -> String {
        if self.raw {
            format!("r#{}", self.text)
        } else {
            self.text.clone()
        }
    }

    /// The identifier, for `quote`.
    pub(crate) fn ident(&self) -> Ident {
        if self.raw {
            Ident::new_raw(&self.text, Span::call_site())
        } else {
            Ident::new(&self.text, Span::call_site())
        }
    }
}

/// An id in upper camel case, and whether it had a character that an id should not have.
fn camel(id: &str) -> (String, bool) {
    let mut odd = false;
    let mut text = String::new();
    for part in id.split(|c: char| {
        odd |= !matches!(c, 'a'..='z' | '0'..='9' | '_');
        !c.is_ascii_alphanumeric()
    }) {
        // `HEAT` is `Heat`; `darkBlue` keeps its inner capital.
        let shouting = part.len() > 1 && !part.bytes().any(|byte| byte.is_ascii_lowercase());
        for (index, c) in part.chars().enumerate() {
            text.push(match index {
                0 => c.to_ascii_uppercase(),
                _ if shouting => c.to_ascii_lowercase(),
                _ => c,
            });
        }
    }
    (text, odd)
}

/// Rules 1 to 3 for one id.
pub(crate) fn candidate(id: &str, kind: Kind) -> Name {
    let mut why = None;
    let mut text: String = match kind {
        Kind::Type { .. } => {
            let (text, odd) = camel(id);
            if odd {
                why = Some(Why::NotAnIdentifier);
            }
            text
        }
        _ => id
            .chars()
            .map(|c| match (c, kind) {
                ('a'..='z', Kind::Constant { .. }) => c.to_ascii_uppercase(),
                ('a'..='z' | '0'..='9' | '_', _) => c,
                ('A'..='Z', kind) => {
                    why = Some(Why::NotAnIdentifier);
                    match kind {
                        Kind::Constant { .. } => c,
                        _ => c.to_ascii_lowercase(),
                    }
                }
                _ => {
                    why = Some(Why::NotAnIdentifier);
                    '_'
                }
            })
            .collect(),
    };
    if !text.bytes().any(|byte| byte.is_ascii_alphanumeric()) {
        why = Some(Why::NotAnIdentifier);
        text = match kind {
            Kind::Module | Kind::Function { .. } => "unnamed".to_owned(),
            Kind::Constant { .. } => "UNNAMED".to_owned(),
            Kind::Type { .. } => "Unnamed".to_owned(),
        };
    }
    if text.starts_with(|c: char| c.is_ascii_digit()) {
        why = why.or(Some(Why::LeadingDigit));
        text.insert(0, '_');
    }
    if text.len() > MAX_LENGTH {
        // Only ASCII is left by now, so every position is the start of a character.
        why = Some(Why::TooLong);
        text.truncate(MAX_LENGTH);
    }
    let mut raw = false;
    let snake = matches!(kind, Kind::Module | Kind::Function { .. });
    let reserved = match kind {
        Kind::Module => &[][..],
        Kind::Constant { reserved } | Kind::Function { reserved } | Kind::Type { reserved } => {
            reserved
        }
    };
    if (snake && NEVER_RAW.contains(&text.as_str()))
        || (matches!(kind, Kind::Type { .. }) && text == "Self")
    {
        why = why.or(Some(Why::Keyword));
        text.push('_');
    } else if snake && KEYWORDS.binary_search(&text.as_str()).is_ok() {
        why = why.or(Some(Why::RawKeyword));
        raw = true;
    } else if reserved.contains(&text.as_str()) {
        why = why.or(Some(Why::Reserved));
        text.push('_');
    }
    Name { text, raw, why }
}

/// The names of `ids`, which share one module, in the order of `ids`. The ids must be distinct.
///
/// The result does not depend on the order of `ids`.
pub(crate) fn assign(ids: &[&str], kind: Kind) -> Vec<Name> {
    let names = ids.iter().map(|id| candidate(id, kind)).collect();
    settle(ids, names, kind, &mut BTreeSet::new())
}

/// Rule 4: tells apart the names that are the same, or that are in `taken` already, and adds every
/// name to `taken`. `keys` decide the order among the names a rule changed, and among unchanged
/// names that are the same: two ids can be one camel case name (`mode2` and `mode_2`), and then an
/// id of plain words (`turn_on`) comes before one that is not (`turn__on`).
pub(crate) fn settle(
    keys: &[&str],
    mut names: Vec<Name>,
    kind: Kind,
    taken: &mut BTreeSet<String>,
) -> Vec<Name> {
    // A raw keyword is still the id, letter for letter: it keeps its name like an unchanged one.
    let keeps_its_name = |name: &Name| matches!(name.why, None | Some(Why::RawKeyword));
    // Words of letters with single underscores between them: the ids that camel case keeps apart.
    let plain = |key: &str| {
        key.split('_')
            .all(|word| word.starts_with(|c: char| c.is_ascii_lowercase()))
    };
    let mut order: Vec<usize> = (0..names.len()).collect();
    order.sort_by_key(|&index| {
        let keeps = keeps_its_name(&names[index]);
        (!keeps, keeps && !plain(keys[index]), keys[index])
    });
    // The next number to try for a name: the ones before it are taken, and `taken` only grows.
    let mut next_number: BTreeMap<String, u32> = BTreeMap::new();
    for index in order {
        let name = &mut names[index];
        if taken.contains(&name.text) {
            // `TurnOn_2` and `Self_2` would not be camel case to the compiler; `Mode2_2` is.
            let is_type = matches!(kind, Kind::Type { .. });
            let base = if is_type {
                name.text.trim_end_matches('_').to_owned()
            } else {
                name.text.clone()
            };
            let bare = is_type && !base.ends_with(|c: char| c.is_ascii_digit());
            let mut number = next_number.get(&base).copied().unwrap_or(2);
            while taken.contains(&name.text) {
                let suffix = if bare {
                    number.to_string()
                } else {
                    format!("_{number}")
                };
                let kept = base.len().min(MAX_LENGTH - suffix.len());
                name.text = format!("{}{suffix}", &base[..kept]);
                number += 1;
            }
            next_number.insert(base, number);
            name.why = Some(Why::Collision);
            // With a number at its end it is no keyword any more.
            name.raw = false;
        }
        taken.insert(name.text.clone());
    }
    names
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{KEYWORDS, Kind, MAX_LENGTH, Why, assign, candidate, settle};

    const CONSTANT: Kind = Kind::Constant { reserved: &["ALL"] };

    fn written(ids: &[&str], kind: Kind) -> Vec<String> {
        let names = assign(ids, kind);
        for name in &names {
            // Every name is one that `proc_macro2` accepts; it panics otherwise.
            let _ = name.ident();
        }
        names.iter().map(super::Name::written).collect()
    }

    #[test]
    fn the_keyword_list_is_sorted_for_the_binary_search() {
        assert!(KEYWORDS.is_sorted());
    }

    #[test]
    fn a_constant_is_the_id_in_upper_case() {
        let names = assign(&["porch", "studio_co2", "cellar__humidity"], CONSTANT);
        assert_eq!(
            names.iter().map(|name| &name.text).collect::<Vec<_>>(),
            ["PORCH", "STUDIO_CO2", "CELLAR__HUMIDITY"]
        );
        assert!(names.iter().all(|name| name.why.is_none() && !name.raw));
    }

    #[test]
    fn a_leading_digit_gets_an_underscore() {
        let names = assign(&["3d_printer_power", "1"], CONSTANT);
        assert_eq!(names[0].text, "_3D_PRINTER_POWER");
        assert_eq!(names[0].why, Some(Why::LeadingDigit));
        assert_eq!(names[1].text, "_1");
        assert_eq!(
            written(&["3d_print_room"], Kind::Module),
            ["_3d_print_room"]
        );
    }

    #[test]
    fn a_name_the_generator_uses_itself_gets_a_trailing_underscore() {
        let names = assign(&["all", "area", "name"], CONSTANT);
        assert_eq!(names[0].text, "ALL_");
        assert_eq!(names[0].why, Some(Why::Reserved));
        // Not reserved where the generator does not put them.
        assert_eq!((names[1].text.as_str(), names[1].why), ("AREA", None));
        assert_eq!((names[2].text.as_str(), names[2].why), ("NAME", None));

        let reserved = Kind::Constant {
            reserved: &["ALL", "AREA", "NAME"],
        };
        assert_eq!(
            written(&["all", "area", "name", "names"], reserved),
            ["ALL_", "AREA_", "NAME_", "NAMES"]
        );
    }

    #[test]
    fn a_keyword_module_is_a_raw_identifier_or_gets_an_underscore() {
        assert_eq!(
            written(
                &[
                    "type", "box", "gen", "loop", "self", "super", "crate", "Self", "union",
                    "porch"
                ],
                Kind::Module
            ),
            [
                // `Self` sorts before `self`, so it is the one that gets the plain `self_`.
                "r#type", "r#box", "r#gen", "r#loop", "self__2", "super_", "crate_", "self_",
                "union", "porch"
            ]
        );
        let names = assign(&["type", "self"], Kind::Module);
        assert_eq!(names[0].why, Some(Why::RawKeyword));
        assert_eq!(names[1].why, Some(Why::Keyword));
        // Constants are upper case and so never keywords.
        assert_eq!(written(&["type", "self"], CONSTANT), ["TYPE", "SELF"]);
    }

    #[test]
    fn an_id_that_is_not_an_identifier_is_sanitised() {
        assert_eq!(
            written(
                &["sun room", "Wine-Cellar", "køkken", "", "_", "--", "9½"],
                Kind::Module
            ),
            [
                "sun_room",
                "wine_cellar",
                "k_kken",
                "unnamed",
                "unnamed_3",
                "unnamed_2",
                "_9_"
            ]
        );
        assert_eq!(
            written(&["sun room", "Upstairs", "", "2nd floor"], CONSTANT),
            ["SUN_ROOM", "UPSTAIRS", "UNNAMED", "_2ND_FLOOR"]
        );
        assert_eq!(
            assign(&["Upstairs"], CONSTANT)[0].why,
            Some(Why::NotAnIdentifier)
        );
    }

    #[test]
    fn collisions_get_a_number_and_an_unchanged_id_keeps_its_name() {
        // `_3d` is already a name; `3d` would get the same one.
        let names = assign(&["3d", "_3d"], CONSTANT);
        assert_eq!(
            (names[0].text.as_str(), names[0].why),
            ("_3D_2", Some(Why::Collision))
        );
        assert_eq!((names[1].text.as_str(), names[1].why), ("_3D", None));

        // `all_` keeps its name, `all` moves on; and the number skips names that are taken.
        assert_eq!(
            written(&["all", "all_", "all__2"], CONSTANT),
            ["ALL__3", "ALL_", "ALL__2"]
        );

        // Among changed ids, the order of the ids decides.
        assert_eq!(
            written(
                &["sun room", "sun-room", "sun_room", "Sun_Room"],
                Kind::Module
            ),
            ["sun_room_3", "sun_room_4", "sun_room", "sun_room_2"]
        );
    }

    #[test]
    fn the_order_of_the_ids_does_not_change_the_names() {
        let ids = [
            "sun room", "sun-room", "sun_room", "Sun_Room", "3d", "_3d", "self",
        ];
        let forward = written(&ids, Kind::Module);
        let mut reversed_ids = ids;
        reversed_ids.reverse();
        let mut backward = written(&reversed_ids, Kind::Module);
        backward.reverse();
        assert_eq!(forward, backward);
    }

    #[test]
    fn thousands_of_names_that_are_the_same_are_told_apart_in_linear_time() {
        // Every id is cut to the same 80 characters. Trying the numbers from 2 on for each of them
        // takes time in proportion to the square of how many there are.
        let ids: Vec<String> = (0..6_000)
            .map(|n| format!("{}_{n}", "a".repeat(90)))
            .collect();
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let start = std::time::Instant::now();
        let names = assign(&refs, CONSTANT);
        assert!(start.elapsed().as_secs() < 3, "{:?}", start.elapsed());

        let texts: BTreeSet<&str> = names.iter().map(|name| name.text.as_str()).collect();
        assert_eq!(texts.len(), 6_000);
        let first = names.iter().map(|name| name.text.clone()).min().unwrap();
        assert_eq!(first.len(), MAX_LENGTH);
        assert!(texts.contains(format!("{}_6000", &first[..MAX_LENGTH - 5]).as_str()));
    }

    #[test]
    fn a_keyword_that_gets_a_number_is_no_raw_identifier_any_more() {
        // `type` is the id letter for letter and keeps the raw name; `Type` and `TYPE` move on.
        assert_eq!(
            written(&["type", "Type", "TYPE"], Kind::Module),
            ["r#type", "type_3", "type_2"]
        );
        let names = assign(&["type", "Type"], Kind::Module);
        assert_eq!((names[1].raw, names[1].why), (false, Some(Why::Collision)));
        // Without the plain one, the changed id is the raw keyword.
        assert_eq!(written(&["Type"], Kind::Module), ["r#type"]);
    }

    const FUNCTION: Kind = Kind::Function {
        reserved: &["new", "data"],
    };
    const TYPE: Kind = Kind::Type {
        reserved: &["Option", "String"],
    };

    #[test]
    fn a_function_is_a_module_name_that_avoids_the_reserved_ones() {
        assert_eq!(
            written(
                &[
                    "transition",
                    "type",
                    "self",
                    "new",
                    "data",
                    "data_",
                    "Brightness",
                    "3d",
                    "rgb-color"
                ],
                FUNCTION
            ),
            [
                "transition",
                "r#type",
                "self_",
                "new_",
                "data__2",
                "data_",
                "brightness",
                "_3d",
                "rgb_color"
            ]
        );
        let names = assign(&["new", "type", "self"], FUNCTION);
        assert_eq!(names[0].why, Some(Why::Reserved));
        assert_eq!(names[1].why, Some(Why::RawKeyword));
        assert_eq!(names[2].why, Some(Why::Keyword));
    }

    #[test]
    fn a_type_is_the_id_in_upper_camel_case() {
        let names = assign(
            &["turn_on", "set_hvac_mode", "get_2fa", "reload", "x"],
            TYPE,
        );
        assert_eq!(
            names.iter().map(|name| &name.text).collect::<Vec<_>>(),
            ["TurnOn", "SetHvacMode", "Get2fa", "Reload", "X"]
        );
        assert!(names.iter().all(|name| name.why.is_none() && !name.raw));

        assert_eq!(
            written(
                &[
                    "HEAT_COOL",
                    "darkBlue",
                    "fan only",
                    "2.5",
                    "",
                    "--",
                    "self",
                    "option",
                    "string",
                    "køkken",
                    "AB",
                    "A"
                ],
                TYPE
            ),
            [
                "HeatCool", "DarkBlue", "FanOnly", "_25", "Unnamed", "Unnamed2", "Self_",
                "Option_", "String_", "KKken", "Ab", "A"
            ]
        );
        let names = assign(&["Self", "option", "Auto"], TYPE);
        assert_eq!(names[0].why, Some(Why::NotAnIdentifier));
        assert_eq!(names[1].why, Some(Why::Reserved));
        assert_eq!(names[2].why, Some(Why::NotAnIdentifier));
        assert_eq!(assign(&["self"], TYPE)[0].why, Some(Why::Keyword));
    }

    #[test]
    fn types_that_are_the_same_get_a_number_that_stays_camel_case() {
        // Two unchanged ids can be one name: the order of the ids decides, and the number is
        // bare unless the name ends in a digit.
        assert_eq!(
            written(&["turn_on", "turn__on", "turnon", "TURN_ON"], TYPE),
            ["TurnOn", "TurnOn2", "Turnon", "TurnOn3"]
        );
        assert_eq!(
            written(&["mode_2", "mode2", "mode_2_2"], TYPE),
            ["Mode2_2", "Mode2", "Mode22"]
        );
        assert_eq!(
            written(&["auto", "Auto", "AUTO"], TYPE),
            ["Auto", "Auto3", "Auto2"]
        );
        let names = assign(&["mode_2", "mode2"], TYPE);
        assert_eq!(names[0].why, Some(Why::Collision));
        assert_eq!(names[1].why, None);
    }

    #[test]
    fn names_that_are_taken_already_are_avoided() {
        let mut taken: BTreeSet<String> = ["TurnOnFlash".to_owned()].into();
        let ids = ["turn_on_flash", "toggle"];
        let names: Vec<_> = ids.iter().map(|id| candidate(id, TYPE)).collect();
        let names = settle(&ids, names, TYPE, &mut taken);
        assert_eq!(names[0].text, "TurnOnFlash2");
        assert_eq!(names[0].why, Some(Why::Collision));
        assert_eq!(names[1].text, "Toggle");
        assert!(taken.contains("Toggle") && taken.contains("TurnOnFlash2"));
    }

    #[test]
    fn a_very_long_id_is_cut_off() {
        let long = "a".repeat(300);
        let longer = format!("{long}b");
        let exact = "c".repeat(MAX_LENGTH);
        let names = assign(&[&long, &longer, &exact], Kind::Module);
        assert_eq!(names[0].text, "a".repeat(MAX_LENGTH));
        assert_eq!(names[0].why, Some(Why::TooLong));
        // The second one that is cut to the same name gets a number, and stays within the length.
        assert_eq!(names[1].text, format!("{}_2", "a".repeat(MAX_LENGTH - 2)));
        assert_eq!(names[1].why, Some(Why::Collision));
        assert_eq!(
            (names[2].text.as_str(), names[2].why),
            (exact.as_str(), None)
        );

        let names = assign(&[&long, &format!("9{long}")], CONSTANT);
        assert_eq!(names[0].text, "A".repeat(MAX_LENGTH));
        assert_eq!(names[1].text, format!("_9{}", "A".repeat(MAX_LENGTH - 2)));
        assert!(names.iter().all(|name| name.text.len() == MAX_LENGTH));
    }
}
