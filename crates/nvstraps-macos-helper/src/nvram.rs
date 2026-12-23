//! EFI variables through `IODeviceTree:/options`, the interface behind Apple's `nvram` command.

use core_foundation::{base::TCFType, data::CFData, string::CFString};
use nvstraps_core::{CONFIG_VARIABLE_NAME, VARIABLE_VENDOR_GUID_STRING};
use nvstraps_linux_helper::{
    protocol::ErrorCode,
    serve::{ConfigurationStore, StoreError},
};

use crate::registry::Entry;

const EFI_GLOBAL_GUID: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
const EFI_OS_INDICATIONS_BOOT_TO_FW_UI: u64 = 1;

/// The property that names a variable of the NvStrapsReBar vendor GUID.
pub fn nvstraps_property(name: &str) -> String {
    let guid = VARIABLE_VENDOR_GUID_STRING
        .trim_matches(['{', '}'])
        .to_ascii_lowercase();
    format!("{guid}:{name}")
}

pub struct Nvram(Entry);

impl Nvram {
    pub fn open() -> Result<Self, String> {
        Entry::from_path("IODeviceTree:/options")
            .map(Self)
            .ok_or_else(|| "macOS does not publish EFI variables on this computer".into())
    }

    /// `property` is `<guid>:<name>`. A variable that does not exist is `None`.
    pub fn read(&self, property: &str) -> Result<Option<Vec<u8>>, String> {
        self.0.data(property)
    }

    /// Whether the firmware offers a restart straight into its setup screen.
    pub fn firmware_setup_supported(&self) -> Result<bool, String> {
        Ok(self.global_u64("OsIndicationsSupported")?.unwrap_or(0)
            & EFI_OS_INDICATIONS_BOOT_TO_FW_UI
            != 0)
    }

    fn global_u64(&self, name: &str) -> Result<Option<u64>, String> {
        self.read(&format!("{EFI_GLOBAL_GUID}:{name}"))?
            .map(|bytes| {
                <[u8; 8]>::try_from(bytes.as_slice())
                    .map(u64::from_le_bytes)
                    .map_err(|_| format!("{name} is {} bytes instead of eight", bytes.len()))
            })
            .transpose()
    }

    fn store(&self, property: &str, data: &[u8]) -> Result<(), StoreError> {
        self.0
            .set_property(property, &CFData::from_buffer(data).as_CFType())
            .map_err(|error| io_error("write", property, error))?;
        self.verify(property, Some(data))
    }

    fn verify(&self, property: &str, expected: Option<&[u8]>) -> Result<(), StoreError> {
        let stored = self
            .read(property)
            .map_err(|error| io_error("read back", property, error))?;
        if stored.as_deref() != expected {
            return Err(StoreError {
                code: ErrorCode::ReadbackMismatch,
                message: format!("read back {property}: contents differ from requested data"),
            });
        }
        // The value is already in the kernel's copy; ask for it to reach the firmware now. Some
        // NVRAM back ends do not implement the request, and the kernel then syncs at shutdown.
        let sync = CFString::new("IONVRAM-SYNCNOW-PROPERTY");
        if let Err(error) = self
            .0
            .set_property("IONVRAM-SYNCNOW-PROPERTY", &sync.as_CFType())
        {
            eprintln!("NVRAM sync request was not taken: {error}");
        }
        Ok(())
    }
}

impl ConfigurationStore for Nvram {
    fn write(&mut self, data: &[u8]) -> Result<(), StoreError> {
        self.store(&nvstraps_property(CONFIG_VARIABLE_NAME), data)
    }

    fn delete(&mut self) -> Result<(), StoreError> {
        let property = nvstraps_property(CONFIG_VARIABLE_NAME);
        let present = self
            .read(&property)
            .map_err(|error| io_error("read", &property, error))?;
        if present.is_none() {
            return Ok(());
        }
        self.0
            .set_property(
                "IONVRAM-DELETE-PROPERTY",
                &CFString::new(&property).as_CFType(),
            )
            .map_err(|error| io_error("delete", &property, error))?;
        self.verify(&property, None)
    }

    fn set_firmware_setup(&mut self, enabled: bool) -> Result<(), StoreError> {
        let property = format!("{EFI_GLOBAL_GUID}:OsIndications");
        let failure = |error| io_error("read", &property, error);
        if enabled && !self.firmware_setup_supported().map_err(failure)? {
            return Err(StoreError {
                code: ErrorCode::BadRequest,
                message: "this firmware does not offer a restart into its setup screen".into(),
            });
        }
        let current = self
            .global_u64("OsIndications")
            .map_err(failure)?
            .unwrap_or(0);
        let wanted = if enabled {
            current | EFI_OS_INDICATIONS_BOOT_TO_FW_UI
        } else {
            current & !EFI_OS_INDICATIONS_BOOT_TO_FW_UI
        };
        if wanted == current {
            return Ok(());
        }
        self.store(&property, &wanted.to_le_bytes())
    }
}

fn io_error(operation: &str, property: &str, error: String) -> StoreError {
    StoreError {
        code: ErrorCode::Io,
        message: format!("{operation} {property}: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_named_by_lower_case_guid() {
        assert_eq!(
            nvstraps_property("NvStrapsReBar"),
            "e3ee4a27-e2a2-4435-bba3-184ccad935a8:NvStrapsReBar"
        );
    }

    #[test]
    #[ignore = "read-only observation of the current machine's EFI variables"]
    fn current_machine_variables_are_readable() {
        let nvram = Nvram::open().unwrap();
        for name in ["NvStrapsReBar", "NvStrapsReBarStatus"] {
            println!("{name}: {:02x?}", nvram.read(&nvstraps_property(name)));
        }
        println!("firmware setup: {:?}", nvram.firmware_setup_supported());
    }
}
