// Shared manifest framework adapted from ka1qux / Clancy.
#[allow(dead_code)]
mod translation_format;
use std::{env, fs, path::PathBuf};
use translation_format as format;

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Watching a nonexistent path makes Cargo rebuild on every invocation.
    // Watch its parent until the first table is generated.
    let tables = if root.join("translation").is_dir() { "translation" } else { "." };
    for input in format::INPUTS.into_iter().chain(["src", tables]) {
        println!("cargo:rerun-if-changed={input}");
    }
    let digest = format::sources_digest(&root).expect("translator sources");
    println!("cargo:rustc-env=VICECRY_SHADER_SOURCES_DIGEST={}", format::hex(&digest));
    let release = env::var("PROFILE").as_deref() == Ok("release")
        && env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-msvc")
        && env::var_os("CARGO_FEATURE_HOST").is_some()
        && env::var_os("CARGO_FEATURE_DIAGNOSTICS").is_none();
    println!("cargo:rustc-env=VICECRY_SHADER_RELEASE={}", u8::from(release));
    let (text, packed, ids) = format::read_directory(&root.join("translation")).unwrap_or_else(|err| {
        // A release build must never embed an empty table: without it the
        // runtime reports "missing or invalid manifest", loses the
        // per-profile output-keyed cache and every shader warm re-translates
        // the whole corpus from zero (a 26k-program cold run on a laptop).
        // Dev builds may fall back to source keys; regenerate the table with
        // REGEN_TABLE=1 cargo test -p vicecry-shader --test regen_table.
        if release {
            panic!("translation table unavailable ({err}); the release cache identity would be dropped. Regenerate: REGEN_TABLE=1 cargo test -p vicecry-shader --test regen_table");
        }
        println!("cargo:warning=translation table unavailable ({err}), using source keys");
        Default::default()
    });
    fs::write(out.join("translation-manifest.txt"), text).unwrap();
    fs::write(out.join("translation-digests.bin"), packed).unwrap();
    fs::write(out.join("translation-ids.bin"), ids).unwrap();
}
