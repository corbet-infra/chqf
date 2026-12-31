//! What a pool really has free, and why deleting may free nothing: equal blocks held once, and snapshots.

use super::{read_with, rules};
use serde::Serialize;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Pool {
    pub name: String,
    pub free: u64,
    pub shared_once: u64,
    pub shared_saved: u64,
    pub datasets: Vec<Dataset>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Dataset {
    pub name: String,
    pub used: u64,
    pub by_snapshots: u64,
}

/// The numbers of a `-Hp` answer, one on each line, `count` of them.
fn numbers(text: &str, count: usize) -> Result<Vec<u64>, String> {
    let found: Vec<u64> = text.lines().filter_map(|l| l.trim().parse().ok()).collect();
    if found.len() == count {
        Ok(found)
    } else {
        Err(format!(
            "{count} numbers were asked for, the answer is {text:?}"
        ))
    }
}

pub fn look(rule: &rules::Pool) -> Result<Pool, String> {
    let answer = read_with(
        "zpool",
        &[
            "get",
            "-Hp",
            "-o",
            "value",
            "free,bcloneused,bclonesaved",
            &rule.name,
        ],
    )?;
    let of_pool = numbers(&answer, 3)?;
    let mut datasets = Vec::new();
    for name in &rule.datasets {
        let answer = read_with(
            "zfs",
            &["get", "-Hp", "-o", "value", "used,usedbysnapshots", name],
        )?;
        let of_dataset = numbers(&answer, 2)?;
        datasets.push(Dataset {
            name: name.clone(),
            used: of_dataset[0],
            by_snapshots: of_dataset[1],
        });
    }
    Ok(Pool {
        name: rule.name.clone(),
        free: of_pool[0],
        shared_once: of_pool[1],
        shared_saved: of_pool[2],
        datasets,
    })
}

#[cfg(test)]
mod tests {
    use super::numbers;

    #[test]
    fn an_answer_with_a_number_missing_is_an_error() {
        assert_eq!(numbers("1\n2\n3\n", 3), Ok(vec![1, 2, 3]));
        assert!(numbers("1\n-\n3\n", 3).is_err());
        assert!(numbers("", 1).is_err());
    }
}
