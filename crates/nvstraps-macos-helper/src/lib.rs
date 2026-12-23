//! What NvStrapsReBar needs from macOS below the application: a small safe wrapper over the
//! IORegistry, and the EFI variables the kernel publishes there.

#[cfg(target_os = "macos")]
pub mod nvram;
#[cfg(target_os = "macos")]
pub mod registry;

#[cfg(target_os = "macos")]
pub fn effective_user_is_root() -> bool {
    // SAFETY: geteuid takes no arguments and cannot fail.
    unsafe { libc::geteuid() == 0 }
}
