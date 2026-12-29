//! Turns locales/*.json into checked Rust. A missing key, an unknown key or a
//! placeholder that differs between languages stops the build.
use serde::de::{Deserialize, Deserializer, Error as _, MapAccess, Visitor};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fmt::{self, Write as _},
    fs,
    path::Path,
};

/// Same order as `i18n::Lang`.
const LANGS: [&str; 5] = ["zh-TW", "zh-CN", "en", "ja", "ko"];
/// The language new messages are written in.
const SOURCE: usize = 0;
/// `t(key, agent)` on the web page prefers `<agent>_<key>`.
const AGENTS: [&str; 11] = [
    "all",
    "antigravity",
    "copilot",
    "codex",
    "claude",
    "cursor",
    "grok",
    "pi",
    "omp",
    "muse",
    "mcode",
];

fn main() {
    println!("cargo::rerun-if-changed=locales");
    embed_assets();
    let mut problems = Vec::new();
    let tables: Vec<Table> = LANGS
        .iter()
        .map(|lang| {
            let file = format!("locales/{lang}.json");
            let text = fs::read_to_string(&file).unwrap_or_else(|e| panic!("{file}: {e}"));
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("{file}: {e}"))
        })
        .collect();
    let rust = generate(&tables, &mut problems);
    if !problems.is_empty() {
        for problem in &problems {
            println!("cargo::error={problem}");
        }
        return;
    }
    let out = Path::new(&env::var_os("OUT_DIR").unwrap()).join("messages.rs");
    fs::write(out, rust).unwrap();
}

/// Fonts, icons and logos, compiled into the program.
fn embed_assets() {
    println!("cargo::rerun-if-changed=assets");
    let root = env::var("CARGO_MANIFEST_DIR").unwrap();
    let mut out = String::from("&[\n");
    for folder in ["fonts", "icons", "logos"] {
        let mut names: Vec<String> = fs::read_dir(format!("assets/{folder}"))
            .unwrap_or_else(|e| panic!("assets/{folder}: {e}"))
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort();
        for name in names {
            let _ = writeln!(
                out,
                "    ({:?}, include_bytes!({:?})),",
                format!("{folder}/{name}"),
                format!("{root}/assets/{folder}/{name}")
            );
        }
    }
    out.push(']');
    let file = Path::new(&env::var_os("OUT_DIR").unwrap()).join("assets.rs");
    fs::write(file, out).unwrap();
}

struct Table(BTreeMap<String, String>);

/// serde_json keeps the last of two equal keys; an edit that adds one must fail.
impl<'de> Deserialize<'de> for Table {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Rows;
        impl<'de> Visitor<'de> for Rows {
            type Value = Table;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object of messages")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Table, A::Error> {
                let mut rows = BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, String>()? {
                    if rows.insert(key.clone(), value).is_some() {
                        return Err(A::Error::custom(format!("duplicate key {key}")));
                    }
                }
                Ok(Table(rows))
            }
        }
        d.deserialize_map(Rows)
    }
}

enum Part<'a> {
    Text(&'a str),
    Arg(&'a str),
    Plural(&'a str, &'a str, &'a str),
}

fn parse(text: &str) -> Result<Vec<Part<'_>>, String> {
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        parts.push(Part::Text(&rest[..open]));
        let close = rest[open..].find('}').ok_or("`{` without `}`")? + open;
        let inner: Vec<&str> = rest[open + 1..close].split('|').collect();
        let name = inner[0];
        let valid = name.starts_with(|c: char| c.is_ascii_lowercase())
            && name.chars().all(|c| c.is_ascii_alphanumeric());
        if !valid {
            return Err(format!("bad placeholder {{{}}}", &rest[open + 1..close]));
        }
        parts.push(match inner[..] {
            [name] => Part::Arg(name),
            [name, one, other] => Part::Plural(name, one, other),
            _ => return Err(format!("`{name}` needs exactly two forms")),
        });
        rest = &rest[close + 1..];
    }
    if rest.contains('}') {
        return Err("`}` without `{`".into());
    }
    parts.push(Part::Text(rest));
    Ok(parts)
}

fn generate(tables: &[Table], problems: &mut Vec<String>) -> String {
    let all: BTreeSet<&str> = tables
        .iter()
        .flat_map(|t| t.0.keys())
        .map(String::as_str)
        .collect();
    let mut plain = Vec::new();
    let mut functions = String::new();
    for key in all {
        let mut forms = Vec::new();
        for (lang, table) in LANGS.iter().zip(tables) {
            match table.0.get(key).map(|text| (text, parse(text))) {
                None => problems.push(format!("{lang}: `{key}` is missing")),
                Some((_, Err(e))) => problems.push(format!("{lang}: `{key}`: {e}")),
                Some((text, _)) if text.trim().is_empty() => {
                    problems.push(format!("{lang}: `{key}` is empty"))
                }
                Some((text, _)) if text.contains("</") || text.contains("/>") => {
                    problems.push(format!("{lang}: `{key}` contains HTML"))
                }
                Some((text, Ok(parts))) => forms.push((*lang, text, parts)),
            }
        }
        if forms.len() < LANGS.len() {
            continue;
        }
        let args = |parts: &[Part]| -> BTreeSet<String> {
            parts
                .iter()
                .filter_map(|part| match part {
                    Part::Text(_) => None,
                    Part::Arg(name) | Part::Plural(name, ..) => Some(name.to_string()),
                })
                .collect()
        };
        let expected = args(&forms[SOURCE].2);
        for (lang, _, parts) in &forms {
            let found = args(parts);
            if found != expected {
                problems.push(format!(
                    "{lang}: `{key}` has {found:?}, {} has {expected:?}",
                    LANGS[SOURCE]
                ));
            }
        }
        if expected.is_empty() {
            plain.push((key, forms));
        } else {
            function(&mut functions, key, &expected, &forms);
        }
    }

    let index: BTreeMap<&str, usize> = plain
        .iter()
        .enumerate()
        .map(|(ix, (key, _))| (*key, ix))
        .collect();
    let mut out = String::from("/// Messages without values.\npub mod k {\n    use super::Key;\n");
    for (key, ix) in &index {
        let _ = writeln!(
            out,
            "    pub const {}: Key = Key({ix});",
            key.to_uppercase()
        );
    }
    let _ = writeln!(
        out,
        "}}\n\nstatic TABLE: [[&str; {}]; {}] = [",
        LANGS.len(),
        plain.len()
    );
    for (_, forms) in &plain {
        let row: Vec<&String> = forms.iter().map(|(_, text, _)| *text).collect();
        let _ = writeln!(out, "    {row:?},");
    }
    out.push_str(
        "];\n\nfn agent_key(agent: &str, key: Key) -> Key {\n    match (agent, key.0) {\n",
    );
    for agent in AGENTS {
        for (key, ix) in &index {
            if let Some(own) = index.get(format!("{agent}_{key}").as_str()) {
                let _ = writeln!(out, "        ({agent:?}, {ix}) => Key({own}),");
            }
        }
    }
    out.push_str("        _ => key,\n    }\n}\n\n/// Messages with values.\npub mod m {\n    use super::{Lang, number, pick};\n    use std::fmt::Display;\n");
    out.push_str(&functions);
    out.push_str("}\n");
    out
}

fn function(
    out: &mut String,
    key: &str,
    args: &BTreeSet<String>,
    forms: &[(&str, &String, Vec<Part>)],
) {
    let counted: BTreeSet<&str> = forms
        .iter()
        .flat_map(|(.., parts)| parts)
        .filter_map(|part| match part {
            Part::Plural(name, ..) => Some(*name),
            _ => None,
        })
        .collect();
    let rust = |name: &str| {
        if name == "in" || name == "type" {
            format!("r#{name}")
        } else {
            name.to_string()
        }
    };
    let _ = write!(out, "    pub fn {key}(lang: Lang");
    for arg in args {
        let kind = if counted.contains(arg.as_str()) {
            "u64"
        } else {
            "impl Display"
        };
        let _ = write!(out, ", {}: {kind}", snake(&rust(arg)));
    }
    out.push_str(") -> String {\n        match lang {\n");
    for ((_, _, parts), variant) in forms.iter().zip(["ZhTw", "ZhCn", "En", "Ja", "Ko"]) {
        let (mut text, mut values) = (String::new(), String::new());
        for part in parts {
            match part {
                Part::Text(literal) => text.push_str(literal),
                Part::Arg(name) => {
                    text.push_str("{}");
                    let name_rs = snake(&rust(name));
                    if counted.contains(name) {
                        let _ = write!(values, ", number({name_rs})");
                    } else {
                        let _ = write!(values, ", {name_rs}");
                    }
                }
                Part::Plural(name, one, other) => {
                    text.push_str("{}");
                    let _ = write!(values, ", pick({}, {one:?}, {other:?})", snake(name));
                }
            }
        }
        let _ = writeln!(
            out,
            "            Lang::{variant} => format!({text:?}{values}),"
        );
    }
    out.push_str("        }\n    }\n");
}

fn snake(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}
