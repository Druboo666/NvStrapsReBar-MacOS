# NvStrapsReBar for macOS

**Resizable BAR for NVIDIA Turing GPUs (GTX 1600 / RTX 2000), set up from macOS.**

This is the [NvStrapsReBar-Tauri](https://github.com/115dkk/NvStrapsReBar-Tauri) app with a macOS
backend, on top of [HighDelay/NvStrapsReBar-MacOS](https://github.com/HighDelay/NvStrapsReBar-MacOS).
It adds the NvStrapsReBar UEFI driver to your motherboard's BIOS file, edits that driver's settings
and shows the BAR size your GPU has now. You do not need to start Windows or Linux for any of it.

![The macOS app's home screen: Resizable BAR is on, RTX 2080, 8 GiB](docs/macos/home-on.jpg)

![BAR Settings in the macOS app, offering to turn expansion back on](docs/macos/bar-settings.jpg)

## What works on macOS

| | |
| --- | --- |
| Prepare a BIOS file with the driver, with checks, recovery questions and an export to USB | Yes |
| Show the GPU, the current BAR size and the board | Yes, without a password |
| BAR Settings: automatic sizes, per-GPU sizes and exclusions, motherboard-side limit, settings files | Yes; loading and saving them asks for an administrator's password |
| Current BAR size | Yes, from the IORegistry, checked against the NVRM driver when it is loaded |
| Restart, and restart into BIOS setup | Yes, where the firmware offers it |
| Per-game switches | No. They edit profiles of NVIDIA's Windows driver |
| The route that leaves the BIOS alone (external EFI) | No. It is Windows-only upstream too |

[docs/MACOS.md](docs/MACOS.md) says how each part works and what has been tested.

## Requirements

- An Intel Mac or Hackintosh with macOS 13 or later, started through UEFI. Apple Silicon has no
  NVIDIA PCI GPU to configure.
- A GTX 1600 or RTX 2000 GPU.
- **Above 4G Decoding** on and **CSM** off in BIOS setup.
- The official BIOS file for your exact board, and a flash and a recovery route that work.
- With OpenCore: NVRAM writes must reach the firmware. To let the app show your real board instead
  of the Mac it imitates, set bit 3 of `Misc > Security > ExposeSensitiveData`.

A bad BIOS flash can leave a board unbootable. Continue only when you know your recovery route works.

## Which tool for which driver

The settings format changed after the original driver's v0.3, so the tool has to match the driver in
your BIOS:

| Driver in the BIOS | Tool |
| --- | --- |
| NvStrapsReBar-Tauri 1.x, or the original from v0.4 | This app |
| The original v0.3 | The [terminal utility](ReBarState/macos/README.md) in `ReBarState/macos` |

The terminal utility refuses settings in the newer format rather than misread them.

## Build

You need Apple's Command Line Tools, Node.js 24 or later and stable Rust.

```sh
npm ci
npm run tauri build
```

The app and disk image are written below `target/release/bundle`. The build downloads the UEFI driver
of the matching NvStrapsReBar-Tauri release and checks its SHA-256, so the file you flash is the one
published there. The app is signed ad hoc and not notarized: on another Mac, allow it once in
System Settings > Privacy & Security.

```sh
npm run check                                # frontend
cargo test -p nvstraps-rebar -p nvstraps-macos-helper
sh ReBarState/macos/build.sh --test          # v0.3 terminal utility
```

Only the macOS app is built and tested here; get the Windows and Linux apps from
[NvStrapsReBar-Tauri](https://github.com/115dkk/NvStrapsReBar-Tauri/releases/latest).

## Before changing hardware

Save your settings to a file (BAR Settings has a button for it), turn the expansion off, save and
shut down, and only then swap or move cards. The driver finds the GPU by addresses that move when the
hardware changes. It also sits out a boot after BIOS setup settings change; save the settings again
after such a change.

## Credits and license

[terminatorul/NvStrapsReBar](https://github.com/terminatorul/NvStrapsReBar) is the original driver and
tool, based on [xCuri0/ReBarUEFI](https://github.com/xCuri0/ReBarUEFI) and
[envytools](https://github.com/envytools/envytools).
[115dkk/NvStrapsReBar-Tauri](https://github.com/115dkk/NvStrapsReBar-Tauri) is the Rust driver and the
app. [HighDelay/NvStrapsReBar-MacOS](https://github.com/HighDelay/NvStrapsReBar-MacOS) is the macOS
terminal utility. [MIT license](LICENSE).
