//! Runtime storage selection for restricted and read-only environments.

use std::io;
use std::path::{Path, PathBuf};

/// Probe actual file creation rather than mode bits, which cannot detect ACLs
/// or an agent sandbox. The temporary file is removed when the probe returns.
pub(crate) fn probe_writable_directory(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    let _probe = tempfile::Builder::new()
        .prefix(".linthis-write-probe-")
        .tempfile_in(path)?;
    Ok(())
}

fn permission_error(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
        || cfg!(unix) && error.raw_os_error() == Some(30) // EROFS
        || cfg!(windows) && error.raw_os_error() == Some(19) // ERROR_WRITE_PROTECT
}

/// Fall back only for access restrictions. Preserve errors such as disk full,
/// invalid paths and I/O failure for the caller instead of hiding them.
pub(crate) fn writable_directory(preferred: &Path, fallback: &Path) -> io::Result<PathBuf> {
    select_directory(preferred, fallback, probe_writable_directory)
}

fn select_directory(
    preferred: &Path,
    fallback: &Path,
    mut probe: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    match probe(preferred) {
        Ok(()) => Ok(preferred.to_owned()),
        Err(error) if permission_error(&error) => {
            probe(fallback)?;
            Ok(fallback.to_owned())
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_keeps_writable_global_directory_and_removes_probe() {
        let root = tempfile::tempdir().unwrap();
        let global = root.path().join("global");
        let local = root.path().join("project/.linthis");
        assert_eq!(writable_directory(&global, &local).unwrap(), global);
        assert!(!local.exists());
        assert_eq!(std::fs::read_dir(global).unwrap().count(), 0);
    }

    #[test]
    fn storage_falls_back_when_creation_is_denied_even_if_directory_exists() {
        let root = tempfile::tempdir().unwrap();
        let global = root.path().join("global");
        let local = root.path().join("project/.linthis");
        std::fs::create_dir_all(&global).unwrap();
        let selected = select_directory(&global, &local, |path| {
            if path == global {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                probe_writable_directory(path)
            }
        })
        .unwrap();
        assert_eq!(selected, local);
        assert!(local.is_dir());
        assert_eq!(std::fs::read_dir(local).unwrap().count(), 0);
    }

    #[test]
    fn storage_propagates_other_errors_and_unwritable_fallback() {
        let mut calls = 0;
        let error = select_directory(Path::new("global"), Path::new("local"), |_| {
            calls += 1;
            Err(io::ErrorKind::InvalidInput.into())
        })
        .unwrap_err();
        assert_eq!(calls, 1);
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(
            select_directory(Path::new("global"), Path::new("local"), |_| {
                Err(io::ErrorKind::PermissionDenied.into())
            })
            .unwrap_err()
            .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[cfg(unix)]
    #[test]
    fn storage_falls_back_for_read_only_filesystem() {
        let result = select_directory(Path::new("global"), Path::new("local"), |path| {
            if path == Path::new("global") {
                Err(io::Error::from_raw_os_error(30))
            } else {
                Ok(())
            }
        })
        .unwrap();
        assert_eq!(result, Path::new("local"));
    }
}
