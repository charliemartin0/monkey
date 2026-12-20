//! Admission control and installed-executable identity for update activation.

use std::fs::{self, File, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Admission {
    active: usize,
    draining: bool,
}

#[derive(Default)]
pub struct Drain {
    admission: Mutex<Admission>,
    monitoring: AtomicBool,
    pending: AtomicBool,
}

pub struct Guard(Arc<Drain>);

impl Drain {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn enter(self: &Arc<Self>) -> Option<Guard> {
        let mut admission = self
            .admission
            .lock()
            .expect("update admission lock poisoned");
        if admission.draining {
            return None;
        }
        admission.active += 1;
        Some(Guard(Arc::clone(self)))
    }

    pub fn try_begin_draining_if_idle(&self) -> bool {
        let mut admission = self
            .admission
            .lock()
            .expect("update admission lock poisoned");
        if admission.active != 0 || admission.draining {
            return false;
        }
        admission.draining = true;
        true
    }

    pub fn resume(&self) {
        self.admission
            .lock()
            .expect("update admission lock poisoned")
            .draining = false;
    }

    pub fn set_monitoring(&self, value: bool) {
        self.monitoring.store(value, Ordering::SeqCst);
    }

    pub fn is_monitoring(&self) -> bool {
        self.monitoring.load(Ordering::SeqCst)
    }

    pub fn set_pending(&self, value: bool) {
        self.pending.store(value, Ordering::SeqCst);
    }

    pub fn is_pending(&self) -> bool {
        self.pending.load(Ordering::SeqCst)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut admission = self
            .0
            .admission
            .lock()
            .expect("update admission lock poisoned");
        admission.active -= 1;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
    modified: i64,
    modified_ns: i64,
    size: u64,
}

impl Identity {
    fn of(metadata: &Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            modified: metadata.mtime(),
            modified_ns: metadata.mtime_nsec(),
            size: metadata.len(),
        }
    }
}

pub struct ExecutableIdentity {
    path: PathBuf,
    identity: Identity,
}

impl ExecutableIdentity {
    pub fn capture() -> io::Result<Self> {
        let mut path = std::env::current_exe()?;
        #[cfg(target_os = "linux")]
        let identity = {
            use std::os::unix::ffi::{OsStrExt, OsStringExt};
            if !path.exists()
                && let Some(original) = path.as_os_str().as_bytes().strip_suffix(b" (deleted)")
            {
                path = PathBuf::from(std::ffi::OsString::from_vec(original.to_vec()));
            }
            Identity::of(&fs::metadata("/proc/self/exe")?)
        };
        #[cfg(not(target_os = "linux"))]
        let identity = Identity::of(&fs::metadata(&path)?);
        Ok(Self { path, identity })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateDecision {
    Unchanged,
    Changed,
    Unreadable,
}

fn decide(running: &Identity, candidate: Option<&Identity>) -> UpdateDecision {
    match candidate {
        None => UpdateDecision::Unreadable,
        Some(candidate) if candidate == running => UpdateDecision::Unchanged,
        Some(_) => UpdateDecision::Changed,
    }
}

pub fn check_executable(executable: &ExecutableIdentity) -> UpdateDecision {
    let candidate = fs::metadata(&executable.path)
        .ok()
        .filter(|metadata| {
            let mode = metadata.permissions().mode();
            metadata.is_file() && mode & 0o111 != 0 && mode & 0o444 != 0
        })
        .and_then(|metadata| {
            File::open(&executable.path)
                .ok()
                .map(|_| Identity::of(&metadata))
        });
    decide(&executable.identity, candidate.as_ref())
}

pub fn exec_self(path: &Path) -> io::Error {
    use std::ffi::CString;
    let encode = |value: &[u8]| {
        CString::new(value)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in exec argument"))
    };
    let build = || -> io::Result<_> {
        let path = encode(path.as_os_str().as_bytes())?;
        let args = std::env::args_os()
            .map(|arg| encode(arg.as_os_str().as_bytes()))
            .collect::<io::Result<Vec<_>>>()?;
        let mut env = Vec::new();
        for (key, value) in std::env::vars_os() {
            if key == "MONKEY_UPDATE_FROM_VERSION" {
                continue;
            }
            let mut entry = key.as_os_str().as_bytes().to_vec();
            entry.push(b'=');
            entry.extend_from_slice(value.as_os_str().as_bytes());
            env.push(encode(&entry)?);
        }
        env.push(encode(
            concat!("MONKEY_UPDATE_FROM_VERSION=", env!("CARGO_PKG_VERSION")).as_bytes(),
        )?);
        Ok((path, args, env))
    };
    let (path, args, env) = match build() {
        Ok(values) => values,
        Err(error) => return error,
    };
    let argv: Vec<_> = args
        .iter()
        .map(|value| value.as_ptr())
        .chain(std::iter::once(std::ptr::null()))
        .collect();
    let envp: Vec<_> = env
        .iter()
        .map(|value| value.as_ptr())
        .chain(std::iter::once(std::ptr::null()))
        .collect();
    // execve avoids execvp's ENOEXEC shell fallback; all pointers remain valid until it returns.
    unsafe { libc::execve(path.as_ptr(), argv.as_ptr(), envp.as_ptr()) };
    io::Error::last_os_error()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::thread;

    fn identity() -> Identity {
        Identity {
            device: 1,
            inode: 2,
            modified: 10,
            modified_ns: 0,
            size: 100,
        }
    }

    #[test]
    fn changed_identity_and_unreadable_are_distinct() {
        let running = identity();
        assert_eq!(decide(&running, Some(&running)), UpdateDecision::Unchanged);
        for modified in [9, 11] {
            let candidate = Identity {
                modified,
                ..running.clone()
            };
            assert_eq!(decide(&running, Some(&candidate)), UpdateDecision::Changed);
        }
        let candidate = Identity {
            inode: 3,
            ..running.clone()
        };
        assert_eq!(decide(&running, Some(&candidate)), UpdateDecision::Changed);
        assert_eq!(decide(&running, None), UpdateDecision::Unreadable);
    }

    #[test]
    fn admission_is_atomic_and_guard_drop_unblocks_restart() {
        let drain = Drain::new();
        let guard = drain.enter().unwrap();
        assert!(!drain.try_begin_draining_if_idle());
        drop(guard);
        assert!(drain.try_begin_draining_if_idle());
        let barrier = Arc::new(Barrier::new(2));
        let other = Arc::clone(&drain);
        let other_barrier = Arc::clone(&barrier);
        let worker = thread::spawn(move || {
            other_barrier.wait();
            other.enter().is_none()
        });
        barrier.wait();
        assert!(worker.join().unwrap());
        drain.resume();
        assert!(drain.enter().is_some());
    }
}
