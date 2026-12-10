//! Theme loading (lib/mdless/theme.rb) and theme-key color lookup.

use crate::rb::{self, c};
use crate::{log, ERROR, INFO, WARN};
use serde_yaml::{Mapping, Value};
use std::fs;
use std::path::Path;

/// THEME_DEFAULTS, exactly as Ruby's `YAML.dump` writes it.
pub const DEFAULT_THEME: &str = include_str!("default.theme");

pub fn defaults() -> Value {
    serde_yaml::from_str(DEFAULT_THEME).expect("default theme")
}

pub fn config_dir() -> String {
    format!("{}/.config/mdless", std::env::var("HOME").unwrap_or_default())
}

/// Hash#deep_merge from lib/mdless/hash.rb.
fn deep_merge(a: Value, b: Value) -> Value {
    match (a, b) {
        (Value::Mapping(mut a), Value::Mapping(b)) => {
            // Hash#merge: existing keys keep their position, new keys are appended
            for (k, v2) in b {
                match a.get_mut(&k) {
                    Some(v1) => {
                        let old = std::mem::take(v1);
                        *v1 = match (&old, &v2) {
                            (Value::Mapping(_), Value::Mapping(_)) | (Value::Sequence(_), Value::Sequence(_)) => deep_merge(old, v2),
                            (_, Value::Null) => old,
                            _ => v2,
                        };
                    }
                    None => {
                        a.insert(k, v2);
                    }
                }
            }
            Value::Mapping(a)
        }
        (Value::Sequence(mut a), Value::Sequence(b)) => {
            for v in b {
                if !a.contains(&v) {
                    a.push(v);
                }
            }
            Value::Sequence(a)
        }
        (_, b) => b,
    }
}

/// YAML.dump of a theme hash.
pub fn dump(theme: &Value) -> String {
    let mut out = String::from("---\n");
    emit(theme, 0, &mut out);
    out
}

/// Psych's scalar style: double quotes for strings starting with a non-word
/// character (and no `"`), libyaml's choice (via serde_yaml) otherwise.
pub fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) if s.chars().next().is_some_and(|c| !(c.is_alphanumeric() || c == '_')) && !s.contains('"') && !s.contains('\n') => {
            format!("\"{}\"", s.replace('\\', "\\\\"))
        }
        Value::Null => String::new(),
        _ => serde_yaml::to_string(v).unwrap_or_default().trim_end().to_string(),
    }
}

fn emit(v: &Value, depth: usize, out: &mut String) {
    let ind = "  ".repeat(depth);
    match v {
        Value::Mapping(m) => {
            for (k, val) in m {
                let k = to_s(Some(k));
                match val {
                    Value::Mapping(_) => {
                        out.push_str(&format!("{ind}{k}:\n"));
                        emit(val, depth + 1, out);
                    }
                    Value::Sequence(items) => {
                        out.push_str(&format!("{ind}{k}:\n"));
                        for i in items {
                            out.push_str(&format!("{ind}- {}\n", scalar(i)));
                        }
                    }
                    _ => out.push_str(&format!("{ind}{k}: {}\n", scalar(val)).replace(": \n", ":\n")),
                }
            }
        }
        _ => out.push_str(&format!("{}\n", scalar(v))),
    }
}

fn write_defaults(path: &str) {
    let _ = fs::write(path, DEFAULT_THEME);
}

fn load_theme_file(theme_file: &str) -> Value {
    let merged = fs::read_to_string(theme_file)
        .map_err(|e| e.to_string())
        .and_then(|s| serde_yaml::from_str::<Value>(&s).map_err(|e| e.to_string()))
        .and_then(|v| match v {
            Value::Mapping(_) => Ok(deep_merge(defaults(), v)),
            _ => Err(format!("no implicit conversion of {} into Hash", if v.is_null() { "nil" } else { "String" })),
        });
    match merged {
        Ok(t) => t,
        Err(e) => {
            log(WARN, "Error merging user theme");
            eprintln!("{e}");
            if Path::new(theme_file).file_name().is_some_and(|f| f.to_string_lossy().contains("mdless.theme")) {
                let _ = fs::remove_file(theme_file);
                log(INFO, &format!("Rewriting default theme file to {theme_file}"));
                write_defaults(theme_file);
            }
            defaults()
        }
    }
}

/// Theme#load_theme: resolves ~/.config/mdless/NAME.theme, creating files as needed.
pub fn load_theme(theme: &str) -> Value {
    let dir = config_dir();
    let default_file = format!("{dir}/mdless.theme");
    let mut theme_file = if theme.to_lowercase().contains("default") {
        default_file.clone()
    } else {
        let name = rb::sub_str(re!(r"(\.theme)?$"), rb::strip(theme), ".theme");
        format!("{dir}/{name}")
    };
    if !Path::new(&dir).is_dir() {
        log(INFO, &format!("Creating config directory at {dir}"));
        let _ = fs::create_dir_all(&dir);
    }
    if !Path::new(&theme_file).exists() {
        if Path::new(&default_file).exists() {
            log(INFO, "Specified theme not found, using default");
            theme_file = default_file;
        } else {
            log(INFO, &format!("Writing fresh theme file to {theme_file}"));
            write_defaults(&theme_file);
        }
    }
    load_theme_file(&theme_file)
}

/// Ruby `to_s` of a theme value.
pub fn to_s(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Null) | None => String::new(),
        Some(other) => serde_yaml::to_string(other).unwrap_or_default().trim().to_string(),
    }
}

/// theme[a][b]...
pub fn get<'a>(theme: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(theme, |v, k| v.as_mapping().and_then(|m: &Mapping| m.get(*k)))
}

/// `color(key)` as implemented (identically, bar the log text) in console.rb,
/// converter.rb, string.rb and taskpaper.rb. `tags` are the two log markers.
pub fn color(theme: &Value, key: &str, tags: (&str, &str)) -> String {
    let keys = rb::split(re!(r"[ ,>]"), key);
    let first = keys.first().map(String::as_str).unwrap_or("");
    let mut val = match get(theme, &[first]) {
        Some(v) => v,
        None => {
            if !first.starts_with("text") {
                log(ERROR, &format!("Invalid theme key{}: {key}", tags.0));
            }
            return c(&["reset"]);
        }
    };
    for k in &keys[1..] {
        match val.as_mapping().and_then(|m| m.get(k.as_str())) {
            Some(v) => val = v,
            None => {
                log(ERROR, &format!("Invalid theme key{}: {k}", tags.1));
                return c(&["reset"]);
            }
        }
    }
    match val {
        Value::String(s) => {
            let mut args = vec!["x"];
            args.extend(s.split(' '));
            c(&args)
        }
        _ => c(&["reset"]),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dump_matches_psych() {
        assert_eq!(super::dump(&super::defaults()), super::DEFAULT_THEME);
    }
}
