//! From Home Assistant's ids to Rust names. The same ids always give the same names.
//!
//! The rules, in this order:
//!
//! 1. Letters are made lower case for a module and upper case for a constant. Every character that
//!    is not an ASCII letter, a digit or `_` becomes `_`. What then has no letter or digit left is
//!    called `unnamed`.
//! 2. A leading digit gets an `_` in front, and a name longer than [`MAX_LENGTH`] characters is cut
//!    off there.
//! 3. A constant with a name the generator uses itself in that module (`ALL`) gets a trailing `_`.
//!    A module with the name of a Rust keyword is written as a raw identifier (`r#type`), and with a
//!    trailing `_` for the four keywords that cannot be raw (`self`, `Self`, `super`, `crate`).
//! 4. Names that are the same after that are told apart with `_2`, `_3`, … in the order of their ids.
//!    An id that none of the rules had to change always keeps its plain name, whatever else is in the
//!    module. That does not hold for the ids a rule did change: among those the order of the ids
//!    decides, so a new id can move one of them to the next number (with `_3d` in the module, `3d` is
//!    `_3D_2`). Every such name is reported, so the change shows in the summary and in the diff.

use std::collections::BTreeSet;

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

/// Rules 1 to 3 for one id.
fn candidate(id: &str, kind: Kind) -> Name {
    let mut why = None;
    let mut text: String = id
        .chars()
        .map(|c| match (c, kind) {
            ('a'..='z', Kind::Constant { .. }) => c.to_ascii_uppercase(),
            ('a'..='z' | '0'..='9' | '_', _) => c,
            ('A'..='Z', kind) => {
                why = Some(Why::NotAnIdentifier);
                match kind {
                    Kind::Module => c.to_ascii_lowercase(),
                    Kind::Constant { .. } => c,
                }
            }
            _ => {
                why = Some(Why::NotAnIdentifier);
                '_'
            }
        })
        .collect();
    if !text.bytes().any(|byte| byte.is_ascii_alphanumeric()) {
        why = Some(Why::NotAnIdentifier);
        text = match kind {
            Kind::Module => "unnamed".to_owned(),
            Kind::Constant { .. } => "UNNAMED".to_owned(),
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
    match kind {
        Kind::Module if NEVER_RAW.contains(&text.as_str()) => {
            why = why.or(Some(Why::Keyword));
            text.push('_');
        }
        Kind::Module if KEYWORDS.binary_search(&text.as_str()).is_ok() => {
            why = why.or(Some(Why::RawKeyword));
            raw = true;
        }
        Kind::Constant { reserved } if reserved.contains(&text.as_str()) => {
            why = why.or(Some(Why::Reserved));
            text.push('_');
        }
        _ => {}
    }
    Name { text, raw, why }
}

/// The names of `ids`, which share one module, in the order of `ids`. The ids must be distinct.
///
/// The result does not depend on the order of `ids`.
pub(crate) fn assign(ids: &[&str], kind: Kind) -> Vec<Name> {
    let mut names: Vec<Name> = ids.iter().map(|id| candidate(id, kind)).collect();
    // A raw keyword is still the id, letter for letter: it keeps its name like an unchanged one.
    let keeps_its_name = |name: &Name| matches!(name.why, None | Some(Why::RawKeyword));
    let mut taken: BTreeSet<String> = names
        .iter()
        .filter(|name| keeps_its_name(name))
        .map(|name| name.text.clone())
        .collect();

    let mut changed: Vec<usize> = (0..ids.len())
        .filter(|&index| !keeps_its_name(&names[index]))
        .collect();
    changed.sort_by_key(|&index| ids[index]);
    for index in changed {
        let name = &mut names[index];
        if taken.contains(&name.text) {
            let base = name.text.clone();
            let mut number = 2_u32;
            while taken.contains(&name.text) {
                let suffix = format!("_{number}");
                let kept = base.len().min(MAX_LENGTH - suffix.len());
                name.text = format!("{}{suffix}", &base[..kept]);
                number += 1;
            }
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
    use super::{KEYWORDS, Kind, MAX_LENGTH, Why, assign};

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
