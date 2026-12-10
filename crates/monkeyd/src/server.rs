//! The daemon: one unix socket per state root, one thread per connection, and a
//! refusal to start when another monkeyd already holds the socket.

use std::fs;
use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use monkey_app::{Clock, ProjectStore};
use monkey_fs::FsStore;

use crate::api::Api;
use crate::http;
use crate::clock::SystemClock;
use crate::model::ChatCompletions;

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("another monkeyd is already listening on {0}")]
    AlreadyRunning(PathBuf),
    #[error("state error: {0}")]
    Store(#[from] monkey_app::StoreError),
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Binds the socket, refusing when a live daemon already holds it. A socket file
/// left behind by a dead daemon is removed, never clobbered under a live one.
pub fn bind(socket: &Path) -> Result<UnixListener, ServerError> {
    if socket.exists() {
        match UnixStream::connect(socket) {
            Ok(_) => return Err(ServerError::AlreadyRunning(socket.to_path_buf())),
            Err(_) => fs::remove_file(socket).map_err(|source| ServerError::Io {
                path: socket.to_path_buf(),
                source,
            })?,
        }
    }
    let listener = UnixListener::bind(socket).map_err(|source| ServerError::Io {
        path: socket.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(socket, fs::Permissions::from_mode(0o600));
    }
    Ok(listener)
}

/// Serves until the process is stopped.
pub fn serve(state_root: &Path) -> Result<(), ServerError> {
    let store = Arc::new(FsStore::open(state_root)?);
    let socket = store.socket_path();
    let listener = bind(&socket)?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    crate::scheduler::spawn(Arc::clone(&store) as Arc<dyn ProjectStore>, Arc::clone(&clock), crate::scheduler::TICK);
    let api = Arc::new(Api {
        model: Arc::new(ChatCompletions::new(state_root)),
        clock,
        store,
    });
    eprintln!("monkeyd listening on {}", socket.display());
    for connection in listener.incoming() {
        let stream = match connection {
            Ok(stream) => stream,
            Err(error) => {
                eprintln!("monkeyd: accept failed: {error}");
                continue;
            }
        };
        let api = Arc::clone(&api);
        thread::spawn(move || handle(api, stream));
    }
    Ok(())
}

fn handle(api: Arc<Api>, mut stream: UnixStream) {
    let response = match http::read_request(&mut stream) {
        Ok(Some(request)) => api.handle(&request),
        Ok(None) => return,
        Err(error) => http::Response::error(400, error.to_string()),
    };
    if let Err(error) = http::write_response(&mut stream, &response) {
        eprintln!("monkeyd: could not answer: {error}");
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}
