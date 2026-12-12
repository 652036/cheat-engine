//! Optional Windows shell metadata. Only use the target SDK already on PATH.
//! Linux, macOS and installations without an SDK use the same runtime icon.
#[path = "assets/window_icon.rs"]
mod window_icon;

use std::{
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/window_icon.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-env-changed=PATH");
    if let Err(error) = windows_resources() {
        println!(
            "cargo:warning=Windows Explorer metadata unavailable ({error}). The runtime icon is still enabled."
        );
    }
}

/// Build scripts run in the package directory. Ignore empty, relative and
/// checkout-local PATH components, including symlinks back into the checkout.
/// Never send file names, compiler flags or project text through a shell.
fn find_sdk(names: &[String]) -> io::Result<(PathBuf, OsString)> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize()?;
    let project = manifest.ancestors().nth(2).unwrap_or(&manifest);
    let outside =
        |p: &Path| p.is_absolute() && p.canonicalize().is_ok_and(|p| !p.starts_with(project));
    let paths = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|dir| outside(dir))
        .collect::<Vec<_>>();
    let program = names
        .iter()
        .flat_map(|name| paths.iter().map(move |dir| dir.join(name)))
        .find(|file| file.is_file() && outside(file))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no target resource compiler on PATH",
            )
        })?;
    let path = env::join_paths(paths).map_err(io::Error::other)?;
    Ok((program, path))
}

fn windows_resources() -> io::Result<()> {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let suffix = env::consts::EXE_SUFFIX;
    let names = if msvc {
        vec![format!("rc{suffix}"), format!("llvm-rc{suffix}")]
    } else {
        let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
            Ok("x86_64") => "x86_64",
            Ok("x86") => "i686",
            Ok("aarch64") => "aarch64",
            _ => return Err(io::Error::other("unsupported resource architecture")),
        };
        let mut choices = vec![format!("{arch}-w64-mingw32-windres{suffix}")];
        if env::var_os("HOST") == env::var_os("TARGET") {
            choices.push(format!("windres{suffix}"));
        }
        choices
    };
    let (tool, path) = find_sdk(&names)?;
    fs::write(out.join("app.ico"), icon_file())?;
    fs::write(out.join("app.rc"), resource_script()?)?;
    let mut command = Command::new(tool);
    command
        .current_dir(&out)
        .env("PATH", path)
        .env("NoDefaultCurrentDirectoryInExePath", "1");
    let artifact = if msvc {
        command.args(["/nologo", "/foapp.res", "app.rc"]);
        "app.res"
    } else {
        command.args(["-i", "app.rc", "-O", "coff", "-o", "app.res.o"]);
        "app.res.o"
    };
    let result = command.output()?;
    if !result.status.success() || !out.join(artifact).is_file() {
        return Err(io::Error::other(format!(
            "resource compiler returned {}",
            result.status
        )));
    }
    let artifact = out.join(artifact);
    let path = artifact
        .to_str()
        .filter(|s| !s.contains(['\n', '\r']))
        .ok_or_else(|| io::Error::other("unsupported build directory name"))?;
    println!("cargo:rustc-link-arg-bin=ce-rs={path}");
    Ok(())
}

fn resource_script() -> io::Result<String> {
    let version = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ];
    if version.iter().any(|part| part.parse::<u16>().is_err()) {
        return Err(io::Error::other("unsupported Windows product version"));
    }
    let description = env!("CARGO_PKG_DESCRIPTION");
    if !description
        .bytes()
        .all(|ch| ch.is_ascii_alphanumeric() || b" ._-".contains(&ch))
    {
        return Err(io::Error::other("unsupported product description"));
    }
    let numeric = version.join(",");
    let label = version.join(".");
    Ok(format!(
        r#"LANGUAGE 9, 1
1 ICON "app.ico"
1 VERSIONINFO
FILEVERSION {numeric},0
PRODUCTVERSION {numeric},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 1
FILESUBTYPE 0
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904B0"
  BEGIN
   VALUE "FileDescription", "{description}\0"
   VALUE "FileVersion", "{label}\0"
   VALUE "InternalName", "ce-rs\0"
   VALUE "OriginalFilename", "ce-rs.exe\0"
   VALUE "ProductName", "Cheat Engine Rust (community fork)\0"
   VALUE "ProductVersion", "{label}\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
"#
    ))
}

// The ICO directory contains one uncompressed 32-bit DIB for each standard
// icon size. DIB rows are bottom-up BGRA followed by a 32-bit aligned mask.
fn icon_file() -> Vec<u8> {
    let sizes = [16u32, 24, 32, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut body = Vec::new();
    for side in sizes {
        let mask_row = side.div_ceil(32) * 4;
        let len = 40 + side * (side * 4 + mask_row);
        let offset = 6 + 16 * sizes.len() as u32 + body.len() as u32;
        ico.extend([side as u8, side as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend(len.to_le_bytes());
        ico.extend(offset.to_le_bytes());
        body.extend(40u32.to_le_bytes());
        body.extend(side.to_le_bytes());
        body.extend((side * 2).to_le_bytes());
        body.extend([1, 0, 32, 0]);
        body.extend([0; 24]);
        let pixels = window_icon::rgba(side);
        let mut mask = vec![0u8; (mask_row * side) as usize];
        for (row, scanline) in pixels.chunks_exact(side as usize * 4).rev().enumerate() {
            for (x, pixel) in scanline.as_chunks::<4>().0.iter().enumerate() {
                body.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
                if pixel[3] == 0 {
                    mask[row * mask_row as usize + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        body.extend(mask);
    }
    ico.extend(body);
    ico
}
