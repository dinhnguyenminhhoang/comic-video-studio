//! Helps models that ignore the API's JSON schema: shows them the expected answer as text, and
//! repairs answers that hold the right facts in the wrong wrapper.
use serde_json::{Map, Value, json};

/// Text added to the system prompt. Many OpenAI-compatible proxies accept a JSON schema and then
/// drop it, so without this the model would never learn the name of the outer key.
pub fn instructions(schema: &Value) -> String {
    format!(
        "## Required JSON Shape\n\
         Return ONLY ONE JSON object matching the exact shape below. The first character must be {{ and the last character must be }}.\n\
         {}\n\
         - Keep all key names exact. Do not omit top-level keys or add extra keys.\n\
         - [ ... ] is an array and may hold multiple items of the same shape. Every {{ ... }} element must be a keyed object, never a bare value array.\n\
         - Text inside < > describes the value to fill in—do not copy the placeholder literally. `|` means choose exactly one value.\n\
         - Inside strings, escape double quotes as \\\" and newlines as \\n.\n\
         - No Markdown, no ``` fences, and no explanations.",
        skeleton(schema, "")
    )
}

/// Asks for the whole answer again. The parser's own message is deliberately left out: wording
/// such as "map, expected a sequence" makes models turn every object into an array.
pub fn correction(schema: Option<&Value>, problem: &str) -> String {
    let shape = schema.map_or_else(
        || "Return valid JSON only, with no explanations.".to_string(),
        instructions,
    );
    format!(
        "The previous answer could not be used: {problem}\n\
         Return the ENTIRE answer again, keeping the valid content and fixing the JSON shape.\n\n{shape}"
    )
}

/// What is wrong with an answer, in words a model can act on.
pub fn describe_problem(value: &Value, schema: Option<&Value>, error: &str) -> String {
    let names = schema.map(property_names).unwrap_or_default();
    let missing: Vec<&str> = names
        .iter()
        .filter(|name| is_required(schema, name) && value.get(name.as_str()).is_none())
        .map(String::as_str)
        .collect();
    if !names.is_empty() && !value.is_object() {
        format!("top-level value must be an object with keys: {}.", names.join(", "))
    } else if !missing.is_empty() {
        format!("missing top-level keys: {}.", missing.join(", "))
    } else if let Some(field) = error
        .strip_prefix("missing field `")
        .and_then(|rest| rest.split('`').next())
    {
        format!("an item is missing or has an empty key `{field}`.")
    } else {
        "a field has the wrong data type or invalid item shape.".to_string()
    }
}

/// Whether an array stands where the schema wants an object, at any depth. Serde would read
/// its values as the object's fields by position, so the answer must be refused first.
pub fn has_array_for_object(value: &Value, schema: &Value) -> bool {
    match value {
        Value::Array(rows) => {
            schema["type"] == "object"
                || rows
                    .iter()
                    .any(|row| has_array_for_object(row, &schema["items"]))
        }
        Value::Object(map) => map
            .iter()
            .any(|(name, entry)| has_array_for_object(entry, &schema["properties"][name.as_str()])),
        _ => false,
    }
}

/// Rearranges an answer into the schema's shape without changing or inventing any content.
/// Anything that cannot be mapped with certainty is returned as it is, to be rejected later.
pub fn fit_to_schema(value: Value, schema: &Value) -> Value {
    let names = property_names(schema);
    if names.is_empty() {
        return value;
    }
    let mut value = fit_top_level(value, schema, &names);
    if let Some(map) = value.as_object_mut() {
        for name in &names {
            let property = &schema["properties"][name.as_str()];
            if property["type"] == "array"
                && property["items"]["type"] == "object"
                && let Some(entry) = map.get_mut(name.as_str())
                && let Value::Object(rows) = entry
            {
                let rows = std::mem::take(rows);
                *entry = match rows_from(rows, &property["items"]) {
                    Ok(rows) => Value::Array(rows),
                    Err(original) => Value::Object(original),
                };
            }
        }
    }
    normalize_enums(&mut value, schema);
    value
}

fn fit_top_level(value: Value, schema: &Value, names: &[String]) -> Value {
    let has_known_key = |value: &Value| names.iter().any(|name| value.get(name.as_str()).is_some());
    match value {
        // `[{"panels": [...]}]`: the whole answer inside an array.
        Value::Array(mut rows) if rows.len() == 1 && has_known_key(&rows[0]) => rows.remove(0),
        // `[{...}, {...}]`: the list without its key.
        Value::Array(rows) => match only_list(schema) {
            Some((name, _)) if !rows.is_empty() && rows.iter().all(Value::is_object) => {
                json!({ name: rows })
            }
            _ => Value::Array(rows),
        },
        Value::Object(map) if names.iter().any(|name| map.contains_key(name.as_str())) => {
            Value::Object(map)
        }
        Value::Object(map) => {
            let map = match only_list(schema) {
                // One bare entry, or entries keyed by their ID.
                Some((name, item)) => match rows_from(map, item) {
                    Ok(rows) => return json!({ name: rows }),
                    Err(map) => map,
                },
                None => map,
            };
            // `{"result": ...}` or `{"items": [...]}`: one extra wrapper.
            if map.len() == 1
                && let Some(inner) = map.values().next()
                && (inner.is_object() || inner.is_array())
            {
                let fitted = fit_top_level(inner.clone(), schema, names);
                if has_known_key(&fitted) {
                    return fitted;
                }
            }
            Value::Object(map)
        }
        other => other,
    }
}

/// Reads an object as list entries: a single entry, or entries keyed by their ID. Gives the
/// object back when it is neither.
fn rows_from(map: Map<String, Value>, item: &Value) -> Result<Vec<Value>, Map<String, Value>> {
    let required = required_names(item);
    let id_key = required.iter().find(|name| name.ends_with("_id")).copied();
    let is_entry = match id_key {
        Some(id) => map.contains_key(id),
        None => !required.is_empty() && required.iter().all(|name| map.contains_key(*name)),
    };
    if is_entry {
        return Ok(vec![Value::Object(map)]);
    }
    let Some(id_key) = id_key else {
        return Err(map);
    };
    let keyed = !map.is_empty()
        && map.values().all(|row| {
            row.as_object()
                .is_some_and(|row| required.iter().any(|name| row.contains_key(*name)))
        });
    if !keyed {
        return Err(map);
    }
    Ok(map
        .into_iter()
        .map(|(id, mut row)| {
            if let Some(fields) = row.as_object_mut() {
                fields.entry(id_key).or_insert(Value::String(id));
            }
            row
        })
        .collect())
}

/// `"Dialogue "` is accepted for `"dialogue"`.
fn normalize_enums(value: &mut Value, schema: &Value) {
    match value {
        Value::String(text) => {
            let known = schema["enum"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .find(|known| known.eq_ignore_ascii_case(text.trim()));
            if let Some(known) = known {
                *text = known.to_string();
            }
        }
        Value::Array(rows) => {
            for row in rows {
                normalize_enums(row, &schema["items"]);
            }
        }
        Value::Object(map) => {
            for (name, entry) in map.iter_mut() {
                normalize_enums(entry, &schema["properties"][name.as_str()]);
            }
        }
        _ => {}
    }
}

fn property_names(schema: &Value) -> Vec<String> {
    let Some(properties) = schema["properties"].as_object() else {
        return Vec::new();
    };
    // Required keys first, in the order the schema lists them.
    let mut names: Vec<String> = required_names(schema)
        .into_iter()
        .filter(|name| properties.contains_key(*name))
        .map(String::from)
        .collect();
    for name in properties.keys() {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
}

fn required_names(schema: &Value) -> Vec<&str> {
    schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn is_required(schema: Option<&Value>, name: &str) -> bool {
    schema.is_some_and(|schema| required_names(schema).contains(&name))
}

/// The list that makes up the whole answer. An answer with other keys has no such list, because
/// wrapping it would silently drop them.
fn only_list(schema: &Value) -> Option<(&str, &Value)> {
    let properties = schema["properties"].as_object()?;
    let (name, property) = properties.iter().next()?;
    (properties.len() == 1 && property["type"] == "array" && property["items"]["type"] == "object")
        .then(|| (name.as_str(), &property["items"]))
}

/// An example answer built from the schema, so the two can never disagree.
fn skeleton(schema: &Value, name: &str) -> String {
    if let Some(values) = schema["enum"].as_array() {
        let values: Vec<&str> = values.iter().filter_map(Value::as_str).collect();
        return format!("\"<{}>\"", values.join(" | "));
    }
    let allows = |kind: &str| match &schema["type"] {
        Value::String(only) => only == kind,
        Value::Array(kinds) => kinds.iter().any(|k| k == kind),
        _ => false,
    };
    if allows("object") {
        let fields: Vec<String> = property_names(schema)
            .iter()
            .map(|field| {
                let value = skeleton(&schema["properties"][field.as_str()], field);
                format!("\"{field}\": {value}")
            })
            .collect();
        format!("{{{}}}", fields.join(", "))
    } else if allows("array") {
        format!("[{}]", skeleton(&schema["items"], name))
    } else if allows("boolean") {
        "true | false".into()
    } else if allows("integer") || allows("number") {
        "0".into()
    } else if allows("null") {
        format!("\"<{name}>\" | null")
    } else {
        format!("\"<{name}>\"")
    }
}
