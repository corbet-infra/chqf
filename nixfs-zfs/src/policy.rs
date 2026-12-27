// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The property policy, shared with the Nix side through `lib/zfs-policy.json` (one source).

use crate::json::{self, Json};
use std::collections::BTreeSet;

const POLICY_JSON: &str = include_str!("../zfs-policy.json");

pub struct Policy {
    pub creation_only: BTreeSet<String>,
    pub explicit_at_create_fs: Vec<String>,
    pub explicit_at_create_vol: Vec<String>,
    pub non_inherited: BTreeSet<String>,
    pub never_set: BTreeSet<String>,
    pub reservation_only_on_airbag: BTreeSet<String>,
    pub apply_safe: BTreeSet<String>,
    pub size_properties: BTreeSet<String>,
}

fn strings(v: &Json, what: &str) -> Result<Vec<String>, String> {
    v.as_arr()
        .ok_or_else(|| format!("policy: {what} is not a list"))?
        .iter()
        .map(|x| {
            x.as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("policy: {what} holds a non-string"))
        })
        .collect()
}

impl Policy {
    pub fn load() -> Result<Policy, String> {
        Policy::parse(POLICY_JSON)
    }

    fn parse(text: &str) -> Result<Policy, String> {
        let v = json::parse(text)?;
        let field = |k: &str| v.get(k).ok_or_else(|| format!("policy: missing '{k}'"));
        let nested = |k: &str, sub: &str| -> Result<Vec<String>, String> {
            let o = field(k)?;
            strings(
                o.get(sub)
                    .ok_or_else(|| format!("policy: missing '{k}.{sub}'"))?,
                k,
            )
        };
        Ok(Policy {
            creation_only: strings(field("creationOnly")?, "creationOnly")?
                .into_iter()
                .collect(),
            explicit_at_create_fs: nested("explicitAtCreate", "filesystem")?,
            explicit_at_create_vol: nested("explicitAtCreate", "volume")?,
            non_inherited: strings(field("nonInherited")?, "nonInherited")?
                .into_iter()
                .collect(),
            never_set: strings(field("neverSet")?, "neverSet")?
                .into_iter()
                .collect(),
            reservation_only_on_airbag: strings(
                field("reservationOnlyOnAirbag")?,
                "reservationOnlyOnAirbag",
            )?
            .into_iter()
            .collect(),
            apply_safe: strings(field("applySafe")?, "applySafe")?
                .into_iter()
                .collect(),
            size_properties: strings(field("sizeProperties")?, "sizeProperties")?
                .into_iter()
                .collect(),
        })
    }

    /// A user property (`namespace:name`) is safe to set; it cannot change how data behaves.
    pub fn is_user_property(name: &str) -> bool {
        name.contains(':')
    }

    pub fn is_creation_only(&self, prop: &str) -> bool {
        self.creation_only.contains(prop)
    }

    /// May apply mode change this property on a live dataset? `volsize` (grow only) and the
    /// airbag's reservation are decided by the planner, which knows the dataset and the values.
    pub fn is_apply_safe(&self, prop: &str) -> bool {
        self.apply_safe.contains(prop) || Policy::is_user_property(prop)
    }

    pub fn explicit_at_create(&self, volume: bool) -> &[String] {
        if volume {
            &self.explicit_at_create_vol
        } else {
            &self.explicit_at_create_fs
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The schema asks for every key that the program cannot do without, and the valid example
    /// has every key of the schema. The keys that may be left out are read by the Nix side only,
    /// and this program takes a policy without them.
    #[test]
    fn the_schema_requires_what_the_program_needs() {
        let value = |text: &str| -> serde_json::Value { serde_json::from_str(text).unwrap() };
        let schema = value(include_str!("../../schemas/dataset-policy.schema.json"));
        let example = value(include_str!("../../examples/dataset-policy.valid.json"));
        let properties = schema["properties"].as_object().unwrap();
        let required = schema["required"].as_array().unwrap();
        let is_required = |key: &str| required.iter().any(|name| name == key);

        for key in properties.keys() {
            assert!(example.get(key).is_some(), "the valid example has no {key}");
        }
        for key in example.as_object().unwrap().keys() {
            let mut without = example.clone();
            without.as_object_mut().unwrap().remove(key);
            if Policy::parse(&without.to_string()).is_err() {
                assert!(
                    properties.contains_key(key) && is_required(key),
                    "the program needs {key}, the schema does not ask for it"
                );
            }
        }
        let optional: Vec<&String> = properties.keys().filter(|k| !is_required(k)).collect();
        assert_eq!(optional, ["enums", "volumeProperties"]);
        for key in optional {
            let mut without = example.clone();
            without.as_object_mut().unwrap().remove(key);
            assert!(Policy::parse(&without.to_string()).is_ok(), "{key}");
        }
    }

    #[test]
    fn policy_loads_and_is_consistent() {
        let p = Policy::load().unwrap();
        for must in [
            "casesensitivity",
            "normalization",
            "utf8only",
            "encryption",
            "volblocksize",
        ] {
            assert!(p.is_creation_only(must), "{must} must be creation-only");
        }
        // Nothing creation-only may be apply-safe.
        for c in &p.creation_only {
            assert!(!p.apply_safe.contains(c));
        }
        // The dangerous ones are not on the allow-list.
        for d in [
            "mountpoint",
            "canmount",
            "acltype",
            "readonly",
            "longname",
            "quota",
            "refquota",
        ] {
            assert!(!p.is_apply_safe(d), "{d} must not be apply-safe");
        }
        assert!(p.is_apply_safe("recordsize"));
        assert!(p.is_apply_safe("org.example:tag"));
    }
}
