import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// Puts the two files the macOS bundle carries where src-tauri/tauri.macos.conf.json names them:
// the root helper and the UEFI driver. The driver is the file of the matching NvStrapsReBar-Tauri
// release, byte for byte: another compiler version gives another binary, and what users flash into
// a motherboard should be the one people have already run.

const target = "x86_64-apple-darwin";
const release = {
  url: "https://github.com/115dkk/NvStrapsReBar-Tauri/releases/download/v1.1.28/NvStrapsReBar-windows-x64.zip",
  driverSha256: "1a21df453c38df1a1c6641ef2a97bed73b9adbfc224b5ca2a9c90c830fde8c8c",
};
const driver = "target/macos-driver/NvStrapsReBar.ffs";
const helper = "target/macos-helper/nvstraps-rebar-macos-helper";

if (process.platform !== "darwin") throw new Error("The macOS bundle can only be prepared on macOS");

const matches = (bytes) => createHash("sha256").update(bytes).digest("hex") === release.driverSha256;
if (!existsSync(driver) || !matches(readFileSync(driver))) {
  const folder = mkdtempSync(join(tmpdir(), "nvstraps-driver-"));
  try {
    const archive = join(folder, "release.zip");
    execFileSync("/usr/bin/curl", ["--fail", "--location", "--silent", "--show-error", "--proto", "=https", "--output", archive, release.url], { stdio: "inherit" });
    const bytes = execFileSync("/usr/bin/unzip", ["-p", archive, "NvStrapsReBar.ffs"], { maxBuffer: 16 * 1024 * 1024 });
    if (!matches(bytes)) throw new Error(`The UEFI driver in ${release.url} does not have the expected SHA-256`);
    mkdirSync("target/macos-driver", { recursive: true });
    writeFileSync(driver, bytes);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

const environment = { ...process.env, MACOSX_DEPLOYMENT_TARGET: "13.0" };
execFileSync("cargo", ["build", "--release", "--target", target, "-p", "nvstraps-macos-helper"], { stdio: "inherit", env: environment });
mkdirSync("target/macos-helper", { recursive: true });
copyFileSync(`target/${target}/release/nvstraps-rebar-macos-helper`, `${helper}-${target}`);
