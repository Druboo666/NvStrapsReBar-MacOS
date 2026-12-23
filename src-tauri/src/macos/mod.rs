//! The macOS side of the backend: PCI inventory, EFI variables and board identity from the
//! IORegistry, and a root helper for the writes. docs/MACOS.md describes it.

#[cfg_attr(feature = "simulated-machine", allow(dead_code))]
pub(crate) mod bar1;
pub(crate) mod firmware;
pub(crate) mod helper;
pub(crate) mod machine;
pub(crate) mod pci;
pub(crate) mod restart;
