use std::io;

use nvstraps_deploy::MachineIdentity;
use nvstraps_macos_helper::{nvram::Nvram, registry::Entry};

use crate::{
    devices::GpuDevice,
    error::{BackendError, BackendResult},
    machine::{gpu_fingerprint, normalize_bios_date},
};

/// OpenCore's vendor GUID. With `Misc > Security > ExposeSensitiveData` bit 3 set it publishes the
/// board's own names here, because the SMBIOS macOS sees describes the Mac it imitates.
const OPENCORE_GUID: &str = "4D1FDA02-38C7-4A6A-9CC6-4BCCA8B30102";
const HIDDEN: &str = "Not visible from macOS";

#[derive(Debug, PartialEq, Eq)]
struct BoardIdentity {
    manufacturer: String,
    product: String,
    version: String,
    bios_vendor: String,
    bios_version: String,
    bios_date: String,
}

pub(crate) fn collect_machine_identity(devices: &[GpuDevice]) -> BackendResult<MachineIdentity> {
    let table = Entry::matching("AppleSMBIOS")
        .map_err(BackendError::MachineIdentity)?
        .into_iter()
        .find_map(|entry| entry.data("SMBIOS").transpose())
        .ok_or_else(|| BackendError::MachineIdentity("macOS publishes no SMBIOS table".into()))?
        .map_err(BackendError::MachineIdentity)?;
    let nvram = Nvram::open().ok();
    let opencore = |name: &str| {
        let bytes = nvram
            .as_ref()?
            .read(&format!("{OPENCORE_GUID}:{name}"))
            .ok()??;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
        (!text.is_empty()).then(|| text.to_owned())
    };
    let board = identify(&table, opencore("oem-vendor"), opencore("oem-board"))?;
    Ok(MachineIdentity {
        board_manufacturer: board.manufacturer,
        board_product: board.product,
        board_version: board.version,
        bios_vendor: board.bios_vendor,
        bios_version: board.bios_version,
        bios_release_date: normalize_bios_date(board.bios_date),
        gpus: devices.iter().map(gpu_fingerprint).collect(),
    })
}

/// Under OpenCore the version fields describe the imitated Mac and change with OpenCore updates,
/// which would make a saved machine profile look like another PC. They are not used then.
fn identify(
    smbios: &[u8],
    oem_vendor: Option<String>,
    oem_board: Option<String>,
) -> BackendResult<BoardIdentity> {
    let bios = structure(smbios, 0).ok_or_else(|| missing("BIOS information"))?;
    let board = structure(smbios, 2).ok_or_else(|| missing("baseboard information"))?;
    let text = |value: Option<String>, name| value.ok_or_else(|| missing(name));
    if let Some(product) = oem_board {
        return Ok(BoardIdentity {
            manufacturer: text(
                oem_vendor.or_else(|| board.string(4)),
                "a board manufacturer",
            )?,
            product,
            version: HIDDEN.into(),
            bios_vendor: HIDDEN.into(),
            bios_version: HIDDEN.into(),
            bios_date: HIDDEN.into(),
        });
    }
    Ok(BoardIdentity {
        manufacturer: text(board.string(4), "a board manufacturer")?,
        product: text(board.string(5), "a board name")?,
        version: board.string(6).unwrap_or_else(|| HIDDEN.into()),
        bios_vendor: text(bios.string(4), "a BIOS vendor")?,
        bios_version: text(bios.string(5), "a BIOS version")?,
        bios_date: text(bios.string(8), "a BIOS date")?,
    })
}

fn missing(what: &str) -> BackendError {
    BackendError::MachineIdentity(format!("the SMBIOS table has no {what}"))
}

struct Structure<'a> {
    formatted: &'a [u8],
    strings: &'a [u8],
}

impl Structure<'_> {
    /// The string whose 1-based number is stored at `offset` of the formatted area.
    fn string(&self, offset: usize) -> Option<String> {
        let index = usize::from(*self.formatted.get(offset)?).checked_sub(1)?;
        let text = String::from_utf8_lossy(self.strings.split(|byte| *byte == 0).nth(index)?);
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }
}

/// The first structure of type `kind` (SMBIOS specification 3.x, section 6.1).
fn structure(mut table: &[u8], kind: u8) -> Option<Structure<'_>> {
    loop {
        let length = usize::from(*table.get(1)?);
        if length < 4 {
            return None;
        }
        let formatted = table.get(..length)?;
        let rest = &table[length..];
        let end = rest.windows(2).position(|pair| pair == [0, 0])?;
        if formatted[0] == kind {
            return Some(Structure {
                formatted,
                strings: &rest[..end],
            });
        }
        table = &rest[end + 2..];
    }
}

/// `kern.boottime`, in milliseconds since the Unix epoch.
pub(crate) fn boot_time_unix_ms() -> BackendResult<u64> {
    let mut time = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    let mut size = size_of::<libc::timeval>();
    // SAFETY: the name is NUL-terminated, and time and size describe one writable timeval.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.boottime".as_ptr(),
            (&raw mut time).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 || size != size_of::<libc::timeval>() {
        return Err(BackendError::Deployment(format!(
            "failed to read kern.boottime: {}",
            io::Error::last_os_error()
        )));
    }
    u64::try_from(time.tv_sec)
        .ok()
        .and_then(|seconds| seconds.checked_mul(1000))
        .and_then(|value| value.checked_add(u64::try_from(time.tv_usec / 1000).ok()?))
        .filter(|value| *value != 0)
        .ok_or_else(|| BackendError::Deployment("kern.boottime is out of range".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Vec<u8> {
        let mut table = vec![1, 5, 0, 0, 0, 0, 0];
        table.extend([0, 9, 0, 0, 1, 2, 0, 0, 3]);
        table.extend(b"American Megatrends Inc.\x003802\x0003/15/2018\0\0");
        table.extend([2, 8, 0, 0, 1, 2, 3, 0]);
        table.extend(b"ASUSTeK COMPUTER INC.\0MAXIMUS VIII FORMULA\0Rev 1.xx\0\0");
        table.extend([127, 4, 0, 0, 0, 0]);
        table
    }

    #[test]
    fn smbios_names_are_used_as_they_are_without_opencore() {
        assert_eq!(
            identify(&table(), None, None).unwrap(),
            BoardIdentity {
                manufacturer: "ASUSTeK COMPUTER INC.".into(),
                product: "MAXIMUS VIII FORMULA".into(),
                version: "Rev 1.xx".into(),
                bios_vendor: "American Megatrends Inc.".into(),
                bios_version: "3802".into(),
                bios_date: "03/15/2018".into(),
            }
        );
    }

    #[test]
    fn opencore_names_win_and_the_imitated_versions_are_not_pinned() {
        let board = identify(&table(), Some("ASUS".into()), Some("Z170".into())).unwrap();
        assert_eq!(board.manufacturer, "ASUS");
        assert_eq!(board.product, "Z170");
        assert_eq!(board.bios_version, HIDDEN);
    }

    #[test]
    fn malformed_tables_are_errors() {
        for table in [&[][..], &[0, 3, 0, 0], &[0, 200, 0, 0], &table()[..20]] {
            assert!(matches!(
                identify(table, None, None),
                Err(BackendError::MachineIdentity(_))
            ));
        }
    }

    #[test]
    fn boot_time_is_in_the_past() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        assert!(boot_time_unix_ms().unwrap() < now);
    }
}
