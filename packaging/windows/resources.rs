//! Build-script part of both programs: gives the Windows executables their
//! icon, their version details and a manifest. Included by `build.rs` with
//! `#[path]`; does nothing for other systems.
//!
//! The resources are compiled with windres, which is part of the mingw
//! binutils that the `-gnu` target needs for linking anyway.

use std::path::Path;
use std::process::Command;
use std::{env, fs};

const ICONS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../app/assets/icons");
const ICON_SIZES: [u16; 7] = [16, 24, 32, 48, 64, 128, 256];

/// Windows 10 and 11, sharp on every screen, paths beyond 260 characters,
/// and dialogs in the current style.
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#;

/// Links the resources into `exe`. Explorer and the task manager show
/// `description` as the program's name.
pub fn embed(exe: &str, description: &str) {
    println!("cargo::rerun-if-changed={ICONS}");
    println!("cargo::rerun-if-changed={}/../../packaging/windows/resources.rs", env!("CARGO_MANIFEST_DIR"));
    if var("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }
    if var("CARGO_CFG_TARGET_ENV") != "gnu" {
        println!("cargo::warning={exe} has no icon and version details: only the -gnu targets embed them");
        return;
    }
    let out = var("OUT_DIR");
    let dir = Path::new(&out);
    fs::write(dir.join("edict.ico"), icon()).expect("the icon is written");
    fs::write(dir.join("edict.manifest"), MANIFEST).expect("the manifest is written");
    fs::write(dir.join("edict.rc"), script(exe, description)).expect("the resource script is written");
    let windres = if var("HOST").contains("windows") {
        "windres".to_owned()
    } else {
        format!("{}-w64-mingw32-windres", var("CARGO_CFG_TARGET_ARCH"))
    };
    let status = Command::new(&windres)
        .args(["edict.rc", "resources.o"])
        .current_dir(dir)
        .status()
        .unwrap_or_else(|e| panic!("{windres} (mingw binutils) can't be started: {e}"));
    assert!(status.success(), "{windres} failed");
    println!("cargo::rustc-link-arg-bins={}", dir.join("resources.o").display());
}

fn var(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("cargo sets {name}"))
}

/// The icon's PNGs in one .ico file.
fn icon() -> Vec<u8> {
    let images = ICON_SIZES.map(|size| {
        let path = format!("{ICONS}/edict-{size}.png");
        fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    });
    let count = ICON_SIZES.len() as u16;
    let mut out: Vec<u8> = [0, 1, count].iter().flat_map(|n: &u16| n.to_le_bytes()).collect();
    let mut offset = 6 + 16 * u32::from(count);
    for (size, png) in ICON_SIZES.iter().zip(&images) {
        // 256 is written as 0.
        let side = (size % 256) as u8;
        let length = png.len() as u32;
        out.extend([side, side, 0, 0, 1, 0, 32, 0]);
        out.extend(length.to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += length;
    }
    out.extend(images.concat());
    out
}

fn script(exe: &str, description: &str) -> String {
    let version = var("CARGO_PKG_VERSION");
    let numbers = ["MAJOR", "MINOR", "PATCH"].map(|part| var(&format!("CARGO_PKG_VERSION_{part}"))).join(",");
    // 24 is RT_MANIFEST; 0x409 and 1200 are US English in UTF-16.
    format!(
        r#"1 ICON "edict.ico"
1 24 "edict.manifest"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "ProductName", "Edict"
      VALUE "FileDescription", "{description}"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "{exe}.exe"
      VALUE "InternalName", "{exe}"
      VALUE "LegalCopyright", "Free software under the GNU General Public License"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    )
}
