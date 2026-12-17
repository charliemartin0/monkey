//! Shared test support: a fake Codex CLI script driven by behavior.json, and
//! a throwaway git repository for dispatch worktrees.

#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use tempfile::TempDir;

const SCRIPT: &str = include_str!("../fixtures/fake_codex.py");

pub struct FakeCodex {
    pub dir: TempDir,
    pub bin: PathBuf,
    pub record: PathBuf,
    pub behavior: PathBuf,
}

impl FakeCodex {
    pub fn new(mut behavior: Value) -> FakeCodex {
        let dir = TempDir::new().unwrap();
        let bin = dir.path().join("fake-codex");
        let record = dir.path().join("record.jsonl");
        let behavior_path = dir.path().join("behavior.json");
        fs::write(&bin, SCRIPT).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        behavior["record"] = json!(record.to_string_lossy());
        if behavior.get("version").is_none() {
            behavior["version"] = json!("codex-cli 0.172.0");
        }
        if behavior.get("auth").is_none() {
            behavior["auth"] = json!("ok");
        }
        fs::write(&behavior_path, behavior.to_string()).unwrap();
        FakeCodex {
            dir,
            bin,
            record,
            behavior: behavior_path,
        }
    }

    pub fn set(&self, mut behavior: Value) {
        behavior["record"] = json!(self.record.to_string_lossy());
        if behavior.get("version").is_none() {
            behavior["version"] = json!("codex-cli 0.172.0");
        }
        if behavior.get("auth").is_none() {
            behavior["auth"] = json!("ok");
        }
        fs::write(&self.behavior, behavior.to_string()).unwrap();
        let _ = fs::remove_file(self.behavior.with_file_name("behavior.json.runs"));
        let _ = fs::remove_file(self.behavior.with_extension("json.runs"));
    }

    pub fn records(&self) -> Vec<Value> {
        fs::read_to_string(&self.record)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect()
    }

    pub fn invocations(&self) -> Vec<Value> {
        self.records()
            .into_iter()
            .filter(|record| record.get("cwd").is_some())
            .collect()
    }
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

pub fn repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.name", "Monkey Test"]);
    git(
        dir,
        &["config", "user.email", "monkey-test@example.invalid"],
    );
    fs::write(dir.join("README.md"), "base\n").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "base"]);
}
