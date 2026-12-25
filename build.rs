#[cfg(target_os = "windows")]
use std::path::Path;
use std::{env, fs, path::PathBuf};

#[cfg(target_os = "windows")]
fn find_rc_exe() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("WindowsSdkVerBinPath") {
        let candidate = PathBuf::from(dir).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let (Some(dir), Some(version)) = (
        env::var_os("WindowsSdkDir"),
        env::var_os("WindowsSDKVersion"),
    ) {
        let candidate = PathBuf::from(dir)
            .join("bin")
            .join(version)
            .join("x64")
            .join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(candidate) = env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|dir| dir.join("rc.exe"))
            .find(|candidate| candidate.is_file())
    }) {
        return Some(candidate);
    }

    // Fallback for GitHub Actions windows-latest, where the SDK env vars are not
    // set in the build script environment: search Program Files for versioned
    // Windows Kits bin directories, newest version first.
    let mut candidates: Vec<(Vec<u32>, PathBuf)> = Vec::new();
    for key in ["ProgramFiles(x86)", "ProgramFiles"] {
        let Some(program_files) = env::var_os(key) else {
            continue;
        };
        let bin = PathBuf::from(program_files)
            .join("Windows Kits")
            .join("10")
            .join("bin");
        let Ok(entries) = fs::read_dir(&bin) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let version: Option<Vec<u32>> = name
                .split('.')
                .map(|part| part.parse::<u32>().ok())
                .collect();
            if let Some(version) = version.filter(|v| !v.is_empty()) {
                candidates.push((version, entry.path().join("x64").join("rc.exe")));
            }
        }
    }
    candidates.sort_by(|(a, _), (b, _)| b.cmp(a));
    candidates
        .into_iter()
        .find(|(_, candidate)| candidate.is_file())
        .map(|(_, candidate)| candidate)
}

#[cfg(target_os = "windows")]
fn backslash(path: &Path) -> String {
    path.display().to_string().replace('/', "\\")
}

#[cfg(target_os = "windows")]
fn forward_slash(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

#[cfg(target_os = "windows")]
fn windows_resources(manifest: &Path, out: &Path) {
    let manifest_input = manifest.join("assets/windows/rkroki.manifest");
    println!("cargo:rerun-if-changed={}", manifest_input.display());
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest_input.display()
    );

    let icon = manifest.join("assets/rkroki.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let mut numeric = [0u16; 3];
    for (slot, part) in numeric.iter_mut().zip(
        version
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .take(3),
    ) {
        *slot = part.parse().unwrap_or(0);
    }
    let rc = out.join("rkroki.rc");
    let res = out.join("rkroki.res");
    let content = format!(
        "1 ICON \"{}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION {},{},{},0\n\
         PRODUCTVERSION {},{},{},0\n\
         BEGIN\n\
             BLOCK \"StringFileInfo\"\n\
             BEGIN\n\
                 BLOCK \"040904b0\"\n\
                 BEGIN\n\
                     VALUE \"FileDescription\", \"Local PlantUML renderer and Kroki-style HTTP service\"\n\
                     VALUE \"FileVersion\", \"{version}\"\n\
                     VALUE \"InternalName\", \"rkroki\"\n\
                     VALUE \"OriginalFilename\", \"rkroki.exe\"\n\
                     VALUE \"ProductName\", \"rkroki\"\n\
                     VALUE \"ProductVersion\", \"{version}\"\n\
                 END\n\
             END\n\
             BLOCK \"VarFileInfo\"\n\
             BEGIN\n\
                 VALUE \"Translation\", 0x409, 1200\n\
             END\n\
         END\n",
        // rc.exe treats backslashes inside .rc string literals as escape sequences,
        // so the ICON path must use forward slashes.
        forward_slash(&icon),
        numeric[0],
        numeric[1],
        numeric[2],
        numeric[0],
        numeric[1],
        numeric[2],
    );
    fs::write(&rc, content).expect("write OUT_DIR/rkroki.rc");

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=rc.exe not found; rkroki.exe will have no version info or icon");
        return;
    };
    match std::process::Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/fo")
        .arg(backslash(&res))
        .arg(backslash(&rc))
        .output()
    {
        Ok(output) if output.status.success() => {
            println!("cargo:rustc-link-arg-bins={}", backslash(&res));
        }
        Ok(output) => {
            for stream in [&output.stdout, &output.stderr] {
                for line in String::from_utf8_lossy(stream).lines() {
                    let line = line.trim();
                    if !line.is_empty() {
                        println!("cargo:warning=rc.exe: {line}");
                    }
                }
            }
            println!("cargo:warning=rc.exe failed; rkroki.exe will have no version info or icon");
        }
        Err(err) => {
            println!(
                "cargo:warning=rc.exe failed: {err}; rkroki.exe will have no version info or icon"
            );
        }
    }
}

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    #[cfg(target_os = "windows")]
    windows_resources(&manifest, &out);
    let source = manifest.join("assets/stdlib.zip");
    let target = out.join("stdlib.zip");
    let bytes = if source.is_file() {
        fs::read(&source).expect("read assets/stdlib.zip")
    } else {
        // Valid empty ZIP (end-of-central-directory record only).
        let mut empty = [0u8; 22];
        empty[..4].copy_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        empty.to_vec()
    };
    fs::write(&target, bytes).expect("write OUT_DIR/stdlib.zip");
    println!("cargo:rerun-if-changed=assets/stdlib.zip");
    println!("cargo:rerun-if-changed=assets");
}
