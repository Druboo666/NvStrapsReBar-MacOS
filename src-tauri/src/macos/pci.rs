use nvstraps_core::registry::{NVIDIA_VENDOR_ID, automatic_bar_size, is_turing, registry_bar_size};
use nvstraps_macos_helper::registry::Entry;

use crate::{
    devices::{GpuDevice, PciBridge},
    error::{BackendError, BackendResult},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Location {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

fn failure(reason: impl std::fmt::Display) -> BackendError {
    BackendError::DeviceInventory(reason.to_string())
}

fn property(entry: &Entry, name: &str) -> BackendResult<Vec<u8>> {
    entry
        .data(name)
        .map_err(failure)?
        .ok_or_else(|| failure(format!("a PCI device has no {name} property")))
}

fn number(entry: &Entry, name: &str) -> BackendResult<u32> {
    <[u8; 4]>::try_from(property(entry, name)?.as_slice())
        .map(u32::from_le_bytes)
        .map_err(|_| failure(format!("the PCI property {name} is malformed")))
}

fn id(entry: &Entry, name: &str) -> BackendResult<u16> {
    u16::try_from(number(entry, name)?)
        .map_err(|_| failure(format!("the PCI property {name} is out of range")))
}

pub(super) fn location(entry: &Entry) -> BackendResult<Location> {
    parse_location(&property(entry, "reg")?)
}

/// The first `reg` cell names the configuration space: `npt000ss bbbbbbbb dddddfff rrrrrrrr`.
fn parse_location(reg: &[u8]) -> BackendResult<Location> {
    let address = reg
        .first_chunk::<4>()
        .map(|bytes| u32::from_le_bytes(*bytes))
        .filter(|address| address & 0x0300_00ff == 0)
        .ok_or_else(|| failure("the PCI property reg is malformed"))?;
    Ok(unpack_location(address))
}

fn unpack_location(address: u32) -> Location {
    Location {
        bus: (address >> 16) as u8,
        device: (address >> 11) as u8 & 0x1f,
        function: (address >> 8) as u8 & 7,
    }
}

/// BAR0 (first and last address) and the largest BAR, in bytes.
///
/// `assigned-addresses` is what the firmware assigned. A graphics driver can resize BAR1 later,
/// which only `IODeviceMemory` shows, so sizes come from there when the device has it.
fn memory_resources(
    assigned: &[u8],
    location: Location,
    current: &[(u64, u64)],
) -> BackendResult<(u64, u64, u64)> {
    let malformed = || failure("the PCI property assigned-addresses is malformed");
    let (cells, rest) = assigned.as_chunks::<20>();
    if !rest.is_empty() {
        return Err(malformed());
    }
    let (mut bar0, mut largest) = (None, 0);
    for cell in cells {
        let word = |index: usize| {
            u64::from(u32::from_le_bytes([
                cell[index * 4],
                cell[index * 4 + 1],
                cell[index * 4 + 2],
                cell[index * 4 + 3],
            ]))
        };
        let high = word(0) as u32;
        if unpack_location(high) != location {
            return Err(malformed());
        }
        let register = high & 0xff;
        // Space codes 2 and 3 are 32-bit and 64-bit memory; 0x30 is the expansion ROM.
        if !matches!(high >> 24 & 3, 2 | 3) || !(0x10..=0x24).contains(&register) {
            continue;
        }
        let base = word(1) << 32 | word(2);
        let size = word(3) << 32 | word(4);
        largest = largest.max(size);
        if register == 0x10 && base != 0 && size != 0 && bar0.replace((base, size)).is_some() {
            return Err(malformed());
        }
    }
    let Some((base, mut size)) = bar0 else {
        return Ok((0, 0, largest));
    };
    if !current.is_empty() {
        // Without BAR0 among them the two properties describe different states of the device.
        size = current
            .iter()
            .find_map(|(address, length)| (*address == base).then_some(*length))
            .ok_or_else(|| {
                failure("BAR0 in IODeviceMemory differs from the address the firmware assigned")
            })?;
        largest = current.iter().map(|(_, length)| *length).max().unwrap_or(0);
    }
    let top = base.checked_add(size - 1).ok_or_else(malformed)?;
    Ok((base, top, largest))
}

/// The nearest PCI device above `entry`, which for an endpoint is the bridge it sits behind.
fn parent_bridge(entry: &Entry) -> BackendResult<PciBridge> {
    let mut current = entry.parent();
    while let Some(parent) = current {
        if parent.conforms_to("IOPCIDevice") {
            if number(&parent, "class-code")? >> 8 != 0x0604 {
                break;
            }
            let location = location(&parent)?;
            return Ok(PciBridge {
                vendor_id: id(&parent, "vendor-id")?,
                device_id: id(&parent, "device-id")?,
                bus: location.bus,
                device: location.device,
                function: location.function,
            });
        }
        current = parent.parent();
    }
    Err(failure("GPU has no parent PCI bridge"))
}

pub(crate) fn enumerate_gpus() -> BackendResult<Vec<GpuDevice>> {
    let mut devices = Vec::new();
    for entry in Entry::matching("IOPCIDevice").map_err(failure)? {
        let vendor_id = id(&entry, "vendor-id")?;
        if vendor_id != NVIDIA_VENDOR_ID || number(&entry, "class-code")? >> 16 != 0x03 {
            continue;
        }
        let device_id = id(&entry, "device-id")?;
        let location = location(&entry)?;
        let assigned = entry
            .data("assigned-addresses")
            .map_err(failure)?
            .unwrap_or_default();
        let (bar0_base, bar0_top, current_bar_size) =
            memory_resources(&assigned, location, &entry.memory_ranges())?;
        let Location {
            bus,
            device,
            function,
        } = location;
        devices.push(GpuDevice {
            id: format!("pci-{bus:02x}-{device:02x}-{function}"),
            name: gpu_name(entry.text("model"), vendor_id, device_id),
            vendor_id,
            device_id,
            subsystem_vendor_id: id(&entry, "subsystem-vendor-id")?,
            subsystem_device_id: id(&entry, "subsystem-id")?,
            bus,
            device,
            function,
            bridge: parent_bridge(&entry)?,
            bar0_base,
            bar0_top,
            current_bar_size,
            // As on Linux: no backend consumer needs it.
            dedicated_video_memory: 0,
            is_turing: is_turing(device_id),
            recommended_bar_size_selector: automatic_bar_size(device_id),
            registry_bar_size_selector: registry_bar_size(device_id),
            effective_bar_size_selector: None,
        });
    }
    devices.sort_by_key(|gpu| (gpu.bus, gpu.device, gpu.function));
    // The configuration format names a GPU by bus address only.
    if devices.windows(2).any(|pair| pair[0].id == pair[1].id) {
        return Err(failure("two GPUs have the same PCI bus address"));
    }
    Ok(devices)
}

/// `model` comes from the bootloader or the graphics driver and is free text.
fn gpu_name(model: Option<String>, vendor: u16, device: u16) -> String {
    match model.map(|name| name.replace(char::is_control, " ")) {
        Some(name) if name.starts_with("NVIDIA") => name,
        Some(name) => format!("NVIDIA {name}"),
        None => format!("NVIDIA GPU {vendor:04X}:{device:04X}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GPU: Location = Location {
        bus: 1,
        device: 0,
        function: 0,
    };

    fn cell(high: u32, base: u64, size: u64) -> Vec<u8> {
        [
            high,
            (base >> 32) as u32,
            base as u32,
            (size >> 32) as u32,
            size as u32,
        ]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect()
    }

    /// Captured from an RTX 2080 behind an Intel Skylake root port, macOS 26.
    fn assigned() -> Vec<u8> {
        [
            cell(0x8201_0010, 0xde00_0000, 0x100_0000),
            cell(0xc201_0014, 0x2f_e000_0000, 0x1000_0000),
            cell(0xc201_001c, 0x2f_f000_0000, 0x200_0000),
            cell(0x8101_0024, 0xe000, 0x80),
            cell(0x8201_0030, 0xdf00_0000, 0x8_0000),
        ]
        .concat()
    }

    #[test]
    fn locations_unpack_and_reject_other_registers() {
        assert_eq!(parse_location(&0x0001_0000_u32.to_le_bytes()).unwrap(), GPU);
        assert_eq!(
            parse_location(&0x00ff_ff00_u32.to_le_bytes()).unwrap(),
            Location {
                bus: 255,
                device: 31,
                function: 7
            }
        );
        assert!(parse_location(&0x0001_0010_u32.to_le_bytes()).is_err());
        assert!(parse_location(&[0, 0]).is_err());
    }

    #[test]
    fn firmware_assignment_is_used_without_a_driver() {
        assert_eq!(
            memory_resources(&assigned(), GPU, &[]).unwrap(),
            (0xde00_0000, 0xdeff_ffff, 0x1000_0000)
        );
        assert_eq!(memory_resources(&[], GPU, &[]).unwrap(), (0, 0, 0));
    }

    #[test]
    fn a_bar1_resized_after_boot_is_reported_at_its_current_size() {
        let current = [(0xde00_0000, 0x100_0000), (0x2e_0000_0000, 0x2_0000_0000)];
        assert_eq!(
            memory_resources(&assigned(), GPU, &current).unwrap(),
            (0xde00_0000, 0xdeff_ffff, 0x2_0000_0000)
        );
    }

    #[test]
    fn contradictory_or_malformed_resources_are_errors() {
        assert!(memory_resources(&assigned(), GPU, &[(0xdd00_0000, 0x100_0000)]).is_err());
        assert!(memory_resources(&assigned()[1..], GPU, &[]).is_err());
        assert!(memory_resources(&assigned(), Location { bus: 2, ..GPU }, &[]).is_err());
        let twice = [assigned(), assigned()].concat();
        assert!(memory_resources(&twice, GPU, &[]).is_err());
    }

    #[test]
    fn names_always_carry_the_maker() {
        assert_eq!(
            gpu_name(Some("GeForce RTX 2080".into()), 0x10de, 0x1e87),
            "NVIDIA GeForce RTX 2080"
        );
        assert_eq!(
            gpu_name(Some("NVIDIA GeForce RTX 2080".into()), 0x10de, 0x1e87),
            "NVIDIA GeForce RTX 2080"
        );
        assert_eq!(gpu_name(None, 0x10de, 0x1e87), "NVIDIA GPU 10DE:1E87");
    }
}
