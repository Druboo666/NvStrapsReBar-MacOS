import { execFileSync } from "node:child_process";

const tracked = execFileSync("git", ["ls-files", "-z"], {
  encoding: "utf8",
}).split("\0").filter(Boolean);

const nativeSource = /\.(?:c|cc|cpp|cxx|h|hh|hpp|hxx|ixx)$/i;
const forbiddenPaths = new Set([
  ".clangd",
  "compile_commands.template.json",
  ".github/workflows/ReBarDxe.yml",
  ".github/workflows/buildffs.bat",
  ".github/workflows/buildffs.sh",
  "tools/uuidconv.py",
]);
// The macOS terminal utility for the original v0.3 driver, whose settings format this app does not
// write (docs/MACOS.md). It is built on its own and never linked into the app or the UEFI driver.
const macosV03Utility = (path) =>
  path === "ReBarState/CMakeLists.txt" ||
  path.startsWith("ReBarState/macos/") ||
  ["DeviceRegistry.c", "include/DeviceRegistry.h", "include/LocalAppConfig.h"].some(
    (name) => path === `ReBarDxe/${name}`,
  );
const violations = tracked.filter(
  (path) =>
    !macosV03Utility(path) &&
    (nativeSource.test(path) ||
      path.startsWith("ReBarDxe/") ||
      path.startsWith("ReBarState/") ||
      forbiddenPaths.has(path)),
);

if (violations.length !== 0) {
  process.stderr.write(
    `RIIR gate rejected superseded native/tooling files:\n${violations
      .map((path) => `- ${path}`)
      .join("\n")}\n`,
  );
  process.exit(1);
}

process.stdout.write(
  `RIIR gate passed: ${tracked.length} tracked files contain no C/C++ runtime or EDK2 build path outside the macOS v0.3 utility.\n`,
);
