use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use nvstraps_macos_helper::{
    effective_user_is_root,
    nvram::{Nvram, nvstraps_property},
};

use super::helper;
use crate::{
    error::{BackendError, BackendResult},
    firmware::{CONFIG_VARIABLE_NAME, FirmwareAccess},
};

pub(crate) fn inspect_access() -> FirmwareAccess {
    // EFI variables can be read without privilege, but the screens treat `privilege_enabled` as
    // "can read and save". Report it only once saving is possible too, as on Windows and Linux.
    let is_uefi = Nvram::open().is_ok();
    let is_elevated = effective_user_is_root() || helper::session_active();
    FirmwareAccess {
        is_uefi,
        is_elevated,
        privilege_enabled: is_uefi && is_elevated,
    }
}

pub(crate) fn read_variable(name: &'static str) -> BackendResult<Option<Vec<u8>>> {
    Nvram::open()
        .and_then(|nvram| nvram.read(&nvstraps_property(name)))
        .map_err(|reason| BackendError::FirmwareUnavailable { name, reason })
}

/// Empty data deletes the variable. The previous value is first kept in a file, so that a
/// setting can be put back even when the app cannot decode it.
pub(crate) fn write_configuration(data: &[u8]) -> BackendResult<()> {
    if !effective_user_is_root() && !helper::session_active() {
        return Err(BackendError::AdministratorRequired("save UEFI settings"));
    }
    if let Some(previous) = read_variable(CONFIG_VARIABLE_NAME)?
        && previous != data
    {
        let home = std::env::var_os("HOME").ok_or_else(|| {
            backup_failure(Path::new("HOME"), "the home folder is unknown".to_owned())
        })?;
        back_up(
            &PathBuf::from(home)
                .join("Library/Application Support/io.github.nvstrapsrebar.desktop/nvram-backups"),
            &previous,
        )?;
    }
    helper::write_configuration(data)
}

fn back_up(directory: &Path, bytes: &[u8]) -> BackendResult<PathBuf> {
    fs::create_dir_all(directory).map_err(|error| backup_failure(directory, error))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = directory.join(format!("{CONFIG_VARIABLE_NAME}-{now}.bin"));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .map_err(|error| backup_failure(&path, error))?;
    Ok(path)
}

fn backup_failure(path: &Path, reason: impl std::fmt::Display) -> BackendError {
    BackendError::FirmwareUnavailable {
        name: CONFIG_VARIABLE_NAME,
        reason: format!(
            "nothing was written, because the current settings could not be backed up to {}: {reason}",
            path.display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn backups_hold_the_exact_bytes_privately_and_never_overwrite() {
        let directory =
            std::env::temp_dir().join(format!("nvstraps-macos-backup-{}", std::process::id()));
        let first = back_up(&directory, &[1, 2, 3]).unwrap();
        let second = back_up(&directory, &[4]).unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), [1, 2, 3]);
        assert_eq!(
            fs::metadata(&first).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(&directory).unwrap();
        let blocked = directory.join("file");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&blocked, []).unwrap();
        assert!(back_up(&blocked, &[1]).is_err());
        fs::remove_dir_all(&directory).unwrap();
    }
}
