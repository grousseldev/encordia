//! Owner-only permissions for what encordia keeps on disk: the Archive holds
//! raw session lines (prompts, code, tool output, possibly secrets), so its
//! folder is `0700` and its files `0600` (Unix), whatever the user's umask.

use std::io;
use std::path::Path;

/// Creates `path` and its missing parents, each new folder `0700` (Unix).
pub(crate) fn create_private_dir_all(path: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Creates `path` as [`create_private_dir_all`] does, then makes sure it is
/// `0700` even when it already existed with wider permissions.
pub(crate) fn ensure_private_dir(path: &Path) -> io::Result<()> {
    create_private_dir_all(path)?;
    set_mode(path, 0o700)
}

/// Makes the file `0600` when it exists; a missing file is fine.
pub(crate) fn restrict_file(path: &Path) -> io::Result<()> {
    match set_mode(path, 0o600) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Creates the file empty, `0600` from its creation on (Unix), when it does
/// not exist yet; an existing file is left alone.
pub(crate) fn create_private_file(path: &Path) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map(drop)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_created_folder_and_its_new_parents_are_owner_only() {
        let temp = tempfile::TempDir::new().unwrap();
        let deep = temp.path().join("a").join("b");

        create_private_dir_all(&deep).unwrap();

        assert_eq!(mode(&deep), 0o700);
        assert_eq!(mode(&temp.path().join("a")), 0o700);
    }

    #[test]
    fn an_existing_open_folder_is_tightened() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path().join("encordia");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        ensure_private_dir(&dir).unwrap();

        assert_eq!(mode(&dir), 0o700);
    }

    #[test]
    fn a_file_is_created_owner_only_and_an_existing_one_is_kept() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("encordia.db");

        create_private_file(&path).unwrap();
        assert_eq!(mode(&path), 0o600);

        std::fs::write(&path, "data").unwrap();
        create_private_file(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "data");
    }

    #[test]
    fn restricting_tightens_a_file_and_ignores_a_missing_one() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("file");
        std::fs::write(&path, "x").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        restrict_file(&path).unwrap();
        restrict_file(&temp.path().join("missing")).unwrap();

        assert_eq!(mode(&path), 0o600);
    }
}
