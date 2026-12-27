// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `schemas/dataset-policy.schema.json` against the policy this crate
//! ships (`zfs-policy.json`) and the copied examples. The validator is a
//! dev-dependency only: the binary stays dependency-free.

use serde_json::Value;

fn load(path: &str) -> Value {
    let full = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    let text = std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{}: {e}", full.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path} parses: {e}"))
}

fn validator(name: &str) -> jsonschema::Validator {
    let schema = load(&format!("../schemas/{name}.schema.json"));
    jsonschema::validator_for(&schema).expect("schema compiles")
}

#[test]
fn dataset_policy_shipped_file_fits() {
    let v = validator("dataset-policy");
    let shipped = load("zfs-policy.json");
    assert!(v.is_valid(&shipped), "shipped zfs-policy.json refused");
    let valid = load("../examples/dataset-policy.valid.json");
    assert!(v.is_valid(&valid), "valid example refused");
    let invalid = load("../examples/dataset-policy.invalid.json");
    assert!(!v.is_valid(&invalid), "invalid example accepted");
}
