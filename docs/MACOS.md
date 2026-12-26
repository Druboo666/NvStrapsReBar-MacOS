# macOS support

The macOS backend is `src-tauri/src/macos`, beside the Windows code and `src-tauri/src/linux`. The
screens, the BIOS file injection and the settings format are the shared code.

## Where the data comes from

| Data | Source |
| --- | --- |
| GPUs, bridges, BAR0 | `IOPCIDevice` entries: `reg`, `assigned-addresses`, `IODeviceMemory` |
| Current BAR size | The largest range in `IODeviceMemory`, because a graphics driver can resize BAR1 after the firmware assigned it |
| The NVIDIA driver's view of BAR1 | `nvrm-bars` of the community NVRM driver |
| EFI variables | `IODeviceTree:/options`, as Apple's `nvram` command does |
| Board and BIOS | The SMBIOS table; under OpenCore, its `oem-vendor` and `oem-board` variables |
| Boot time | `kern.boottime` |

**BAR1.** The shared assessment expects `nvidia-smi -q -x`. The `nvidia-smi` that comes with NVRM has
no XML output and reports a BAR1 total of 0, so the app does not run it. It writes the same document
from `nvrm-bars` and compares it with the PCI inventory. When the two disagree the size is reported as
unknown. Without a driver, the PCI inventory alone is used, and the driver version says so.

**Board identity.** Under OpenCore, macOS sees the SMBIOS of an imitated Mac. If OpenCore publishes the
real board (`ExposeSensitiveData` bit 3), the app uses that name and shows the BIOS version as "Not
visible from macOS". It does not fall back to the imitated version, which changes with OpenCore
updates and would make a saved machine profile look like another PC. The consequence is that the
app cannot notice a BIOS version change on such a machine.

## Saving

The app never runs as root. The first save, or *Grant administrator rights*, opens the macOS password
dialog and starts `nvstraps-rebar-macos-helper` as root. The helper speaks the Linux helper's protocol
and uses its validation: it writes only the NvStrapsReBar configuration variable, only bytes the app's own
encoder produces, and reads the value back. It can also set the standard `OsIndications` bit that
opens BIOS setup at the next start. It ends with the app.

Before each write the app stores the previous value in
`~/Library/Application Support/io.github.nvstrapsrebar.desktop/nvram-backups`.

- The helper is started with `AuthorizationExecuteWithPrivileges`. Apple deprecated it in favour of
  `SMAppService`, which needs a Developer ID signature. It is looked up at run time, so a macOS
  release without it makes saving report an error instead of stopping the app from starting.
- Like any helper inside an app bundle, it is as safe as the folder the app is in. Keep the app in
  `/Applications`.
- A successful readback shows that macOS took the value. It does not prove that the bootloader and
  firmware keep it over a restart; the app's check after the restart does.

## Restarting

The app asks System Events to restart, which is the Apple menu's Restart. macOS asks once for permission
to control System Events. If the restart is refused, a pending request for BIOS setup is taken back.

## The UEFI driver in the bundle

`scripts/prepare-macos.mjs` takes `NvStrapsReBar.ffs` out of a NvStrapsReBar-Tauri release and checks
its SHA-256. Building it here gives other bytes with another compiler version. When merging a newer
upstream version, update the release and the hash in that script together.

## What has been tested

On an ASUS MAXIMUS VIII FORMULA with an RTX 2080, OpenCore and macOS 26.6: the PCI inventory, both
EFI variables, the driver status of the current boot, the BAR size and the board identity were read
correctly, and the packaged app showed them.

That PC had settings the driver skipped after a BIOS setup change. They stay stored as on, so upstream
v1.1.28 shows no Save button for them; here BAR Settings offers to save them again unchanged, which
makes the driver record the current BIOS setup at the next boot. Saving them that way through the
password dialog and restarting took BAR1 from 256 MiB to 8 GiB.

Not yet tested on hardware: the app's own restart buttons, and a BIOS file prepared on macOS and flashed. The helper's protocol, its error paths and the parsers have unit tests.

The hardware checks only read:

```sh
cargo test -p nvstraps-rebar -- --ignored --nocapture current_machine
cargo test -p nvstraps-macos-helper -- --ignored --nocapture
```

The browser preview shows the macOS wording with `?os=macos`. macOS uses the `linux` texts of
`src/i18n-catalog.ts` with its own name in place of Linux.
