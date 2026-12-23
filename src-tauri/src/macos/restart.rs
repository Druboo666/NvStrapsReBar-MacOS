use std::{
    path::PathBuf,
    process::{Command, Stdio},
};

use nvstraps_macos_helper::nvram::Nvram;

use super::helper;
use crate::error::{BackendError, BackendResult};

/// Part of the signed system volume, which nobody can replace.
const OSASCRIPT: &str = "/usr/bin/osascript";
/// The same request as the Apple menu's Restart: every app is asked to quit and can refuse.
const RESTART_SCRIPT: &str = "tell application \"System Events\" to restart";
pub(crate) const FIRMWARE_SETUP_ARGUMENT: &str = "firmware-setup";

pub(crate) fn restart_program() -> BackendResult<PathBuf> {
    Ok(OSASCRIPT.into())
}

pub(crate) fn ensure_firmware_restart_available() -> BackendResult<PathBuf> {
    let supported = Nvram::open()
        .and_then(|nvram| nvram.firmware_setup_supported())
        .map_err(BackendError::Deployment)?;
    if !supported {
        return Err(BackendError::Deployment(
            "this firmware does not offer a restart into its setup screen; restart and press the setup key instead"
                .into(),
        ));
    }
    restart_program()
}

pub(crate) fn restart(arguments: &[&str], description: &str) -> BackendResult<()> {
    if !arguments.contains(&FIRMWARE_SETUP_ARGUMENT) {
        return ask_macos_to_restart(description);
    }
    helper::set_firmware_setup(true)?;
    ask_macos_to_restart(description).inspect_err(|_| {
        // Otherwise a restart the user makes later, for another reason, would end in BIOS setup.
        if let Err(error) = helper::set_firmware_setup(false) {
            eprintln!("the firmware setup request could not be taken back: {error}");
        }
    })
}

fn ask_macos_to_restart(description: &str) -> BackendResult<()> {
    let output = Command::new(OSASCRIPT)
        .args(["-e", RESTART_SCRIPT])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            BackendError::Deployment(format!("failed to launch {OSASCRIPT}: {error}"))
        })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr: String = String::from_utf8_lossy(&output.stderr)
        .trim()
        .chars()
        .take(1024)
        .collect();
    // -1743 is errAEEventNotPermitted: the user has not allowed this app to control System Events.
    let hint = if stderr.contains("-1743") {
        "; allow it in System Settings > Privacy & Security > Automation, or restart from the Apple menu"
    } else {
        ""
    };
    Err(BackendError::Deployment(format!(
        "macOS refused the {description} restart: {stderr}{hint}"
    )))
}
