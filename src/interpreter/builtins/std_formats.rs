//! The words of the outside formats that the std modules read: duration units, HTTP methods, transfer codings and the names
//! of the configuration formats.
//!
//! Each format is an enum whose variants declare its words. A word is looked up once, where the text comes in ([`word`]),
//! and everything after that decides by the variant. `RUST_LOG` is read by `env_filter`, the crate that defines its words.
//! This file knows nothing about a program: it reads words, it decides nothing.

use clap::ValueEnum;
use log::LevelFilter;

/// The variant that declares `text`, written exactly so.
pub(crate) fn word<T: ValueEnum>(text: &str) -> Option<T> {
    let ignore_case = false;
    T::from_str(text, ignore_case).ok()
}

/// The first word that a variant declares: its name in the format.
pub(crate) fn spelling<T: ValueEnum>(v: &T) -> String {
    v.to_possible_value()
        .map_or_else(String::new, |p| p.get_name().to_string())
}

/// The unit after a number in `1h30m`, in any case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(super) enum DurationUnit {
    #[value(name = "ms")]
    Millisecond,
    #[value(name = "s")]
    Second,
    #[value(name = "m")]
    Minute,
    #[value(name = "h")]
    Hour,
    #[value(name = "d")]
    Day,
}

impl DurationUnit {
    pub(super) fn read(text: &str) -> Option<DurationUnit> {
        word(&text.to_ascii_lowercase())
    }

    pub(super) fn millis(self) -> i64 {
        match self {
            DurationUnit::Millisecond => 1,
            DurationUnit::Second => 1000,
            DurationUnit::Minute => 60_000,
            DurationUnit::Hour => 3_600_000,
            DurationUnit::Day => 86_400_000,
        }
    }
}

/// `HttpMethod` of `std/http.wj`, in the order of that declaration. Any other method is an extension method, which has no
/// variant there either. A test holds both lists to each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(super) enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
    Patch,
    Head,
    Options,
}

impl HttpMethod {
    /// The method `text` names, in any case.
    pub(super) fn read(text: &str) -> Option<HttpMethod> {
        HttpMethod::value_variants()
            .iter()
            .copied()
            .find(|m| m.name().eq_ignore_ascii_case(text))
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Delete => "DELETE",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Head => "HEAD",
            HttpMethod::Options => "OPTIONS",
        }
    }

    pub(super) fn index(self) -> u32 {
        self as u32
    }
}

/// `LogLevel` of `std/log.wj`, in the order of that declaration. A test holds both lists to each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(super) enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    /// The variant a program's `LogLevel` value stands for, by its place in the declaration.
    pub(super) fn at(index: u32) -> Option<LogLevel> {
        LogLevel::value_variants().get(index as usize).copied()
    }

    pub(super) fn filter(self) -> LevelFilter {
        match self {
            LogLevel::Trace => LevelFilter::Trace,
            LogLevel::Debug => LevelFilter::Debug,
            LogLevel::Info => LevelFilter::Info,
            LogLevel::Warn => LevelFilter::Warn,
            LogLevel::Error => LevelFilter::Error,
        }
    }
}

/// A coding of the `Transfer-Encoding` header (RFC 9112, section 7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lower")]
pub(super) enum TransferCoding {
    Chunked,
    #[value(alias = "x-compress")]
    Compress,
    Deflate,
    #[value(alias = "x-gzip")]
    Gzip,
}

impl TransferCoding {
    /// The coding applied last, which says how the body ends.
    pub(super) fn last_of(header: &str) -> Option<TransferCoding> {
        let last = header.rsplit(',').next()?;
        word(&last.trim().to_ascii_lowercase())
    }
}

/// A text format of `std::config`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lower")]
pub(super) enum ConfigFormat {
    Toml,
    #[value(alias = "yml")]
    Yaml,
}

impl ConfigFormat {
    pub(super) fn read(text: &str) -> Result<ConfigFormat, String> {
        let name = text.trim().to_ascii_lowercase();
        word(&name).ok_or_else(|| format!("unknown config format: {name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interpreter::loader::parse_source;
    use crate::parser::Item;

    /// The variants that `source` declares for `name`, in order.
    fn declared(name: &str, source: &str, file: &str) -> Vec<String> {
        let program = parse_source(source, file).unwrap();
        program
            .items
            .iter()
            .find_map(|item| match item {
                Item::Enum { decl, .. } if decl.name == name => {
                    Some(decl.variants.iter().map(|v| v.name.clone()).collect())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{name}` in {file}"))
    }

    #[test]
    fn http_methods_are_the_variants_of_std_http_in_order() {
        let source = include_str!("../../../std/http.wj");
        let declared = declared("HttpMethod", source, "std/http.wj");
        let here: Vec<&str> = HttpMethod::value_variants()
            .iter()
            .map(|m| m.name())
            .collect();
        assert_eq!(here, declared);
        for (i, m) in HttpMethod::value_variants().iter().enumerate() {
            assert_eq!(m.index() as usize, i);
            assert_eq!(HttpMethod::read(&m.name().to_lowercase()), Some(*m));
        }
    }

    #[test]
    fn log_levels_are_the_variants_of_std_log_in_order() {
        let source = include_str!("../../../std/log.wj");
        let declared = declared("LogLevel", source, "std/log.wj");
        let here: Vec<String> = LogLevel::value_variants()
            .iter()
            .map(|l| format!("{l:?}"))
            .collect();
        assert_eq!(here, declared);
        for (i, name) in declared.iter().enumerate() {
            let level = LogLevel::at(i as u32).unwrap();
            assert_eq!(level.filter(), name.parse::<LevelFilter>().unwrap());
        }
        assert_eq!(LogLevel::at(declared.len() as u32), None);
    }

    #[test]
    fn a_word_that_no_format_declares_is_none() {
        assert_eq!(DurationUnit::read("min"), None);
        assert_eq!(DurationUnit::read("MS"), Some(DurationUnit::Millisecond));
        assert_eq!(HttpMethod::read("PROPFIND"), None);
        assert_eq!(
            ConfigFormat::read(" YML"),
            Ok(ConfigFormat::Yaml),
            "trimmed, any case"
        );
        assert_eq!(
            ConfigFormat::read(" INI "),
            Err("unknown config format: ini".to_string())
        );
    }

    /// RFC 9112, section 6.3: the body is chunked when `chunked` is the last coding, whatever came before.
    #[test]
    fn the_last_transfer_coding_decides() {
        assert_eq!(
            TransferCoding::last_of("gzip, Chunked"),
            Some(TransferCoding::Chunked)
        );
        assert_eq!(
            TransferCoding::last_of("chunked, gzip"),
            Some(TransferCoding::Gzip)
        );
        assert_eq!(TransferCoding::last_of("unchunked"), None);
    }
}
