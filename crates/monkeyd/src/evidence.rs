//! Capturing a dispatch's named artifacts into the state root.
//!
//! A child names files in its private staging directory. At settle the daemon
//! copies declared files into `dispatches/<id>/evidence/`.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::path::{Component, Path};

use rustix::fs::{AtFlags, Dir, Mode, OFlags, mkdirat, openat, unlinkat};

use monkey_domain::{DispatchEvidence, DispatchResult, EvidenceContent, EvidenceKind};

/// A private, daemon-owned handoff that outlives the engine's worktree.
pub struct Staging {
    dir: tempfile::TempDir,
    parent: OwnedFd,
    fd: OwnedFd,
}

impl Staging {
    pub fn new() -> std::io::Result<Self> {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::Builder::new()
            .prefix("monkey-dispatch-evidence-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let parent = open_directory(dir.path().parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "staging has no parent")
        })?)?;
        let name = dir.path().file_name().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "staging has no name")
        })?;
        let fd = directory_at(&parent, name, false)?;
        Ok(Self { dir, parent, fd })
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        self.dir.disable_cleanup(true);
        clean_directory(&self.fd, 0);
        if let Some(name) = self.dir.path().file_name() {
            let owned = rustix::fs::fstat(&self.fd);
            let named = rustix::fs::statat(&self.parent, name, AtFlags::SYMLINK_NOFOLLOW);
            if matches!((owned, named), (Ok(a), Ok(b)) if a.st_dev == b.st_dev && a.st_ino == b.st_ino) {
                let _ = unlinkat(&self.parent, name, AtFlags::REMOVEDIR);
            }
        }
    }
}

fn clean_directory(root: &OwnedFd, depth: usize) {
    if depth >= 64 {
        return;
    }
    let Ok(entries) = Dir::read_from(root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_bytes() == b"." || name.to_bytes() == b".." {
            continue;
        }
        if let Ok(child) = openat(root, name, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()) {
            clean_directory(&child, depth + 1);
            let _ = unlinkat(root, name, AtFlags::REMOVEDIR);
        } else {
            let _ = unlinkat(root, name, AtFlags::empty());
        }
    }
}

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
    staging: &Staging,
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
                let outcome = match read_source(&staging.fd, rel_path) {
                    Source::Missing => Err(format!(
                        "missing: {rel_path} was not found in evidence staging"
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

fn directory_at(parent: &OwnedFd, name: &std::ffi::OsStr, create: bool) -> std::io::Result<OwnedFd> {
    if create {
        match mkdirat(parent, name, Mode::from_bits_truncate(0o700)) {
            Ok(()) => {},
            Err(rustix::io::Errno::EXIST) => {},
            Err(error) => return Err(error.into()),
        }
    }
    openat(parent, name, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(Into::into)
}

fn open_directory(path: &Path) -> std::io::Result<OwnedFd> {
    let mut current: OwnedFd = fs::File::open(if path.is_absolute() { "/" } else { "." })?.into();
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => {},
            Component::Normal(name) => current = directory_at(&current, name, false)?,
            _ => return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid directory path")),
        }
    }
    Ok(current)
}

fn parent_for(root: &OwnedFd, path: &str, create: bool) -> std::io::Result<(OwnedFd, String)> {
    if !safe_path(path) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid evidence path"));
    }
    let mut parts = path.split('/').peekable();
    let mut dir = rustix::io::dup(root)?;
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return Ok((dir, part.to_string()));
        }
        dir = directory_at(&dir, part.as_ref(), create)?;
    }
    unreachable!()
}

fn write_artifact(state_root: &Path, evidence_rel: &str, rel_path: &str, bytes: &[u8]) -> Result<(), String> {
    let root = open_directory(state_root).map_err(|error| error.to_string())?;
    let path = format!("{evidence_rel}/{rel_path}");
    let (parent, name) = parent_for(&root, &path, true).map_err(|error| error.to_string())?;
    let fd = openat(&parent, name.as_str(), OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::from_bits_truncate(0o600))
        .map_err(|error| error.to_string())?;
    let mut file = fs::File::from(fd);
    file.write_all(bytes).map_err(|error| error.to_string())
}

fn open_file(root: &OwnedFd, path: &str) -> std::io::Result<fs::File> {
    let (parent, name) = parent_for(root, path, false)?;
    let fd = openat(&parent, name.as_str(), OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())?;
    let file = fs::File::from(fd);
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a regular file"));
    }
    Ok(file)
}

fn read_source(root: &OwnedFd, path: &str) -> Source {
    let Ok(file) = open_file(root, path) else { return Source::Missing };
    let Ok(metadata) = file.metadata() else { return Source::Missing };
    if metadata.len() > MAX_FILE_BYTES { return Source::TooLarge(metadata.len()); }
    let mut bytes = Vec::new();
    if file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).is_err() { return Source::Missing; }
    if bytes.len() as u64 > MAX_FILE_BYTES { return Source::TooLarge(bytes.len() as u64); }
    Source::Bytes(bytes)
}

pub(crate) fn captured_size(state_root: &Path, path: &str) -> Option<u64> {
    let root = open_directory(state_root).ok()?;
    Some(open_file(&root, path).ok()?.metadata().ok()?.len())
}

pub(crate) fn read_captured(state_root: &Path, path: &str) -> std::io::Result<Vec<u8>> {
    let root = open_directory(state_root)?;
    match read_source(&root, path) {
        Source::Bytes(bytes) => Ok(bytes),
        Source::TooLarge(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "evidence artifact is over the per-file evidence cap",
        )),
        Source::Missing => Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "evidence artifact is missing or unsafe",
        )),
    }
}

fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use tempfile::TempDir;

    #[test]
    fn staging_is_private_distinct_and_removes_only_its_own_directory() {
        use std::os::unix::fs::PermissionsExt;

        let first = Staging::new().unwrap();
        let second = Staging::new().unwrap();
        assert_ne!(first.path(), second.path());
        assert_eq!(fs::metadata(first.path()).unwrap().permissions().mode() & 0o777, 0o700);
        fs::write(first.path().join("image.png"), b"image").unwrap();
        fs::create_dir(first.path().join("nested")).unwrap();
        std::os::unix::fs::symlink(second.path(), first.path().join("nested/link")).unwrap();
        fs::write(second.path().join("keep"), b"keep").unwrap();
        let removed = first.path().to_owned();
        drop(first);
        assert!(!removed.exists());
        assert_eq!(fs::read(second.path().join("keep")).unwrap(), b"keep");
    }

    #[test]
    fn staging_does_not_delete_a_replacement_directory() {
        let parent = TempDir::new().unwrap();
        let staging = Staging::new().unwrap();
        let original = staging.path().to_owned();
        let moved = parent.path().join("moved");
        fs::write(staging.path().join("image.png"), b"owned").unwrap();
        fs::rename(&original, &moved).unwrap();
        fs::create_dir(&original).unwrap();
        fs::write(original.join("keep"), b"keep").unwrap();
        fs::write(original.join("image.png"), b"replacement").unwrap();
        let state = parent.path().join("state");
        fs::create_dir(&state).unwrap();
        let image = DispatchEvidence::file(EvidenceKind::ImageAfter, "After", "image.png").unwrap();
        let result = capture(&state, "id", &staging, base().with_evidence(vec![image]));
        let EvidenceContent::File(path) = result.evidence()[0].content() else { panic!("not captured") };
        assert_eq!(fs::read(state.join(path)).unwrap(), b"owned");
        drop(staging);
        assert_eq!(fs::read(original.join("keep")).unwrap(), b"keep");
        fs::remove_dir_all(original).unwrap();
    }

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
    fn a_declared_staged_artifact_is_copied_and_rewritten() {
        let tmp = TempDir::new().unwrap();
        let project = repo(&tmp);
        fs::create_dir_all(project.join("monkey-evidence")).unwrap();
        fs::write(project.join("monkey-evidence/before.png"), b"png-before").unwrap();
        git(&project, &["checkout", "-b", "evidence-branch"]);
        git(&project, &["add", "monkey-evidence/before.png"]);
        git(&project, &["commit", "-m", "evidence"]);
        git(&project, &["checkout", "main"]);

        let state = tmp.path().join("state");
        fs::create_dir_all(&state).unwrap();
        let staging = Staging::new().unwrap();
        fs::create_dir_all(staging.path().join("monkey-evidence")).unwrap();
        fs::write(staging.path().join("monkey-evidence/before.png"), b"png-before").unwrap();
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
            &staging,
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
    fn a_staged_artifact_is_copied_and_a_missing_one_is_a_note() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        fs::create_dir_all(&state).unwrap();
        let staging = Staging::new().unwrap();
        let worktree = staging.path().to_owned();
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
            &staging,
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

    #[test]
    fn a_symlink_in_staging_is_not_followed_for_evidence() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        fs::create_dir_all(&state).unwrap();
        let staging = Staging::new().unwrap();
        let worktree = staging.path().to_owned();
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
        let captured = capture(&state, "d3", &staging, base().with_evidence(vec![image]));
        assert_eq!(captured.evidence()[0].kind(), EvidenceKind::Note);
        assert!(
            !state
                .join("dispatches/d3/evidence/monkey-evidence/before.png")
                .exists()
        );
    }

    #[test]
    fn intermediate_source_and_destination_symlinks_are_refused() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("before.png"), b"secret").unwrap();
        let staging = Staging::new().unwrap();
        symlink(&outside, staging.path().join("linked")).unwrap();
        let claim = || DispatchEvidence::file(EvidenceKind::ImageBefore, "Before", "linked/before.png").unwrap();
        let result = capture(&state, "source", &staging, base().with_evidence(vec![claim()]));
        assert_eq!(result.evidence()[0].kind(), EvidenceKind::Note);

        fs::create_dir_all(staging.path().join("safe")).unwrap();
        fs::write(staging.path().join("safe/before.png"), b"image").unwrap();
        fs::create_dir_all(state.join("dispatches/dest/evidence")).unwrap();
        symlink(&outside, state.join("dispatches/dest/evidence/safe")).unwrap();
        let item = DispatchEvidence::file(EvidenceKind::ImageBefore, "Before", "safe/before.png").unwrap();
        let result = capture(&state, "dest", &staging, base().with_evidence(vec![item]));
        assert_eq!(result.evidence()[0].kind(), EvidenceKind::Note);
        assert_eq!(fs::read(outside.join("before.png")).unwrap(), b"secret");
    }

    #[test]
    fn evidence_over_the_per_file_and_total_caps_becomes_typed_notes() {
        let tmp = TempDir::new().unwrap();
        let state = tmp.path().join("state");
        fs::create_dir_all(&state).unwrap();
        let staging = Staging::new().unwrap();
        let worktree = staging.path().to_owned();
        fs::create_dir_all(worktree.join("monkey-evidence")).unwrap();
        let big = vec![b'x'; (MAX_FILE_BYTES + 1) as usize];
        fs::write(worktree.join("monkey-evidence/huge.png"), &big).unwrap();
        let huge = DispatchEvidence::file(
            EvidenceKind::ImageBefore,
            "Huge",
            "monkey-evidence/huge.png",
        )
        .unwrap();
        let captured = capture(&state, "d4", &staging, base().with_evidence(vec![huge]));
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
        fs::create_dir_all(&state).unwrap();
        let staging = Staging::new().unwrap();
        let worktree = staging.path().to_owned();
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
        let captured = capture(&state, "d5", &staging, base().with_evidence(items));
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
