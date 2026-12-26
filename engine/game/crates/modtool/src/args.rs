//! A command's own arguments: plain ones, switches and options with a value, nothing else.

use std::ffi::OsString;

use crate::error::{Error, Result};

/// A command's arguments, parsed by what it takes.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Args {
    /// The plain arguments, in their order.
    pub plain: Vec<String>,
    switches: Vec<&'static str>,
    values: Vec<(&'static str, String)>,
}

impl Args {
    /// `raw` read for `command`, which takes the `switches` (`--check`) and the options with a value (`--out FILE`
    /// or `--out=FILE`) named. Anything else starting with `-` is a usage error, as is an argument that is not
    /// Unicode. `--` ends the options.
    pub fn parse(command: &str, raw: &[OsString], switches: &[&'static str], valued: &[&'static str]) -> Result<Self> {
        let mut out = Self::default();
        let mut rest = raw.iter();
        let mut options = true;
        while let Some(a) = rest.next() {
            let a = a.to_str().ok_or_else(|| {
                Error::Usage(format!("mod {command}: an argument is not valid Unicode: {}", a.display()))
            })?;
            // (a negative number is a plain argument: `stick L -1 0`)
            if !options || !a.starts_with('-') || a == "-" || a.parse::<f64>().is_ok() {
                out.plain.push(a.to_owned());
                continue;
            }
            if a == "--" {
                options = false;
                continue;
            }
            let (name, inline) = match a.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (a, None),
            };
            if let Some(&s) = switches.iter().find(|&&s| s == name) {
                if inline.is_some() {
                    return Err(Error::Usage(format!("mod {command}: {name} takes no value")));
                }
                out.switches.push(s);
            } else if let Some(&v) = valued.iter().find(|&&v| v == name) {
                let value = match inline {
                    Some(v) => v.to_owned(),
                    None => rest
                        .next()
                        .and_then(|v| v.to_str())
                        .ok_or_else(|| Error::Usage(format!("mod {command}: {name} takes a value")))?
                        .to_owned(),
                };
                out.values.push((v, value));
            } else {
                return Err(Error::Usage(format!("mod {command}: unknown option {name}")));
            }
        }
        Ok(out)
    }

    /// Whether the switch was given.
    #[must_use]
    pub fn has(&self, switch: &str) -> bool {
        self.switches.contains(&switch)
    }

    /// The option's value (the last one given).
    #[must_use]
    pub fn value(&self, option: &str) -> Option<&str> {
        self.values.iter().rev().find(|(n, _)| *n == option).map(|(_, v)| v.as_str())
    }

    /// Every value the option was given, in order.
    pub fn values<'s>(&'s self, option: &'s str) -> impl Iterator<Item = &'s str> + 's {
        self.values.iter().filter(move |(n, _)| *n == option).map(|(_, v)| v.as_str())
    }

    /// At most `n` plain arguments, or a usage error naming the first one too many.
    pub fn at_most(&self, command: &str, n: usize) -> Result<&[String]> {
        match self.plain.get(n) {
            Some(extra) => Err(Error::Usage(format!("mod {command}: unexpected argument {extra}"))),
            None => Ok(&self.plain),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn plain_switches_and_values() {
        let a =
            Args::parse("t", &os(&["dir", "--check", "--out", "f", "--out=g", "--", "--x"]), &["--check"], &["--out"])
                .unwrap();
        assert_eq!(a.plain, ["dir", "--x"]);
        assert!(a.has("--check"));
        assert_eq!(a.value("--out"), Some("g"));
        assert_eq!(a.values("--out").collect::<Vec<_>>(), ["f", "g"]);
    }

    #[test]
    fn unknown_and_missing_values_are_usage_errors() {
        assert!(matches!(Args::parse("t", &os(&["--nope"]), &[], &[]), Err(Error::Usage(_))));
        assert!(matches!(Args::parse("t", &os(&["--out"]), &[], &["--out"]), Err(Error::Usage(_))));
        assert!(matches!(Args::parse("t", &os(&["--check=1"]), &["--check"], &[]), Err(Error::Usage(_))));
        let a = Args::parse("t", &os(&["a", "b"]), &[], &[]).unwrap();
        assert!(a.at_most("t", 1).is_err());
        assert_eq!(a.at_most("t", 2).unwrap(), ["a", "b"]);
    }
}
