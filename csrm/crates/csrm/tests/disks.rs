//! `csrm disks` end to end, on folders and repositories made for the test. It must see everything that exists nowhere
//! else, and it must leave everything as it was.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", "/nonexistent")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "a")
        .env("GIT_AUTHOR_EMAIL", "a@example.org")
        .env("GIT_COMMITTER_NAME", "a")
        .env("GIT_COMMITTER_EMAIL", "a@example.org")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn commit(dir: &Path, file: &str) {
    write(&dir.join(file), file);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", file]);
}

/// Every path below `dir` with its length and time.
fn picture(dir: &Path, into: &mut BTreeMap<String, (u64, std::time::SystemTime)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let meta = entry.metadata().unwrap();
        into.insert(
            entry.path().display().to_string(),
            (meta.len(), meta.modified().unwrap()),
        );
        if meta.is_dir() {
            picture(&entry.path(), into);
        }
    }
}

fn run(rules: &Path) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_csrm"))
        .args(["disks", "--json", "--rules"])
        .arg(rules)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn a_folder_is_saved_only_when_nothing_in_it_exists_nowhere_else() {
    let place = tempfile::tempdir().unwrap();
    let (forge, work) = (place.path().join("forge"), place.path().join("work"));
    let copy = forge.join("org/tool.git");
    fs::create_dir_all(&copy).unwrap();
    git(&copy, &["init", "-q", "--bare", "-b", "main"]);
    let clone = |name: &str| {
        let dir = work.join(name).join("tool");
        fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        git(
            &dir,
            &["remote", "add", "origin", &copy.display().to_string()],
        );
        git(&dir, &["fetch", "-q", "origin"]);
        let _ = Command::new("git")
            .args(["checkout", "-q", "-B", "main", "origin/main"])
            .current_dir(&dir)
            .output();
        dir
    };
    let first = clone("saved");
    write(&first.join(".gitignore"), "target\nnotes\n");
    commit(&first, "one");
    git(&first, &["push", "-q", "origin", "main"]);
    write(&work.join("saved/work.json"), "{\"owner\": \"the opener\"}");
    // What a build made does not count, inside a repository and beside it.
    for dir in [first.join("target"), work.join("saved/target")] {
        write(&dir.join("CACHEDIR.TAG"), "Signature");
        write(&dir.join("debug/tool"), "built");
    }

    write(&clone("changed").join("one"), "another text");
    write(&clone("ignored").join("notes"), "the only copy");
    commit(&clone("ahead"), "two");
    let stashed = clone("stashed");
    write(&stashed.join("one"), "put aside");
    git(&stashed, &["stash", "-q"]);
    write(&work.join("loose/list.txt"), "the only copy");
    write(&work.join("broken/tool/.git"), "gitdir: /nowhere");
    write(&work.join("mine/list.txt"), "x");
    // Landed on another base: another id, the same author's time and title. Its own memory of the forge is older.
    let landed = clone("landed");
    commit(&landed, "three");
    let other = clone("other");
    commit(&other, "between");
    git(
        &other,
        &["fetch", "-q", &landed.display().to_string(), "main"],
    );
    git(&other, &["cherry-pick", "FETCH_HEAD"]);
    git(&other, &["push", "-q", "origin", "main"]);

    // Known under a new name since: its own memory of the forge is empty, and the address leads nowhere.
    let renamed = clone("renamed");
    git(
        &renamed,
        &[
            "remote",
            "set-url",
            "origin",
            "https://forge.example.org/old/name.git",
        ],
    );
    git(&renamed, &["update-ref", "-d", "refs/remotes/origin/main"]);
    // A second working copy goes without the branches of the first; what stands on no branch goes with it.
    let first = clone("first");
    commit(&first, "four");
    for name in ["second", "detached"] {
        let dir = work.join(name).join("tool");
        git(
            &first,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                &dir.display().to_string(),
                "main",
            ],
        );
    }
    commit(&work.join("detached/tool"), "five");
    // Its settings name a program for large files, and its files are newer than git's memory of them.
    let large = clone("large");
    let trace = place.path().join("ran");
    let program = format!("touch {}; cat", trace.display());
    git(&large, &["config", "filter.lfs.clean", &program]);
    write(&large.join(".git/info/attributes"), "* filter=lfs\n");
    write(&large.join("one"), "one");
    // A clone that borrows its objects from another folder.
    let lender = clone("lender");
    fs::create_dir_all(work.join("borrower")).unwrap();
    let args = [
        "clone",
        "-q",
        "--shared",
        &lender.display().to_string(),
        "tool",
    ]
    .map(str::to_owned);
    git(&work.join("borrower"), &args.each_ref().map(String::as_str));

    let rules = place.path().join("rules.toml");
    write(
        &rules,
        &format!(
            "[[folders]]\nroot = {work:?}\nkeep = [\"mi*\"]\nowners = {{ \"a*\" = \"somebody\" }}\npublished = {forge:?}\n"
        ),
    );
    let mut before = BTreeMap::new();
    picture(place.path(), &mut before);
    let report = run(&rules);
    let mut after = BTreeMap::new();
    picture(place.path(), &mut after);
    assert_eq!(before, after, "the report changed something");

    assert!(!trace.exists(), "a program of a repository was started");
    assert_eq!(report["failed"].as_array().unwrap().len(), 0);
    let state = |name: &str| {
        let folders = report["folders"].as_array().unwrap();
        let folder = folders.iter().find(|f| f["name"] == name).unwrap();
        folder["state"].to_string()
    };
    for (name, said) in [
        ("saved", "\"saved\""),
        ("landed", "\"saved\""),
        ("other", "\"saved\""),
        ("changed", "1 changed files"),
        ("ignored", "1 files that git ignores"),
        ("ahead", "1 commits"),
        ("stashed", "commits"),
        ("loose", "\"loose\""),
        ("renamed", "\"saved\""),
        ("first", "1 commits"),
        ("first", "detached, second needs it"),
        ("second", "\"saved\""),
        ("detached", "1 commits"),
        ("lender", "\"lends\""),
        ("borrower", "\"saved\""),
        ("large", "\"saved\""),
        ("broken", "cannot be judged"),
        ("mine", "\"kept\""),
    ] {
        assert!(state(name).contains(said), "{name}: {}", state(name));
    }
    let folders = report["folders"].as_array().unwrap();
    let of = |name: &str| folders.iter().find(|f| f["name"] == name).unwrap();
    assert_eq!(of("saved")["owner"], "the opener");
    assert_eq!(of("ahead")["owner"], "somebody");
    assert_eq!(of("loose")["owner"], "unknown");
}

#[test]
fn a_model_shows_who_names_it_and_what_follows_it() {
    let place = tempfile::tempdir().unwrap();
    let store = place.path().join("models");
    for (name, mib) in [
        ("maker/old-Q4-00001-of-00002.gguf", 60),
        ("maker/old-Q4-00002-of-00002.gguf", 60),
        ("maker/new-Q4.gguf", 110),
        ("maker/note.txt", 0),
    ] {
        write(&store.join(name), "");
        let file = fs::File::options().write(true).open(store.join(name));
        file.unwrap().set_len(mib * 1024 * 1024).unwrap();
    }
    write(
        &place.path().join("settings/app.nix"),
        "model = \"new-Q4.gguf\";",
    );
    let rules = place.path().join("rules.toml");
    let named = place.path().join("settings");
    write(
        &rules,
        &format!(
            "[[models]]\nroot = {store:?}\nnamed_in = [{named:?}]\nsuperseded = {{ \"maker/old-*\" = \"new\" }}\n"
        ),
    );
    let report = run(&rules);
    let models = report["models"].as_array().unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["name"], "maker/old-Q4.gguf");
    assert_eq!(models[0]["bytes"], 120 * 1024 * 1024);
    assert_eq!(models[0]["successor"], "new");
    assert_eq!(models[0]["named_by"].as_array().unwrap().len(), 0);
    assert_eq!(models[1]["named_by"].as_array().unwrap().len(), 1);
    assert_eq!(models[1]["successor"], serde_json::Value::Null);
}

#[test]
fn a_place_that_cannot_be_read_is_said_and_is_not_an_empty_list() {
    let place = tempfile::tempdir().unwrap();
    let rules = place.path().join("rules.toml");
    write(
        &rules,
        "[[folders]]\nroot = \"/nowhere/work\"\n[[models]]\nroot = \"/nowhere/models\"\n",
    );
    assert_eq!(run(&rules)["failed"].as_array().unwrap().len(), 2);
    write(&rules, "[[folders]]\nroot = \"/tmp\"\ndelete = true\n");
    let out = Command::new(env!("CARGO_BIN_EXE_csrm"))
        .args(["disks", "--rules"])
        .arg(&rules)
        .output()
        .unwrap();
    assert!(!out.status.success(), "an unknown key is an error");
}
