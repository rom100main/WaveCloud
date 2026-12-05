//! App-private local OAuth token persistence (`0o600` on Unix).
use std::io;
use std::path::{Path, PathBuf};

use super::LoginError;
use crate::soundcloud::OAuthToken;

fn token_paths() -> Option<(PathBuf, PathBuf)> {
    let base = dirs::data_local_dir()?.join("SoundCumulus");
    Some((base.join("session.token"), base.join("webview")))
}

#[cfg(unix)]
fn write_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    }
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
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, contents)
}

fn load_from(path: &Path) -> Result<Option<OAuthToken>, LoginError> {
    match std::fs::read_to_string(path) {
        Ok(raw) => {
            let trimmed = raw.trim();
            Ok((!trimmed.is_empty()).then(|| OAuthToken::from(trimmed.to_owned())))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(LoginError::TokenStore(err.to_string())),
    }
}

fn save_to(path: &Path, token: &OAuthToken) -> Result<(), LoginError> {
    write_private_file(path, token.as_str().as_bytes())
        .map_err(|err| LoginError::TokenStore(err.to_string()))
}

fn clear_at(path: &Path) -> Result<(), LoginError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(LoginError::TokenStore(err.to_string())),
    }
}

/// Loads the persisted `SoundCloud` OAuth token, if present.
///
/// # Errors
/// Returns [`LoginError::TokenStore`] if reading fails.
pub fn load_token() -> Result<Option<OAuthToken>, LoginError> {
    let Some((path, _)) = token_paths() else {
        return Ok(None);
    };
    load_from(&path)
}

/// Persists the `SoundCloud` OAuth token with private file permissions.
///
/// # Errors
/// Returns [`LoginError::TokenStore`] if writing fails.
pub fn save_token(token: &OAuthToken) -> Result<(), LoginError> {
    let Some((path, _)) = token_paths() else {
        return Ok(());
    };
    save_to(&path, token)
}

/// Deterministically removes any persisted session token and legacy webview dir.
///
/// # Errors
/// Returns [`LoginError::TokenStore`] if deleting the token file fails.
pub fn clear_token() -> Result<(), LoginError> {
    let Some((path, legacy_webview)) = token_paths() else {
        return Ok(());
    };
    clear_at(&path)?;
    let _ = std::fs::remove_dir_all(legacy_webview);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_token_round_trips_and_sets_private_permissions() {
        let dir = tempfile::tempdir();
        assert!(dir.is_ok());
        let Ok(dir) = dir else {
            return;
        };
        let path = dir.path().join("private").join("session.token");
        assert_eq!(load_from(&path), Ok(None));

        let token = OAuthToken::from("file-token-xyz");
        assert_eq!(save_to(&path, &token), Ok(()));
        assert_eq!(load_from(&path), Ok(Some(token)));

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

        assert_eq!(clear_at(&path), Ok(()));
        assert_eq!(load_from(&path), Ok(None));
        assert_eq!(clear_at(&path), Ok(()));
    }
}
