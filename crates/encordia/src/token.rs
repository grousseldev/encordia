//! The access token (ADR 0004, spec #63): a persistent secret in a `0600`
//! file in the data directory, required on every `/api` route.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// The token's length in characters: 32 random bytes as lowercase hex.
const TOKEN_LEN: usize = 64;

/// `<data dir>/encordia/token`, the same folder as the default Archive,
/// independent of `--db`.
pub fn default_path() -> Result<PathBuf> {
    let data_dir = dirs::data_dir().context("no standard data directory on this system")?;
    Ok(data_dir.join(crate::APP_DIR_NAME).join("token"))
}

/// The token stored in `path`, created first (32 random bytes as 64
/// lowercase hex characters, `0600` from creation on Unix) when the file
/// does not exist. A file holding anything else is an error naming it:
/// it is never overwritten here, only `encordia token rotate` replaces it.
pub fn load_or_create(path: &Path) -> Result<String> {
    create_parent(path)?;
    let token = generate()?;
    match create_private(path, &token) {
        Ok(()) => Ok(token),
        // Already there (or created by a concurrent start): reuse it.
        Err(err) if err.kind() == ErrorKind::AlreadyExists => read(path),
        Err(err) => Err(err).with_context(|| format!("cannot create {}", path.display())),
    }
}

/// Replaces the token in `path` with a fresh one: a `0600` temporary file
/// next to it, renamed over the old file, so a reader never sees a
/// half-written token.
pub fn rotate(path: &Path) -> Result<()> {
    create_parent(path)?;
    let tmp = path.with_extension("tmp");
    match fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(err).with_context(|| format!("cannot remove {}", tmp.display())),
    }
    create_private(&tmp, &generate()?)
        .with_context(|| format!("cannot write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))
}

fn create_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        crate::private_fs::ensure_private_dir(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    Ok(())
}

/// Writes `token` to a new file, failing if it exists, readable by its
/// owner only from the moment it exists (Unix).
fn create_private(path: &Path, token: &str) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file: File = options.open(path)?;
    file.write_all(token.as_bytes())
}

fn read(path: &Path) -> Result<String> {
    let text =
        fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let token = text.trim_end_matches('\n');
    let valid = token.len() == TOKEN_LEN
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !valid {
        anyhow::bail!(
            "{} is not a valid access token (expected 64 hex characters); \
             run `encordia token rotate` to replace it",
            path.display()
        );
    }
    Ok(token.to_string())
}

fn generate() -> Result<String> {
    let mut bytes = [0u8; TOKEN_LEN / 2];
    getrandom::getrandom(&mut bytes)
        .map_err(|err| anyhow::anyhow!("cannot get random bytes: {err}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_token(text: &str) -> bool {
        text.len() == 64
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    #[test]
    fn the_first_start_creates_the_token_file_and_the_next_start_reuses_it() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("encordia").join("token");

        let first = load_or_create(&path).unwrap();
        let second = load_or_create(&path).unwrap();

        assert!(is_token(&first), "{first}");
        assert_eq!(second, first);
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), first);
    }

    #[cfg(unix)]
    #[test]
    fn the_token_file_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("token");

        load_or_create(&path).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn rotating_replaces_the_token_and_keeps_it_private() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("token");
        let old = load_or_create(&path).unwrap();

        rotate(&path).unwrap();

        let new = load_or_create(&path).unwrap();
        assert!(is_token(&new), "{new}");
        assert_ne!(new, old);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // No temporary file is left next to it.
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn rotating_creates_the_token_file_when_there_is_none() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("encordia").join("token");

        rotate(&path).unwrap();

        assert!(is_token(&load_or_create(&path).unwrap()));
    }

    #[test]
    fn a_malformed_token_file_is_an_error_naming_the_file_and_suggesting_rotate() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("token");
        std::fs::write(&path, "not a token").unwrap();

        let err = load_or_create(&path).unwrap_err();

        let message = format!("{err:#}");
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(message.contains("encordia token rotate"), "{message}");
        // The bad file is left alone.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a token");
    }
}
