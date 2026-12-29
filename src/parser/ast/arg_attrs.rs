//! `@arg(...)` options of a command-line struct's fields: the one place their words are spelled.
//!
//! The parser refuses a word that is not here, so the Rust backend writes the options of a parsed program out as they stand
//! and decides nothing by them. Each option is written `name: value` and is the option of the same name of the argument
//! parser the generated program uses (clap 4): one that takes one value. The unit test below calls every one of them.

use crate::fuzzy_matcher::levenshtein_distance;

macro_rules! arg_options {
    ($($variant:ident => $word:literal,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum ArgOption {
            $($variant,)*
        }

        impl ArgOption {
            /// Every option, the common ones first.
            pub const ALL: &'static [ArgOption] = &[$(ArgOption::$variant,)*];

            /// The word written before the `:`.
            pub const fn word(self) -> &'static str {
                match self {
                    $(ArgOption::$variant => $word,)*
                }
            }
        }
    };
}

arg_options! {
    Short => "short",
    Long => "long",
    DefaultValue => "default_value",
    Help => "help",
    // names and texts
    Id => "id",
    LongHelp => "long_help",
    HelpHeading => "help_heading",
    ValueName => "value_name",
    ValueNames => "value_names",
    Alias => "alias",
    Aliases => "aliases",
    ShortAlias => "short_alias",
    ShortAliases => "short_aliases",
    VisibleAlias => "visible_alias",
    VisibleAliases => "visible_aliases",
    VisibleShortAlias => "visible_short_alias",
    VisibleShortAliases => "visible_short_aliases",
    // values
    DefaultValueT => "default_value_t",
    DefaultValuesT => "default_values_t",
    DefaultValueOsT => "default_value_os_t",
    DefaultValuesOsT => "default_values_os_t",
    DefaultValueOs => "default_value_os",
    DefaultValues => "default_values",
    DefaultValuesOs => "default_values_os",
    DefaultValueIfs => "default_value_ifs",
    DefaultValuesIfs => "default_values_ifs",
    DefaultValueIfsOs => "default_value_ifs_os",
    DefaultMissingValue => "default_missing_value",
    DefaultMissingValueOs => "default_missing_value_os",
    DefaultMissingValues => "default_missing_values",
    DefaultMissingValuesOs => "default_missing_values_os",
    Env => "env",
    EnvOs => "env_os",
    ValueParser => "value_parser",
    ValueHint => "value_hint",
    ValueDelimiter => "value_delimiter",
    ValueTerminator => "value_terminator",
    UseValueDelimiter => "use_value_delimiter",
    NumArgs => "num_args",
    NumberOfValues => "number_of_values",
    Skip => "skip",
    // how it is read
    Action => "action",
    Index => "index",
    Last => "last",
    Raw => "raw",
    TrailingVarArg => "trailing_var_arg",
    Global => "global",
    IgnoreCase => "ignore_case",
    AllowHyphenValues => "allow_hyphen_values",
    AllowNegativeNumbers => "allow_negative_numbers",
    RequireEquals => "require_equals",
    // which arguments go together
    Required => "required",
    RequiredUnlessPresent => "required_unless_present",
    RequiredUnlessPresentAll => "required_unless_present_all",
    RequiredUnlessPresentAny => "required_unless_present_any",
    RequiredIfEqAny => "required_if_eq_any",
    RequiredIfEqAll => "required_if_eq_all",
    Requires => "requires",
    RequiresIfs => "requires_ifs",
    RequiresAll => "requires_all",
    Exclusive => "exclusive",
    ConflictsWith => "conflicts_with",
    ConflictsWithAll => "conflicts_with_all",
    OverridesWith => "overrides_with",
    OverridesWithAll => "overrides_with_all",
    Group => "group",
    Groups => "groups",
    // how help shows it
    Hide => "hide",
    HideDefaultValue => "hide_default_value",
    HidePossibleValues => "hide_possible_values",
    HideEnv => "hide_env",
    HideEnvValues => "hide_env_values",
    HideShortHelp => "hide_short_help",
    HideLongHelp => "hide_long_help",
    NextLineHelp => "next_line_help",
    DisplayOrder => "display_order",
}

impl ArgOption {
    /// The error for an option that is not written `name: value`.
    pub fn unnamed() -> String {
        format!(
            "`@arg` options are written `name: value` (known: {})",
            Self::known()
        )
    }

    fn known() -> String {
        let words: Vec<&str> = Self::ALL.iter().map(|o| o.word()).collect();
        words.join(", ")
    }
}

impl std::str::FromStr for ArgOption {
    type Err = String;

    fn from_str(word: &str) -> Result<Self, Self::Err> {
        let named = Self::ALL.iter().find(|o| o.word() == word);
        named.copied().ok_or_else(|| {
            let distance = |o: &&ArgOption| levenshtein_distance(word, o.word());
            let near = Self::ALL.iter().min_by_key(distance);
            let hint = near
                .filter(|o| distance(o) <= 2)
                .map(|o| format!(", did you mean `{}`?", o.word()))
                .unwrap_or_default();
            format!(
                "Unknown `@arg` option `{word}`{hint} (known: {})",
                Self::known()
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::ArgOption as O;
    use clap::builder::ArgPredicate;
    use clap::{Arg, ArgAction, ValueHint};

    /// Each word is a method of clap's `Arg` that takes one value, or an option of its derive macro. The match has no `_`, so
    /// a new option needs its line here, and a misspelled word does not compile (the variant carries the word's name).
    fn call(option: O, a: Arg) -> Option<Arg> {
        Some(match option {
            O::Short => a.short('x'),
            O::Long => a.long("x"),
            O::DefaultValue => a.default_value("x"),
            O::Help => a.help("x"),
            O::Id => a.id("x"),
            O::LongHelp => a.long_help("x"),
            O::HelpHeading => a.help_heading("x"),
            O::ValueName => a.value_name("x"),
            O::ValueNames => a.value_names(["x"]),
            O::Alias => a.alias("x"),
            O::Aliases => a.aliases(["x"]),
            O::ShortAlias => a.short_alias('x'),
            O::ShortAliases => a.short_aliases(['x']),
            O::VisibleAlias => a.visible_alias("x"),
            O::VisibleAliases => a.visible_aliases(["x"]),
            O::VisibleShortAlias => a.visible_short_alias('x'),
            O::VisibleShortAliases => a.visible_short_aliases(['x']),
            O::DefaultValueOs => a.default_value_os("x"),
            O::DefaultValues => a.default_values(["x"]),
            O::DefaultValuesOs => a.default_values_os(["x"]),
            O::DefaultValueIfs => a.default_value_ifs([("y", ArgPredicate::IsPresent, "x")]),
            O::DefaultValuesIfs => a.default_values_ifs([("y", ArgPredicate::IsPresent, ["x"])]),
            O::DefaultValueIfsOs => a.default_value_ifs_os([("y", ArgPredicate::IsPresent, "x")]),
            O::DefaultMissingValue => a.default_missing_value("x"),
            O::DefaultMissingValueOs => a.default_missing_value_os("x"),
            O::DefaultMissingValues => a.default_missing_values(["x"]),
            O::DefaultMissingValuesOs => a.default_missing_values_os(["x"]),
            O::Env => a.env("x"),
            O::EnvOs => a.env_os("x"),
            O::ValueParser => a.value_parser(["x"]),
            O::ValueHint => a.value_hint(ValueHint::AnyPath),
            O::ValueDelimiter => a.value_delimiter(','),
            O::ValueTerminator => a.value_terminator(";"),
            O::UseValueDelimiter => a.use_value_delimiter(true),
            O::NumArgs => a.num_args(1),
            O::NumberOfValues => a.number_of_values(1),
            O::Action => a.action(ArgAction::Set),
            O::Index => a.index(1),
            O::Last => a.last(true),
            O::Raw => a.raw(true),
            O::TrailingVarArg => a.trailing_var_arg(true),
            O::Global => a.global(true),
            O::IgnoreCase => a.ignore_case(true),
            O::AllowHyphenValues => a.allow_hyphen_values(true),
            O::AllowNegativeNumbers => a.allow_negative_numbers(true),
            O::RequireEquals => a.require_equals(true),
            O::Required => a.required(true),
            O::RequiredUnlessPresent => a.required_unless_present("y"),
            O::RequiredUnlessPresentAll => a.required_unless_present_all(["y"]),
            O::RequiredUnlessPresentAny => a.required_unless_present_any(["y"]),
            O::RequiredIfEqAny => a.required_if_eq_any([("y", "x")]),
            O::RequiredIfEqAll => a.required_if_eq_all([("y", "x")]),
            O::Requires => a.requires("y"),
            O::RequiresIfs => a.requires_ifs([("x", "y")]),
            O::RequiresAll => a.requires_all(["y"]),
            O::Exclusive => a.exclusive(true),
            O::ConflictsWith => a.conflicts_with("y"),
            O::ConflictsWithAll => a.conflicts_with_all(["y"]),
            O::OverridesWith => a.overrides_with("y"),
            O::OverridesWithAll => a.overrides_with_all(["y"]),
            O::Group => a.group("y"),
            O::Groups => a.groups(["y"]),
            O::Hide => a.hide(true),
            O::HideDefaultValue => a.hide_default_value(true),
            O::HidePossibleValues => a.hide_possible_values(true),
            O::HideEnv => a.hide_env(true),
            O::HideEnvValues => a.hide_env_values(true),
            O::HideShortHelp => a.hide_short_help(true),
            O::HideLongHelp => a.hide_long_help(true),
            O::NextLineHelp => a.next_line_help(true),
            O::DisplayOrder => a.display_order(1),
            // options of the derive macro only
            O::DefaultValueT
            | O::DefaultValuesT
            | O::DefaultValueOsT
            | O::DefaultValuesOsT
            | O::Skip => return None,
        })
    }

    #[test]
    fn every_option_takes_one_value_in_clap() {
        let derive_only: Vec<&str> = O::ALL
            .iter()
            .filter(|o| call(**o, Arg::new("a")).is_none())
            .map(|o| o.word())
            .collect();
        let expected = [
            "default_value_t",
            "default_values_t",
            "default_value_os_t",
            "default_values_os_t",
            "skip",
        ];
        assert_eq!(derive_only, expected);
    }

    #[test]
    fn each_word_is_the_snake_case_name_of_its_variant_and_reads_back() {
        for option in O::ALL {
            let camel: String = option
                .word()
                .split('_')
                .map(|part| part[..1].to_uppercase() + &part[1..])
                .collect();
            assert_eq!(format!("{option:?}"), camel);
            assert_eq!(option.word().parse(), Ok(*option));
        }
    }

    #[test]
    fn an_unknown_word_is_refused_with_the_known_ones() {
        let unknown = "shrot".parse::<O>().unwrap_err();
        assert!(unknown.starts_with("Unknown `@arg` option `shrot`, did you mean `short`? (known: short, long, default_value, help, id"), "{unknown}");
        assert!(unknown.ends_with("display_order)"), "{unknown}");
        let far = "colour".parse::<O>().unwrap_err();
        assert!(
            far.starts_with("Unknown `@arg` option `colour` (known: short,"),
            "{far}"
        );
        let unnamed = O::unnamed();
        assert!(
            unnamed.starts_with("`@arg` options are written `name: value` (known: short,"),
            "{unnamed}"
        );
    }
}
