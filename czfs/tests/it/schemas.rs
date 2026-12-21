//! The letter's storage schemas (`../../schemas/`) against the recorded
//! fixtures of `czfs` and the copied valid/invalid examples.

use std::collections::BTreeSet;

use czfs::{Declaration, LayoutDecl};
use serde::de::DeserializeOwned;
use serde_json::Value;

fn validator(name: &str) -> jsonschema::Validator {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../schemas")
        .join(format!("{name}.schema.json"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{} readable: {e}", path.display()));
    let schema: Value = serde_json::from_str(&text).expect("schema parses");
    jsonschema::validator_for(&schema).expect("schema compiles")
}

fn from_include(text: &str) -> Value {
    serde_json::from_str(text).expect("fixture parses")
}

#[test]
fn dataset_declaration_fixture_fits() {
    let v = validator("dataset-declaration");
    let fixture = from_include(include_str!("../../fixtures/declaration.json"));
    assert!(v.is_valid(&fixture), "declaration fixture refused");
    let valid = from_include(include_str!(
        "../../../examples/dataset-declaration.valid.json"
    ));
    assert!(v.is_valid(&valid), "valid example refused");
    let invalid = from_include(include_str!(
        "../../../examples/dataset-declaration.invalid.json"
    ));
    assert!(!v.is_valid(&invalid), "invalid example accepted");
}

#[test]
fn partition_layout_fixture_fits() {
    let v = validator("partition-layout");
    let fixture = from_include(include_str!("../../fixtures/layout.json"));
    assert!(v.is_valid(&fixture), "layout fixture refused");
    let valid = from_include(include_str!(
        "../../../examples/partition-layout.valid.json"
    ));
    assert!(v.is_valid(&valid), "valid example refused");
    let invalid = from_include(include_str!(
        "../../../examples/partition-layout.invalid.json"
    ));
    assert!(!v.is_valid(&invalid), "invalid example accepted");
}

/// The place in the schema of every property that may be left out.
fn optional_places(schema: &Value, place: &str, places: &mut BTreeSet<String>) {
    let required = schema["required"].as_array();
    for (key, property) in schema["properties"].as_object().into_iter().flatten() {
        let here = format!("{place}/{key}");
        if !required.is_some_and(|all| all.iter().any(|name| name == key)) {
            places.insert(here.clone());
        }
        optional_places(property, &here, places);
    }
    for inner in ["additionalProperties", "items"] {
        if schema[inner].is_object() {
            optional_places(&schema[inner], &format!("{place}/*"), places);
        }
    }
}

/// Every property the value has: its place in the schema, its object and its key.
fn used_keys(
    schema: &Value,
    value: &Value,
    place: &str,
    pointer: &str,
    used: &mut Vec<(String, String, String)>,
) {
    for (key, inner) in value.as_object().into_iter().flatten() {
        let escaped = key.replace('~', "~0").replace('/', "~1");
        let below = format!("{pointer}/{escaped}");
        match schema["properties"].get(key) {
            Some(property) => {
                let here = format!("{place}/{key}");
                used.push((here.clone(), pointer.to_string(), key.clone()));
                used_keys(property, inner, &here, &below, used);
            }
            None => {
                let here = format!("{place}/*");
                used_keys(&schema["additionalProperties"], inner, &here, &below, used);
            }
        }
    }
    for (at, inner) in value.as_array().into_iter().flatten().enumerate() {
        let below = format!("{pointer}/{at}");
        used_keys(&schema["items"], inner, &format!("{place}/*"), &below, used);
    }
}

/// The valid example uses every optional key of its schema, and the type that czfs reads the
/// document into comes out differently without it: a key that the schema and the code spell
/// differently, or an example that only repeats a default, fails here.
fn every_optional_key_has_an_effect<T: DeserializeOwned + std::fmt::Debug>(name: &str) {
    let text = |path: String| {
        let full = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
        std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{}: {e}", full.display()))
    };
    let schema = from_include(&text(format!("../schemas/{name}.schema.json")));
    let example = from_include(&text(format!("../examples/{name}.valid.json")));
    let read = |value: Value| format!("{:?}", serde_json::from_value::<T>(value));

    let mut without_effect = BTreeSet::new();
    optional_places(&schema, "", &mut without_effect);
    let mut used = Vec::new();
    used_keys(&schema, &example, "", "", &mut used);
    let whole = read(example.clone());
    for (place, pointer, key) in used {
        let mut without = example.clone();
        let object = without.pointer_mut(&pointer).and_then(Value::as_object_mut);
        object.expect("the object of a key").remove(&key);
        if read(without) != whole {
            without_effect.remove(&place);
        }
    }
    assert!(
        without_effect.is_empty(),
        "{name}: optional keys that the valid example does not use to any effect: {without_effect:?}"
    );
}

#[test]
fn every_optional_key_of_a_dataset_declaration_has_an_effect() {
    every_optional_key_has_an_effect::<Declaration>("dataset-declaration");
}

#[test]
fn every_optional_key_of_a_partition_layout_has_an_effect() {
    every_optional_key_has_an_effect::<LayoutDecl>("partition-layout");
}
