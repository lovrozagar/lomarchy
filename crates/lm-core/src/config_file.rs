//! Reading and editing `lomarchy.jsonc` without losing comments or formatting.
//!
//! Keys are dotted: `save.schedule`, `files.track.0`, `scenes.work.script`. A
//! part with a dot in it is quoted: `hosts."pc.example.com".files`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use jsonc_parser::{
    CollectOptions, ParseOptions,
    ast::Value as Ast,
    common::Ranged,
    cst::{CstInputValue, CstNode, CstObject, CstRootNode},
};
use serde_json::Value;
use serde_path_to_error::Segment;

use crate::{
    config::{Config, invalid},
    failure::Failure,
    fsx,
};

pub const NAME: &str = "lomarchy.jsonc";

/// JSON with comments and trailing commas, and nothing else that would confuse
/// an editor or another reader.
const SYNTAX: ParseOptions = ParseOptions {
    allow_comments: true,
    allow_trailing_commas: true,
    allow_loose_object_property_names: false,
    allow_missing_commas: false,
    allow_single_quoted_strings: false,
    allow_hexadecimal_numbers: false,
    allow_unary_plus_numbers: false,
    allow_bare_decimal_point_numbers: false,
    allow_non_finite_numbers: false,
    allow_extended_string_escapes: false,
};

/// One part of a key, quoted if it has to be.
pub fn part(name: &str) -> String {
    if name.is_empty() || name.contains(['.', '"']) {
        format!("\"{}\"", name.replace('"', "\"\""))
    } else {
        name.to_owned()
    }
}

/// The parts of a dotted key. Inside quotes, `""` is one quote.
fn parts(key: &str) -> Result<Vec<String>> {
    let wrong = || Failure::usage(format!("`{key}` is not a valid key"));
    let mut parts = vec![];
    let mut rest = key;
    loop {
        let mut part = String::new();
        if let Some(mut quoted) = rest.strip_prefix('"') {
            loop {
                let end = quoted.find('"').ok_or_else(wrong)?;
                part += &quoted[..end];
                quoted = &quoted[end + 1..];
                let Some(more) = quoted.strip_prefix('"') else { break };
                part.push('"');
                quoted = more;
            }
            rest = quoted;
        } else {
            let end = rest.find('.').unwrap_or(rest.len());
            part += &rest[..end];
            rest = &rest[end..];
            if part.is_empty() {
                return Err(wrong());
            }
        }
        parts.push(part);
        match rest.strip_prefix('.') {
            Some(more) => rest = more,
            None if rest.is_empty() => return Ok(parts),
            None => return Err(wrong()),
        }
    }
}

/// The text of a config, with edits that keep everything around them.
/// Every edit is validated; an invalid one leaves the text unchanged.
#[derive(Clone, Debug)]
pub struct ConfigFile {
    pub path: PathBuf,
    text: String,
}

impl ConfigFile {
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        Ok(Self { path: path.to_owned(), text })
    }

    pub fn from_text(path: &Path, text: impl Into<String>) -> Self {
        Self { path: path.to_owned(), text: text.into() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn config(&self) -> Result<Config> {
        parse(&self.text, NAME)
    }

    /// Writes the file in one step.
    pub fn write(&self) -> Result<()> {
        fsx::write_atomic(&self.path, self.text.as_bytes(), None)
    }

    /// The value at `key`, with defaults filled in. An unknown key is an error.
    pub fn get(&self, key: &str) -> Result<Value> {
        let value = serde_json::to_value(self.config()?)?;
        if key.is_empty() {
            return Ok(value);
        }
        lookup(&value, &parts(key)?)
            .cloned()
            .ok_or_else(|| Failure::usage(format!("`{key}` is not set and is not a known property")))
    }

    /// Sets `key`, creating the objects on the way.
    pub fn set(&mut self, key: &str, value: &Value) -> Result<()> {
        self.edit(|root| {
            let (parent, last) = parent(root, key)?;
            if let Ok(index) = last.parse::<usize>()
                && let Some(array) = parent.as_array()
            {
                let element = array.elements().into_iter().nth(index);
                let element = element.with_context(|| format!("`{key}` does not exist"))?;
                replace(element, input(value));
                return Ok(());
            }
            let object = parent.as_object().with_context(|| format!("`{key}` is not a property"))?;
            match object.get(&last) {
                Some(property) => property.set_value(input(value)),
                None => {
                    object.append(&last, input(value));
                }
            }
            Ok(())
        })
    }

    /// Adds `value` to the array at `key`, creating it if needed. Returns false
    /// if it was already there.
    pub fn push(&mut self, key: &str, value: &Value) -> Result<bool> {
        if self.written(key)?.and_then(|v| v.as_array().cloned()).is_some_and(|a| a.contains(value)) {
            return Ok(false);
        }
        self.edit(|root| {
            let (parent, last) = parent(root, key)?;
            let object = parent.as_object().with_context(|| format!("`{key}` is not a list"))?;
            let array =
                object.array_value_or_create(&last).with_context(|| format!("`{key}` is not a list"))?;
            if array.elements().is_empty() {
                array.ensure_multiline();
            }
            array.append(input(value));
            Ok(())
        })?;
        Ok(true)
    }

    /// Removes `value` from the array at `key`. Returns false if it was not there.
    pub fn pull(&mut self, key: &str, value: &Value) -> Result<bool> {
        let Some(index) = self
            .written(key)?
            .and_then(|v| v.as_array().and_then(|a| a.iter().position(|item| item == value)))
        else {
            return Ok(false);
        };
        self.remove(&format!("{key}.{index}"))
    }

    /// Removes a property or an array element. Returns false if it was not there.
    pub fn remove(&mut self, key: &str) -> Result<bool> {
        if self.written(key)?.is_none() {
            return Ok(false);
        }
        self.edit(|root| {
            let (parent, last) = parent(root, key)?;
            if let Some(object) = parent.as_object() {
                if let Some(property) = object.get(&last) {
                    property.remove();
                }
            } else if let Some(array) = parent.as_array() {
                let index: usize = last.parse()?;
                if let Some(element) = array.elements().into_iter().nth(index) {
                    element.remove();
                }
            }
            Ok(())
        })?;
        Ok(true)
    }

    /// The value written in the file at `key`, without defaults.
    pub fn written(&self, key: &str) -> Result<Option<Value>> {
        let value = value(&self.text, NAME)?;
        Ok(lookup(&value, &parts(key)?).cloned())
    }

    fn edit(&mut self, change: impl FnOnce(&CstRootNode) -> Result<()>) -> Result<()> {
        let root = CstRootNode::parse(&self.text, &SYNTAX)
            .map_err(|error| Failure::usage(format!("{NAME}: {error}")))?;
        change(&root).map_err(|error| Failure::usage(format!("{error:#}")))?;
        let text = root.to_string();
        parse(&text, NAME)?;
        self.text = text;
        Ok(())
    }
}

fn replace(element: CstNode, value: CstInputValue) {
    match element {
        CstNode::Container(node) => {
            use jsonc_parser::cst::CstContainerNode as C;
            match node {
                C::Object(node) => drop(node.replace_with(value)),
                C::Array(node) => drop(node.replace_with(value)),
                _ => {}
            }
        }
        CstNode::Leaf(node) => {
            use jsonc_parser::cst::CstLeafNode as L;
            match node {
                L::StringLit(node) => drop(node.replace_with(value)),
                L::NumberLit(node) => drop(node.replace_with(value)),
                L::BooleanLit(node) => drop(node.replace_with(value)),
                L::NullKeyword(node) => drop(node.replace_with(value)),
                L::WordLit(node) => drop(node.replace_with(value)),
                _ => {}
            }
        }
    }
}

/// The container holding the last part of `key`, and that part.
fn parent(root: &CstRootNode, key: &str) -> Result<(CstNode, String)> {
    let parts = parts(key)?;
    let (last, way) = parts.split_last().context("empty key")?;
    let object: CstObject = root.object_value_or_set();
    let mut node: CstNode = object.into();
    for part in way {
        node = if let Some(array) = node.as_array() {
            let index: usize = part
                .parse()
                .map_err(|_| Failure::usage(format!("`{part}` in `{key}` is not a number")))?;
            array
                .elements()
                .into_iter()
                .nth(index)
                .ok_or_else(|| Failure::usage(format!("`{key}` does not exist")))?
        } else if let Some(object) = node.as_object() {
            match object.get(part) {
                Some(property) => property.value().with_context(|| format!("`{part}` has no value"))?,
                None => object
                    .object_value_or_create(part)
                    .with_context(|| format!("`{part}` is not an object"))?
                    .into(),
            }
        } else {
            return Err(Failure::usage(format!("`{key}` goes through a value that is not an object")));
        };
    }
    Ok((node, last.clone()))
}

fn input(value: &Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(flag) => CstInputValue::Bool(*flag),
        Value::Number(number) => CstInputValue::Number(number.to_string()),
        Value::String(text) => CstInputValue::String(text.clone()),
        Value::Array(items) => CstInputValue::Array(items.iter().map(input).collect()),
        Value::Object(map) => {
            CstInputValue::Object(map.iter().map(|(key, item)| (key.clone(), input(item))).collect())
        }
    }
}

fn lookup<'a>(value: &'a Value, parts: &[String]) -> Option<&'a Value> {
    parts.iter().try_fold(value, |at, part| match at {
        Value::Object(map) => map.get(part),
        Value::Array(items) => items.get(part.parse::<usize>().ok()?),
        _ => None,
    })
}

fn line(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset.min(text.len())].iter().filter(|byte| **byte == b'\n').count() + 1
}

fn value(text: &str, name: &str) -> Result<Value> {
    let parsed =
        jsonc_parser::parse_to_ast(text, &CollectOptions::default(), &SYNTAX).map_err(|error| {
            invalid(name, &[(line(text, error.range().start), error.kind().to_string())])
        })?;
    let ast = parsed.value.ok_or_else(|| invalid(name, &[(1, "the file is empty".into())]))?;
    Ok(Value::from(ast))
}

/// Parses and validates, naming the line of each problem.
pub fn parse(text: &str, name: &str) -> Result<Config> {
    let value = value(text, name)?;
    let parsed = jsonc_parser::parse_to_ast(text, &CollectOptions::default(), &SYNTAX)
        .expect("parsed just above");
    let ast = parsed.value.expect("not empty, checked above");
    let locate = |key: &str| line(text, offset(&ast, key));

    if let Some((offset, key)) = duplicate(&ast) {
        return Err(invalid(name, &[(line(text, offset), format!("`{key}` is written twice"))]));
    }
    let config: Config = serde_path_to_error::deserialize(value).map_err(|error| {
        let mut path: Vec<_> = error
            .path()
            .iter()
            .filter_map(|segment| match segment {
                Segment::Seq { index } => Some(index.to_string()),
                Segment::Map { key } => Some(part(key)),
                Segment::Enum { variant } => Some(part(variant)),
                Segment::Unknown => None,
            })
            .collect();
        let message = error.inner().to_string();
        // An unknown property is reported at its parent, so point at the property.
        let unknown = message
            .strip_prefix("unknown field `")
            .and_then(|rest| rest.split_once('`'))
            .map(|(field, _)| part(field));
        if let Some(field) = unknown
            && path.last() != Some(&field)
        {
            path.push(field);
        }
        let key = path.join(".");
        let message = if key.is_empty() { message } else { format!("{key}: {message}") };
        invalid(name, &[(locate(&key), message)])
    })?;
    let problems: Vec<_> = config
        .problems()
        .into_iter()
        .map(|problem| (locate(&problem.key), format!("{}: {}", problem.key, problem.message)))
        .collect();
    if problems.is_empty() { Ok(config) } else { Err(invalid(name, &problems)) }
}

/// Where `key` starts, or its nearest existing parent.
fn offset(ast: &Ast, key: &str) -> usize {
    let mut at = ast;
    let mut start = ast.range().start;
    for part in parts(key).unwrap_or_default() {
        match at {
            Ast::Object(object) => {
                let Some(property) =
                    object.properties.iter().find(|property| property.name.as_str() == part.as_str())
                else {
                    break;
                };
                start = property.range().start;
                at = &property.value;
            }
            Ast::Array(array) => {
                let Some(element) = part.parse::<usize>().ok().and_then(|i| array.elements.get(i))
                else {
                    break;
                };
                start = element.range().start;
                at = element;
            }
            _ => break,
        }
    }
    start
}

fn duplicate(ast: &Ast) -> Option<(usize, String)> {
    match ast {
        Ast::Object(object) => object.properties.iter().enumerate().find_map(|(index, property)| {
            let name = property.name.as_str();
            if object.properties[..index].iter().any(|other| other.name.as_str() == name) {
                return Some((property.range().start, name.to_owned()));
            }
            duplicate(&property.value)
        }),
        Ast::Array(array) => array.elements.iter().find_map(duplicate),
        _ => None,
    }
}
