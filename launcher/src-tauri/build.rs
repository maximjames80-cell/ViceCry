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

// The release stamp (`version.json`) the launcher reads beside its
// executable. It is generated here — never hand-written — so the version the
// UI shows always comes from the package that was actually built, and the
// env override VICECRY_BUILD_ID appears as `build_id` exactly as the scripts
// embed it into the binaries. Written next to the built executable so the
// packaging step ships it with the payload.
fn emit_version_stamp() {
    // Cargo.toml's package version is the single source of truth for the
    // shipped release; tauri.conf.json is kept at the same number.
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let build_id = env::var("VICECRY_BUILD_ID")
        .ok()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| "dev".into());
    let stamp = format!(
        "{{\n  \"version\": \"{}\",\n  \"build_id\": \"{}\",\n  \"channel\": \"stable\"\n}}\n",
        plain(&version),
        plain(&build_id),
    );
    // OUT_DIR is <target>/<triple>/<profile>/build/<pkg>-<hash>/out: the
    // profile dir three levels up is where the executable itself lands.
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    if let Some(profile_dir) = out_dir.ancestors().nth(3) {
        let _ = fs::write(profile_dir.join("version.json"), stamp);
    }
}

// A stamp value is constrained to characters that need no JSON escaping.
fn plain(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | ':') { c } else { '_' })
        .collect()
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
    emit_version_stamp();
    emit_shipped_shaders();
    tauri_build::build();
}
