use std::{env, fs, path::PathBuf};

include!("../../crates/vicecry-gpu/src/retired_shaders.rs");

fn emit_shipped_shaders() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let shaders_dir = manifest_dir.join("../../shaders/replace");
    println!("cargo:rerun-if-changed=../../crates/vicecry-gpu/src/retired_shaders.rs");
    println!("cargo:rerun-if-changed={}", shaders_dir.display());

    let mut names: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir(&shaders_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let shipped = match ext.to_ascii_lowercase().as_str() {
                "hlsl" => path.with_extension("dxil"),
                "views" | "interface" | "cbvs" | "srvs" | "tsrvs" | "tuavs" => path,
                _ => continue,
            };
            if let Some(name) = shipped.file_name().and_then(|n| n.to_str()) {
                names.push(name.to_ascii_lowercase());
            }
        }
    }
    names.sort();
    names.dedup();

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let mut code = String::from("pub(crate) const SHIPPED_SHADERS: &[&str] = &[\n");
    for name in &names {
        code.push_str(&format!("    {name:?},\n"));
    }
    code.push_str("];\n");
    code.push_str("pub(crate) const RELEASE_SHADERS: &[&str] = &[\n");
    for name in &names {
        if let Some((stem, _)) = name.rsplit_once('.') && !RETIRED.contains(&stem) {
            code.push_str(&format!("    {name:?},\n"));
        }
    }
    code.push_str("];\n");
    fs::write(out_dir.join("shipped_shaders.rs"), code).unwrap();
}

/// Loads every static import from System32 (`LOAD_LIBRARY_SEARCH_SYSTEM32`),
/// never from the launcher's folder, where game mods may have left their own
/// `winmm.dll` or `dxgi.dll`. Windows applies it before `main`, which limits
/// later loads itself (see src/platform/windows/dll_search.rs).
fn limit_imports_to_system32() {
    let target = |key: &str| env::var(key).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!("cargo:rustc-link-arg-bin=vicecry-launcher=/DEPENDENTLOADFLAG:0x800");
    }
}

/// Writes `version.json` into the profile's release directory (next to the
/// built launcher) so scripts/package_vicecry_release.py can verify version
/// and build ID without running the binary.
fn write_version_stamp() {
    let Ok(out_dir) = env::var("OUT_DIR") else { return };
    // OUT_DIR = target/<triple>/release/build/<pkg>-<hash>/out; three levels
    // up is the profile directory that holds the built executables.
    let out_path = PathBuf::from(&out_dir);
    let Some(profile_dir) = out_path.ancestors().nth(3) else { return };
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let id = env::var("VICECRY_BUILD_ID").unwrap_or_else(|_| "dev".into());
    let stamp = format!(
        "{{\n  \"version\": \"{version}\",\n  \"build_id\": \"{id}\",\n  \"repo\": \"maximjames80-cell/ViceCry\",\n  \"asset\": \"vicecry-win64.zip\"\n}}\n"
    );
    let _ = fs::write(profile_dir.join("version.json"), stamp);
}

fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/icon.png");
    // Release identity checked by scripts/build-release.ps1 (see apps/vicecry/build.rs).
    println!("cargo:rerun-if-env-changed=VICECRY_BUILD_ID");
    let id = env::var("VICECRY_BUILD_ID").ok().filter(|v| !v.is_empty());
    println!("cargo:rustc-env=VICECRY_BUILD_ID={}", id.as_deref().unwrap_or("dev"));
    println!("cargo:rerun-if-env-changed=VICECRY_SOURCE_COMMIT");
    let commit = env::var("VICECRY_SOURCE_COMMIT").unwrap_or_else(|_| "dev".into());
    println!("cargo:rustc-env=VICECRY_SOURCE_COMMIT={commit}");
    emit_shipped_shaders();
    limit_imports_to_system32();
    write_version_stamp();
    tauri_build::build();
}
