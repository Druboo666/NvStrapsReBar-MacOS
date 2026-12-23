//! What stands in for `nvidia-smi -q -x` on macOS.
//!
//! NVIDIA ships no driver for these GPUs on macOS, and the `nvidia-smi` that comes with the
//! community NVRM driver has no XML output and reports no BAR1 size. That driver does publish the
//! BARs it mapped, in `nvrm-bars`. They are put into the document the shared assessment reads, which
//! compares them with the PCI inventory. Without the driver the PCI inventory is all there is.

use nvstraps_deploy::FirmwareFingerprint;
use nvstraps_macos_helper::registry::Entry;

use super::pci::{self, Location};
use crate::{
    devices::{GpuDevice, enumerate_gpus},
    error::{BackendError, BackendResult},
    resizable_bar::nvidia_smi::NvidiaSmiCapture,
};

struct DriverBar1 {
    location: Location,
    version: String,
    bytes: Option<u64>,
}

pub(crate) fn capture() -> BackendResult<NvidiaSmiCapture> {
    let devices = enumerate_gpus()?;
    let drivers = driver_observations()?;
    // The document is this program's own reading, so the evidence names this program.
    let executable = std::env::current_exe()
        .map_err(|error| BackendError::Deployment(format!("current executable: {error}")))?;
    Ok(NvidiaSmiCapture {
        tool: FirmwareFingerprint::inspect(&executable)?,
        executable,
        xml: document(&devices, &drivers, &local_time()).into_bytes(),
    })
}

fn driver_observations() -> BackendResult<Vec<DriverBar1>> {
    let mut drivers = Vec::new();
    for entry in Entry::matching("NVRM").map_err(BackendError::DeviceInventory)? {
        let Some(gpu) = entry
            .parent()
            .filter(|parent| parent.conforms_to("IOPCIDevice"))
        else {
            continue;
        };
        drivers.push(DriverBar1 {
            location: pci::location(&gpu)?,
            version: entry
                .text("nvrm-kext-version")
                .map_or_else(|| "NVRM".into(), |version| format!("NVRM {version}")),
            bytes: entry.text("nvrm-bars").as_deref().and_then(bar1_bytes),
        });
    }
    Ok(drivers)
}

/// `bar0@0x10:0xde000000+0x1000000 bar1@0x14:0x2fe0000000+0x10000000 ...`
fn bar1_bytes(bars: &str) -> Option<u64> {
    let bar1 = bars
        .split_whitespace()
        .find_map(|bar| bar.strip_prefix("bar1@"))?;
    u64::from_str_radix(bar1.rsplit_once("+0x")?.1, 16)
        .ok()
        .filter(|bytes| *bytes != 0)
}

fn document(devices: &[GpuDevice], drivers: &[DriverBar1], timestamp: &str) -> String {
    let version = drivers
        .first()
        .map_or("no NVIDIA driver loaded", |driver| &driver.version);
    let gpus: String = devices
        .iter()
        .map(|gpu| {
            let driver = drivers.iter().find(|driver| {
                (driver.location.bus, driver.location.device, driver.location.function)
                    == (gpu.bus, gpu.device, gpu.function)
            });
            let bar1 = match driver {
                Some(driver) => driver.bytes,
                None => Some(gpu.current_bar_size).filter(|bytes| *bytes != 0),
            };
            let bar1 = bar1.map_or_else(|| "N/A".into(), |bytes| format!("{bytes} B"));
            format!(
                "<gpu><product_name>{}</product_name>\
                 <pci><pci_bus_id>00000000:{:02X}:{:02X}.{}</pci_bus_id></pci>\
                 <fb_memory_usage><total>N/A</total><used>N/A</used><free>N/A</free></fb_memory_usage>\
                 <bar1_memory_usage><total>{bar1}</total><used>N/A</used><free>N/A</free></bar1_memory_usage></gpu>",
                escape(&gpu.name), gpu.bus, gpu.device, gpu.function,
            )
        })
        .collect();
    format!(
        "<nvidia_smi_log><timestamp>{}</timestamp><driver_version>{}</driver_version>{gpus}</nvidia_smi_log>",
        escape(timestamp),
        escape(version)
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// In the form nvidia-smi prints: `Wed Dec 23 21:57:10 2026`.
fn local_time() -> String {
    let mut buffer = [0_u8; 64];
    // SAFETY: every pointer refers to a live local of the required type, and strftime writes at
    // most the given length.
    let length = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut parts = std::mem::zeroed::<libc::tm>();
        libc::localtime_r(&now, &mut parts);
        libc::strftime(
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            c"%a %b %d %H:%M:%S %Y".as_ptr(),
            &parts,
        )
    };
    String::from_utf8_lossy(&buffer[..length]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resizable_bar::nvidia_smi::{decode_xml, parse_memory_bytes};

    #[test]
    fn bar1_is_read_from_the_drivers_list() {
        let bars = "bar0@0x10:0xde000000+0x1000000 bar1@0x14:0x2fe0000000+0x10000000 bar2@0x1c:0x2ff0000000+0x2000000 ";
        assert_eq!(bar1_bytes(bars), Some(0x1000_0000));
        assert_eq!(bar1_bytes("bar1@0x14:0x0+0x0"), None);
        assert_eq!(bar1_bytes("bar0@0x10:0xde000000+0x1000000"), None);
        assert_eq!(bar1_bytes("bar1@garbage"), None);
    }

    #[test]
    fn the_document_satisfies_the_shared_reader() {
        let gpu = GpuDevice {
            id: "pci-01-00-0".into(),
            name: "NVIDIA <A & B>".into(),
            vendor_id: 0x10de,
            device_id: 0x1e87,
            subsystem_vendor_id: 0,
            subsystem_device_id: 0,
            bus: 1,
            device: 0,
            function: 0,
            bridge: crate::devices::PciBridge {
                vendor_id: 0x8086,
                device_id: 0x1901,
                bus: 0,
                device: 1,
                function: 0,
            },
            bar0_base: 0,
            bar0_top: 0,
            current_bar_size: 0x1000_0000,
            dedicated_video_memory: 0,
            is_turing: true,
            recommended_bar_size_selector: None,
            registry_bar_size_selector: None,
            effective_bar_size_selector: None,
        };
        let driver = |bytes| DriverBar1 {
            location: Location {
                bus: 1,
                device: 0,
                function: 0,
            },
            version: "NVRM 3.4".into(),
            bytes,
        };
        for (drivers, expected) in [
            (vec![], Some(0x1000_0000)),
            (vec![driver(Some(0x2_0000_0000))], Some(0x2_0000_0000)),
            // A driver that does not say must not be papered over with the PCI inventory.
            (vec![driver(None)], None),
        ] {
            let xml = document(std::slice::from_ref(&gpu), &drivers, "now");
            let log = decode_xml(xml.as_bytes()).unwrap();
            assert_eq!(log.gpu[0].product_name, "NVIDIA <A & B>");
            assert_eq!(log.gpu[0].pci.pci_bus_id, "00000000:01:00.0");
            assert_eq!(
                parse_memory_bytes(&log.gpu[0].bar1_memory_usage.total).unwrap(),
                expected
            );
        }
    }
}
