//! Name-based registries and `key=value` parameters, shared by every pluggable component
//! (algorithms, migration strategies, metrics). Adding a component never touches this file.

use std::collections::HashMap;
use std::str::FromStr;

/// Anything selectable by name on the command line.
pub trait Named {
    fn name(&self) -> &'static str;
    fn about(&self) -> &'static str;
}

/// Finds `name` (case-insensitive) in a registry.
pub fn lookup<T: Named + ?Sized>(items: &'static [&'static T], name: &str, kind: &str) -> Result<&'static T, String> {
    items
        .iter()
        .copied()
        .find(|i| i.name().eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("unknown {kind} '{name}', available: {}", names(items)))
}

pub fn names<T: Named + ?Sized>(items: &[&T]) -> String {
    items.iter().map(|i| i.name()).collect::<Vec<_>>().join(", ")
}

/// Declaration of one tunable parameter; the default lives only here.
pub struct ParamSpec {
    pub key: &'static str,
    pub default: &'static str,
    pub help: &'static str,
}

/// Parameter values: the spec's defaults overridden by `key=value` pairs from the CLI.
pub struct Params {
    values: HashMap<&'static str, String>,
}

impl Params {
    pub fn new(spec: &'static [ParamSpec], raw: &[String]) -> Result<Self, String> {
        let mut values: HashMap<_, _> = spec.iter().map(|s| (s.key, s.default.to_string())).collect();
        for kv in raw {
            let (k, v) = kv.split_once('=').ok_or_else(|| format!("parameter '{kv}' is not key=value"))?;
            let s = spec.iter().find(|s| s.key == k.trim()).ok_or_else(|| {
                let keys: Vec<_> = spec.iter().map(|s| s.key).collect();
                format!("unknown parameter '{}', expected one of: {}", k.trim(), keys.join(", "))
            })?;
            values.insert(s.key, v.trim().to_string());
        }
        Ok(Params { values })
    }

    pub fn get<T: FromStr>(&self, key: &str) -> Result<T, String> {
        let v = self.str(key)?;
        v.parse().map_err(|_| format!("invalid value '{v}' for parameter '{key}'"))
    }

    pub fn str(&self, key: &str) -> Result<&str, String> {
        self.values.get(key).map(String::as_str).ok_or_else(|| format!("parameter '{key}' is not declared"))
    }
}
