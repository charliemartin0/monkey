//! Capturing a dispatch's named artifacts into the state root.
//!
//! A child names image artifacts relative to its worktree. At settle the
//! daemon copies them into `dispatches/<id>/evidence/` before any worktree is
//! cleaned, and records a typed note for anything missing or cut by a cap.
//!
//! An isolated `omp` task works in a sandbox the engine owns, not in a git
//! worktree: `<agent dir>/wt/t<digest>/m`, with an `.omp-isolation-owner.json`
//! marker naming the task beside it. The engine tears the sandbox down after
//! the task settles, and untracked evidence never reaches the task branch, so
//! the marker naming this dispatch's task is the only honest link to the
//! bytes while they still exist.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use monkey_domain::{DispatchEvidence, DispatchResult, EvidenceContent, EvidenceKind};

/// The branch prefix an isolated `omp` task's work is committed under; the
/// suffix is the task id the engine's sandbox owner marker names.
const OMP_TASK_BRANCH: &str = "omp/task/";
/// The marker an isolated `omp` task's sandbox holds, naming its owning task.
const OMP_ISOLATION_OWNER: &str = ".omp-isolation-owner.json";
/// The working tree an isolated `omp` task's sandbox carries its files in.
const OMP_ISOLATION_MOUNT: &str = "m";
/// How deep under `engine/` a sandbox's `wt` directory may sit (an engine
/// agent dir is one level; a managed provider's is two).
const MAX_ENGINE_DEPTH: usize = 3;

/// The largest single copied artifact: 10 MiB.
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// The largest total copied per dispatch: 50 MiB.
pub const MAX_TOTAL_BYTES: u64 = 50 * 1024 * 1024;

enum Source {
    Bytes(Vec<u8>),
    TooLarge(u64),
    Missing,
}

/// Copies every file evidence item into `dispatches/<id>/evidence/` and
/// rewrites its path to the state-relative location. Inline evidence passes
/// through unchanged; missing or oversized artifacts become typed notes.
pub fn capture(
    state_root: &Path,
    dispatch_id: &str,
    project_roots: &[String],
    branch: Option<&str>,
    result: DispatchResult,
) -> DispatchResult {
    if result.evidence().is_empty() {
        return result;
    }
    let evidence_rel = format!("dispatches/{dispatch_id}/evidence");
    let mut captured = Vec::new();
    let mut handled: HashMap<String, Result<String, String>> = HashMap::new();
    let mut total: u64 = 0;
    for item in result.evidence() {
        match item.content() {
            EvidenceContent::Text(_) => captured.push(item.clone()),
            EvidenceContent::File(rel_path) => {
                if let Some(done) = handled.get(rel_path) {
                    captured.push(rewrite(item, done));
                    continue;
                }
                let outcome = match read_source(state_root, dispatch_id, project_roots, branch, rel_path) {
                    Source::Missing => Err(format!(
                        "missing: {rel_path} was not found on the branch or worktree"
                    )),
                    Source::TooLarge(size) => Err(format!(
                        "truncated: {rel_path} is {size} bytes, over the {MAX_FILE_BYTES}-byte per-file evidence cap"
                    )),
                    Source::Bytes(bytes) => {
                        let size = bytes.len() as u64;
                        if size > MAX_FILE_BYTES {
                            Err(format!(
                                "truncated: {rel_path} is {size} bytes, over the {MAX_FILE_BYTES}-byte per-file evidence cap"
                            ))
                        } else if total.saturating_add(size) > MAX_TOTAL_BYTES {
                            Err(format!(
                                "truncated: {rel_path} would exceed the {MAX_TOTAL_BYTES}-byte total evidence cap"
                            ))
                        } else {
                            let dest_rel = format!("{evidence_rel}/{rel_path}");
                            match write_artifact(state_root, &evidence_rel, rel_path, &bytes) {
                                Ok(()) => {
                                    total += size;
                                    Ok(dest_rel)
                                }
                                Err(error) => Err(format!(
                                    "missing: {rel_path} could not be copied: {error}"
                                )),
                            }
                        }
                    }
                };
                handled.insert(rel_path.clone(), outcome.clone());
                captured.push(rewrite(item, &outcome));
            }
        }
    }
    result.with_evidence(captured)
}

fn rewrite(item: &DispatchEvidence, outcome: &Result<String, String>) -> DispatchEvidence {
    match outcome {
        Ok(dest_rel) => DispatchEvidence::file(item.kind(), item.label(), dest_rel.clone())
            .expect("a captured path was validated before writing"),
        Err(note) => DispatchEvidence::text(EvidenceKind::Note, item.label(), note.clone())
            .expect("the note carries its label and text"),
    }
}

fn write_artifact(
    state_root: &Path,
    evidence_rel: &str,
    rel_path: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let evidence_dir = state_root.join(evidence_rel);
    let dest = evidence_dir.join(rel_path);
    if !dest.starts_with(&evidence_dir) {
        return Err("the artifact path leaves the evidence directory".to_string());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot make {}: {error}", parent.display()))?;
    }
    fs::write(&dest, bytes).map_err(|error| format!("cannot write {}: {error}", dest.display()))
}

fn read_source(
    state_root: &Path,
    dispatch_id: &str,
    project_roots: &[String],
    branch: Option<&str>,
    rel_path: &str,
) -> Source {
    if !safe_path(rel_path) {
        return Source::Missing;
    }
    let branch = branch.filter(|branch| safe_branch(branch));
    if let Some(branch) = branch {
        for root in project_roots {
            let spec = format!("{branch}:{rel_path}");
            let root = Path::new(root);
            if let Some(size) = git_size(root, &spec) {
                if size > MAX_FILE_BYTES {
                    return Source::TooLarge(size);
                }
                if let Some(bytes) = git_bytes(root, &spec) {
                    let size = bytes.len() as u64;
                    if size > MAX_FILE_BYTES {
                        return Source::TooLarge(size);
                    }
                    return Source::Bytes(bytes);
                }
            }
        }
    }
    for dir in worktrees(state_root, dispatch_id, project_roots, branch) {
        let path = dir.join(rel_path);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        if meta.len() > MAX_FILE_BYTES {
            return Source::TooLarge(meta.len());
        }
        match fs::read(&path) {
            Ok(bytes) => return Source::Bytes(bytes),
            Err(_) => continue,
        }
    }
    Source::Missing
}

fn worktrees(
    state_root: &Path,
    dispatch_id: &str,
    project_roots: &[String],
    branch: Option<&str>,
) -> Vec<PathBuf> {
    let mut out = vec![
        state_root.join("worktrees").join(dispatch_id),
        state_root
            .join("dispatches")
            .join(dispatch_id)
            .join("worktree"),
    ];
    if let Ok(engines) = fs::read_dir(state_root.join("engine")) {
        for engine in engines.flatten() {
            out.push(engine.path().join("worktrees").join(dispatch_id));
        }
    }
    out.extend(omp_sandboxes(state_root, dispatch_id, branch));
    for root in project_roots {
        for (path, head) in git_worktrees(Path::new(root)) {
            let matches = match branch {
                Some(branch) => head.as_deref() == Some(branch),
                None => path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name == dispatch_id),
            };
            if matches {
                out.push(path);
            }
        }
    }
    out
}

/// The omp task-isolation sandboxes this dispatch owns: every sandbox whose
/// owner marker names the dispatch id, or the task id its `omp/task/` branch
/// names when the engine spawned the task under its own id. A sandbox owned
/// by any other task is never read, even when it holds the named file.
fn omp_sandboxes(state_root: &Path, dispatch_id: &str, branch: Option<&str>) -> Vec<PathBuf> {
    let mut ids = vec![dispatch_id.to_string()];
    if let Some(task) = branch
        .map(str::trim)
        .and_then(|branch| branch.strip_prefix(OMP_TASK_BRANCH))
        .filter(|task| !task.is_empty() && *task != dispatch_id)
    {
        ids.push(task.to_string());
    }
    let engine = state_root.join("engine");
    let mut sandboxes = Vec::new();
    for wt in wt_dirs(&engine, 0) {
        let Ok(entries) = fs::read_dir(&wt) else {
            continue;
        };
        for entry in entries.flatten() {
            let base = entry.path();
            if base.join(OMP_ISOLATION_OWNER).is_file()
                && omp_sandbox_id(&base).is_some_and(|id| ids.contains(&id))
                && base.join(OMP_ISOLATION_MOUNT).is_dir()
            {
                sandboxes.push(base.join(OMP_ISOLATION_MOUNT));
            }
        }
    }
    sandboxes
}

/// Every directory named `wt` under `engine/`, to a bounded depth, because an
/// agent dir sits at one level and a managed provider's at two.
fn wt_dirs(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) == Some("wt") {
            out.push(path.clone());
        }
        if depth + 1 < MAX_ENGINE_DEPTH {
            out.extend(wt_dirs(&path, depth + 1));
        }
    }
    out
}

/// The task id a sandbox's owner marker names, when omp wrote one.
fn omp_sandbox_id(base: &Path) -> Option<String> {
    let marker = fs::read_to_string(base.join(OMP_ISOLATION_OWNER)).ok()?;
    let value = serde_json::from_str::<serde_json::Value>(&marker).ok()?;
    value
        .get("id")
        .and_then(|id| id.as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn safe_branch(branch: &str) -> bool {
    !branch.is_empty()
        && !branch.starts_with('-')
        && !branch.chars().any(|c| c.is_whitespace() || c.is_control())
        && !branch.contains(':')
}

fn git_size(dir: &Path, spec: &str) -> Option<u64> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["cat-file", "-s", spec])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

fn git_bytes(dir: &Path, spec: &str) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["cat-file", "-p", spec])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(output.stdout)
}

fn git_worktrees(dir: &Path) -> Vec<(PathBuf, Option<String>)> {
    let output = match Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["worktree", "list", "--porcelain"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
    {
        Ok(output) if output.status.success() => output,
        _ => return Vec::new(),
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut out = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut branch: Option<String> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("worktree ") {
            if let Some(path) = path.take() {
                out.push((path, branch.take()));
            }
            path = Some(PathBuf::from(rest.trim()));
            branch = None;
        } else if let Some(rest) = line.strip_prefix("branch refs/heads/") {
            branch = Some(rest.trim().to_string());
        } else if line.trim().is_empty()
            && let Some(path) = path.take()
        {
            out.push((path, branch.take()));
        }
    }
    if let Some(path) = path {
        out.push((path, branch));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use tempfile::TempDir;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).to_string()
    }

    fn repo(tmp: &TempDir) -> std::path::PathBuf {
        let root = tmp.path().join("project");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.email", "evidence@example.com"]);
        git(&root, &["config", "user.name", "evidence test"]);
        fs::write(root.join("notes.txt"), "base\n").unwrap();
        git(&root, &["add", "notes.txt"]);
        git(&root, &["commit", "-m", "base"]);
        root
    }

    fn base() -> DispatchResult {
        DispatchResult::new("did it", vec![], vec![], vec![], None).unwrap()
    }

    #[test]
    fn a_named_artifact_is_copied_from_the_branch_and_rewritten() {
        let tmp = TempDir::new().unwrap();
        let project = repo(&tmp);
        fs::create_dir_all(project.join("monkey-evidence")).unwrap();
        fs::write(project.join("monkey-evidence/before.png"), b"png-before").unwrap();
        git(&project, &["checkout", "-b", "evidence-branch"]);
        git(&project, &["add", "monkey-evidence/before.png"]);
        git(&project, &["commit", "-m", "evidence"]);
        git(&project, &["checkout", "main"]);

        let state = tmp.path().join("state");
        let image = DispatchEvidence::file(
            EvidenceKind::ImageBefore,
            "Before",
            "monkey-evidence/before.png",
        )
        .unwrap();
        let diagram = DispatchEvidence::text(
            EvidenceKind::DiagramAfter,
            "After",
            "flowchart LR\n  a --> b",
        )
        .unwrap();
        let result = base().with_evidence(vec![image, diagram.clone()]);
        let captured = capture(
            &state,
            "d1",
            &[project.to_string_lossy().to_string()],
            Some("evidence-branch"),
            result,
        );
        let evidence = captured.evidence();
        assert_eq!(evidence.len(), 2);
        assert_eq!(evidence[0].kind(), EvidenceKind::ImageBefore);
        assert_eq!(evidence[0].label(), "Before");
        assert_eq!(
            evidence[0].content(),
            &EvidenceContent::File("dispatches/d1/evidence/monkey-evidence/before.png".into())
        );
        assert_eq!(
            fs::read(state.join("dispatches/d1/evidence/monkey-evidence/before.png")).unwrap(),
            b"png-before"
        );
        assert_eq!(evidence[1], diagram, "inline evidence passes through");
    }

    #[test]
    fn a_worktree_artifact_is_copied_when_the_branch_is_gone_and_a_missing_one_is_a_note() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let worktree = state.join("engine/claude/worktrees/d2");
        fs::create_dir_all(worktree.join("monkey-evidence")).unwrap();
        fs::write(worktree.join("monkey-evidence/after.png"), b"png-after").unwrap();
        let image = DispatchEvidence::file(
            EvidenceKind::ImageAfter,
            "After",
            "monkey-evidence/after.png",
        )
        .unwrap();
        let missing = DispatchEvidence::file(
            EvidenceKind::ImageBefore,
            "Before",
            "monkey-evidence/before.png",
        )
        .unwrap();
        let captured = capture(
            &state,
            "d2",
            &[],
            None,
            base().with_evidence(vec![image, missing]),
        );
        let evidence = captured.evidence();
        assert_eq!(evidence[0].kind(), EvidenceKind::ImageAfter);
        assert_eq!(
            evidence[0].content(),
            &EvidenceContent::File("dispatches/d2/evidence/monkey-evidence/after.png".into())
        );
        assert_eq!(
            fs::read(state.join("dispatches/d2/evidence/monkey-evidence/after.png")).unwrap(),
            b"png-after"
        );
        assert_eq!(evidence[1].kind(), EvidenceKind::Note);
        assert_eq!(evidence[1].label(), "Before");
        match evidence[1].content() {
            EvidenceContent::Text(text) => {
                assert!(text.starts_with("missing:"), "{text}");
                assert!(text.contains("monkey-evidence/before.png"), "{text}");
            }
            other => panic!("expected a note, got {other:?}"),
        }
        assert!(!state.join("dispatches/d2/evidence/monkey-evidence/before.png").exists());
    }

    /// One omp task-isolation sandbox under a managed provider's agent dir:
    /// `engine/managed/<provider>/wt/t<digest>/m`, owned by the marker's id.
    fn omp_sandbox(state: &Path, provider: &str, digest: &str, id: &str) -> std::path::PathBuf {
        let base = state
            .join("engine")
            .join("managed")
            .join(provider)
            .join("wt")
            .join(format!("t{digest}"));
        fs::create_dir_all(&base).unwrap();
        fs::write(
            base.join(".omp-isolation-owner.json"),
            format!("{{\"pid\":4242,\"id\":\"{id}\"}}"),
        )
        .unwrap();
        let mount = base.join("m");
        fs::create_dir_all(mount.join("monkey-evidence")).unwrap();
        mount
    }

    #[test]
    fn evidence_written_in_the_omp_sandbox_is_captured_before_the_engine_cleans_it() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let mount = omp_sandbox(&state, "provider-x", "1a2b3c4d5", "01ma90");
        fs::write(
            mount.join("monkey-evidence/live-chip-before.png"),
            b"png-before",
        )
        .unwrap();
        let image = DispatchEvidence::file(
            EvidenceKind::ImageBefore,
            "Before",
            "monkey-evidence/live-chip-before.png",
        )
        .unwrap();
        let captured = capture(
            &state,
            "01ma90",
            &[],
            Some("omp/task/01ma90"),
            base().with_evidence(vec![image]),
        );
        assert_eq!(
            captured.evidence()[0].content(),
            &EvidenceContent::File(
                "dispatches/01ma90/evidence/monkey-evidence/live-chip-before.png".into()
            )
        );
        assert_eq!(
            fs::read(state.join("dispatches/01ma90/evidence/monkey-evidence/live-chip-before.png"))
                .unwrap(),
            b"png-before"
        );
    }

    #[test]
    fn untracked_evidence_the_task_branch_never_carried_is_captured_from_the_sandbox() {
        // Gitignored evidence never reaches the task branch: the sandbox is
        // where the bytes live until the engine cleans it up.
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let mount = omp_sandbox(&state, "omp", "9c8d7e6f5", "01ma91");
        fs::write(mount.join("monkey-evidence/after.png"), b"png-after").unwrap();
        let image = DispatchEvidence::file(
            EvidenceKind::ImageAfter,
            "After",
            "monkey-evidence/after.png",
        )
        .unwrap();
        let captured = capture(
            &state,
            "01ma91",
            &[],
            Some("omp/task/01ma91"),
            base().with_evidence(vec![image]),
        );
        assert!(matches!(
            captured.evidence()[0].content(),
            EvidenceContent::File(_)
        ));
        assert_eq!(
            fs::read(state.join("dispatches/01ma91/evidence/monkey-evidence/after.png")).unwrap(),
            b"png-after"
        );
    }

    #[test]
    fn a_sandbox_owned_by_another_task_is_never_read() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let foreign = omp_sandbox(&state, "omp", "444444444", "01ma-other");
        fs::write(
            foreign.join("monkey-evidence/live-chip-before.png"),
            b"someone else's png",
        )
        .unwrap();
        let image = DispatchEvidence::file(
            EvidenceKind::ImageBefore,
            "Before",
            "monkey-evidence/live-chip-before.png",
        )
        .unwrap();
        let captured = capture(
            &state,
            "01ma92",
            &[],
            Some("omp/task/01ma92"),
            base().with_evidence(vec![image]),
        );
        assert_eq!(captured.evidence()[0].kind(), EvidenceKind::Note);
        match captured.evidence()[0].content() {
            EvidenceContent::Text(text) => {
                assert!(text.starts_with("missing:"), "{text}");
                assert!(text.contains("live-chip-before.png"), "{text}");
            }
            other => panic!("expected a note, got {other:?}"),
        }
        assert!(
            !state
                .join("dispatches/01ma92/evidence/monkey-evidence/live-chip-before.png")
                .exists()
        );
    }

    #[test]
    fn a_symlink_in_the_omp_sandbox_is_not_followed_for_evidence() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let mount = omp_sandbox(&state, "omp", "777777777", "01ma93");
        let secret = tmp.path().join("secret.txt");
        fs::write(&secret, b"not for evidence").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            &secret,
            mount.join("monkey-evidence/live-chip-before.png"),
        )
        .unwrap();
        let image = DispatchEvidence::file(
            EvidenceKind::ImageBefore,
            "Before",
            "monkey-evidence/live-chip-before.png",
        )
        .unwrap();
        let captured = capture(
            &state,
            "01ma93",
            &[],
            Some("omp/task/01ma93"),
            base().with_evidence(vec![image]),
        );
        assert_eq!(captured.evidence()[0].kind(), EvidenceKind::Note);
        assert!(
            !state
                .join("dispatches/01ma93/evidence/monkey-evidence/live-chip-before.png")
                .exists()
        );
    }

    #[test]
    fn a_task_that_claims_evidence_but_wrote_nothing_is_reported_honestly() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        // The task settled with a branch, but the branch (below) carries an
        // unrelated file, no sandbox exists, and nothing was ever given the
        // named artifacts: both become typed notes, and nothing is invented.
        let project = repo(&tmp);
        fs::create_dir_all(project.join("monkey-evidence")).unwrap();
        fs::write(project.join("monkey-evidence/notes.md"), "not an image\n").unwrap();
        git(&project, &["checkout", "-b", "omp/task/01ma94"]);
        git(&project, &["add", "monkey-evidence/notes.md"]);
        git(&project, &["commit", "-m", "evidence notes"]);
        let before = DispatchEvidence::file(
            EvidenceKind::ImageBefore,
            "Before",
            "monkey-evidence/live-chip-before.png",
        )
        .unwrap();
        let after = DispatchEvidence::file(
            EvidenceKind::ImageAfter,
            "After",
            "monkey-evidence/live-chip-after.png",
        )
        .unwrap();
        let captured = capture(
            &state,
            "01ma94",
            &[project.to_string_lossy().to_string()],
            Some("omp/task/01ma94"),
            base().with_evidence(vec![before, after]),
        );
        let evidence = captured.evidence();
        assert_eq!(evidence.len(), 2);
        for item in evidence {
            assert_eq!(item.kind(), EvidenceKind::Note);
            match item.content() {
                EvidenceContent::Text(text) => {
                    assert!(text.starts_with("missing:"), "{text}");
                    assert!(text.contains("monkey-evidence/live-chip"), "{text}");
                    assert!(!text.contains("notes.md"), "{text}");
                }
                other => panic!("expected a note, got {other:?}"),
            }
        }
        assert!(
            !state
                .join("dispatches/01ma94/evidence/monkey-evidence")
                .exists()
        );
    }

    #[test]
    fn a_symlink_in_the_worktree_is_not_followed_for_evidence() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let worktree = state.join("engine/claude/worktrees/d3");
        fs::create_dir_all(worktree.join("monkey-evidence")).unwrap();
        let secret = tmp.path().join("secret.txt");
        fs::write(&secret, b"not for evidence").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret, worktree.join("monkey-evidence/before.png")).unwrap();
        let image = DispatchEvidence::file(
            EvidenceKind::ImageBefore,
            "Before",
            "monkey-evidence/before.png",
        )
        .unwrap();
        let captured = capture(&state, "d3", &[], None, base().with_evidence(vec![image]));
        assert_eq!(captured.evidence()[0].kind(), EvidenceKind::Note);
        assert!(
            !state
                .join("dispatches/d3/evidence/monkey-evidence/before.png")
                .exists()
        );
    }

    #[test]
    fn evidence_over_the_per_file_and_total_caps_becomes_typed_notes() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let worktree = state.join("engine/claude/worktrees/d4");
        fs::create_dir_all(worktree.join("monkey-evidence")).unwrap();
        let big = vec![b'x'; (MAX_FILE_BYTES + 1) as usize];
        fs::write(worktree.join("monkey-evidence/huge.png"), &big).unwrap();
        let huge = DispatchEvidence::file(
            EvidenceKind::ImageBefore,
            "Huge",
            "monkey-evidence/huge.png",
        )
        .unwrap();
        let captured = capture(&state, "d4", &[], None, base().with_evidence(vec![huge]));
        match captured.evidence()[0].content() {
            EvidenceContent::Text(text) => {
                assert!(text.starts_with("truncated:"), "{text}");
                assert!(text.contains("per-file"), "{text}");
            }
            other => panic!("expected a note, got {other:?}"),
        }
        assert!(
            !state
                .join("dispatches/d4/evidence/monkey-evidence/huge.png")
                .exists()
        );

        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let worktree = state.join("engine/claude/worktrees/d5");
        fs::create_dir_all(worktree.join("monkey-evidence")).unwrap();
        let chunk = vec![b'y'; MAX_FILE_BYTES as usize];
        let mut items = Vec::new();
        for index in 0..6 {
            let name = format!("monkey-evidence/part-{index}.png");
            fs::write(worktree.join(&name), &chunk).unwrap();
            items.push(
                DispatchEvidence::file(EvidenceKind::ImageAfter, format!("Part {index}"), name)
                    .unwrap(),
            );
        }
        let captured = capture(&state, "d5", &[], None, base().with_evidence(items));
        let evidence = captured.evidence();
        assert_eq!(evidence.len(), 6);
        for item in &evidence[..5] {
            assert_eq!(item.kind(), EvidenceKind::ImageAfter, "{item:?}");
        }
        assert_eq!(evidence[5].kind(), EvidenceKind::Note);
        match evidence[5].content() {
            EvidenceContent::Text(text) => {
                assert!(text.starts_with("truncated:"), "{text}");
                assert!(text.contains("total"), "{text}");
            }
            other => panic!("expected a note, got {other:?}"),
        }
        assert!(
            !state
                .join("dispatches/d5/evidence/monkey-evidence/part-5.png")
                .exists()
        );
    }
}
