//! Persistent OAuth token storage seam (`TokenStore`), app-private file
//! adapter (`FileTokenStore`), and in-memory test adapter (`InMemoryTokenStore`).
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::LoginError;
use crate::soundcloud::OAuthToken;

/// Persistence seam for the authenticated `SoundCloud` OAuth token.
pub trait TokenStore: Send + Sync {
    /// Loads the stored OAuth token, if one exists.
    ///
    /// # Errors
    /// Returns [`LoginError::TokenStore`] if reading from storage fails.
    fn load(&self) -> Result<Option<OAuthToken>, LoginError>;

    /// Persists `token` to storage.
    ///
    /// # Errors
    /// Returns [`LoginError::TokenStore`] if writing to storage fails.
    fn save(&self, token: &OAuthToken) -> Result<(), LoginError>;

    /// Deterministically removes any persisted session token.
    ///
    /// # Errors
    /// Returns [`LoginError::TokenStore`] if clearing storage fails.
    fn clear(&self) -> Result<(), LoginError>;
}

/// App-private local file [`TokenStore`] stored with `0o600` permissions on Unix.
#[derive(Clone, Debug)]
pub struct FileTokenStore {
    path: PathBuf,
    legacy_webview_dir: Option<PathBuf>,
}

impl FileTokenStore {
    /// Returns the default platform-appropriate token path inside
    /// `dirs::data_local_dir()/SoundCumulus/session.token`.
    #[must_use]
    pub fn default_store() -> Option<Self> {
        let base = dirs::data_local_dir()?.join("SoundCumulus");
        Some(Self {
            path: base.join("session.token"),
            legacy_webview_dir: Some(base.join("webview")),
        })
    }

    /// Creates a file-backed token store at an explicit path (useful for tests).
    #[must_use]
    pub const fn at(path: PathBuf) -> Self {
        Self {
            path,
            legacy_webview_dir: None,
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(unix)]
fn tighten_dir_permissions(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
const fn tighten_dir_permissions(_dir: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn write_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(contents)?;
    file.sync_all()
}

#[cfg(not(unix))]
fn write_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    std::fs::write(path, contents)
}

impl TokenStore for FileTokenStore {
    fn load(&self) -> Result<Option<OAuthToken>, LoginError> {
        match std::fs::read_to_string(&self.path) {
            Ok(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(OAuthToken::from(trimmed.to_owned())))
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(LoginError::TokenStore(err.to_string())),
        }
    }

    fn save(&self, token: &OAuthToken) -> Result<(), LoginError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| LoginError::TokenStore(err.to_string()))?;
            tighten_dir_permissions(parent)
                .map_err(|err| LoginError::TokenStore(err.to_string()))?;
        }
        write_private_file(&self.path, token.as_str().as_bytes())
            .map_err(|err| LoginError::TokenStore(err.to_string()))
    }

    fn clear(&self) -> Result<(), LoginError> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(LoginError::TokenStore(err.to_string())),
        }
        if let Some(legacy) = &self.legacy_webview_dir {
            let _ = std::fs::remove_dir_all(legacy);
        }
        Ok(())
    }
}

/// Deterministic in-memory [`TokenStore`] for tests and fallback when no data
/// directory is available.
#[derive(Debug, Default)]
pub struct InMemoryTokenStore {
    token: Mutex<Option<OAuthToken>>,
}

impl InMemoryTokenStore {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            token: Mutex::new(None),
        }
    }

    #[must_use]
    pub const fn with_token(token: OAuthToken) -> Self {
        Self {
            token: Mutex::new(Some(token)),
        }
    }
}

impl TokenStore for InMemoryTokenStore {
    fn load(&self) -> Result<Option<OAuthToken>, LoginError> {
        self.token
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_| LoginError::TokenStore("token store lock poisoned".into()))
    }

    fn save(&self, token: &OAuthToken) -> Result<(), LoginError> {
        self.token
            .lock()
            .map(|mut guard| {
                *guard = Some(token.clone());
            })
            .map_err(|_| LoginError::TokenStore("token store lock poisoned".into()))
    }

    fn clear(&self) -> Result<(), LoginError> {
        self.token
            .lock()
            .map(|mut guard| {
                *guard = None;
            })
            .map_err(|_| LoginError::TokenStore("token store lock poisoned".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_store_round_trips() {
        let store = InMemoryTokenStore::new();
        assert_eq!(store.load(), Ok(None));
        let token = OAuthToken::from("tok-123");
        assert_eq!(store.save(&token), Ok(()));
        assert_eq!(store.load(), Ok(Some(token)));
        assert_eq!(store.clear(), Ok(()));
        assert_eq!(store.load(), Ok(None));
    }

    #[test]
    fn file_store_round_trips_and_sets_private_permissions() {
        let dir = tempfile::tempdir();
        assert!(dir.is_ok());
        let Ok(dir) = dir else {
            return;
        };
        let path = dir.path().join("private").join("session.token");
        let store = FileTokenStore::at(path.clone());
        assert_eq!(store.load(), Ok(None));

        let token = OAuthToken::from("file-token-xyz");
        assert_eq!(store.save(&token), Ok(()));
        assert_eq!(store.load(), Ok(Some(token)));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let file_mode = std::fs::metadata(&path)
                .map(|m| m.permissions().mode() & 0o777)
                .ok();
            assert_eq!(file_mode, Some(0o600));
            let dir_mode = path
                .parent()
                .and_then(|p| std::fs::metadata(p).ok())
                .map(|m| m.permissions().mode() & 0o777);
            assert_eq!(dir_mode, Some(0o700));
        }

        assert_eq!(store.clear(), Ok(()));
        assert_eq!(store.load(), Ok(None));
        // Clearing twice is idempotent
        assert_eq!(store.clear(), Ok(()));
    }
}
