//! The letter's storage schemas (`../../schemas/`) against the recorded
//! fixtures of `czfs` and the copied valid/invalid examples.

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
