//! One-shot regeneration of the translation table after the ViceCry rebrand.
//!
//! The release manifest binds (a) the translator source digest, (b) each
//! profile's settings text — which embeds the managed switch names — and
//! (c) blake3 signatures under the crate's own domain strings. The rebrand
//! renamed the switch names and the domain strings, so the shipped table no
//! longer validates and the runtime would silently drop it. This test rewrites
//! the header against the CURRENT tree: same profile settings values, same
//! per-program digest rows, new names, new signatures, new sources digest.
//! Gated behind REGEN_TABLE so normal test runs never rewrite the tree.

use vicecry_shader::emit::key::*;
use std::{fs, path::Path};

/// The renamed managed-switch prefixes, longest first.
const RENAMES: [(&[u8], &[u8]); 3] = [
    (b"LARP_", b"VICECRY_"),
    (b"Larp_", b"Vicecry_"),
    (b"larp_", b"vicecry_"),
];

/// Rewrites every length-prefixed switch name in an encoded settings blob.
/// An entry is a `u64` little-endian length followed by exactly that many
/// bytes; the switch names are the only `larp`-prefixed spans in the blob.
fn patch_names(blob: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(blob.len() + 64);
    let mut i = 0;
    while i < blob.len() {
        // A plausible length prefix: 8 bytes, value inside 4..=96, followed
        // by that many printable-ASCII name bytes starting with a prefix.
        if i + 8 <= blob.len() {
            let len = u64::from_le_bytes(blob[i..i + 8].try_into().unwrap()) as usize;
            if (4..=96).contains(&len)
                && i + 8 + len <= blob.len()
                && blob[i + 8..i + 8 + len].iter().all(|b| b.is_ascii_graphic())
            {
                let name = &blob[i + 8..i + 8 + len];
                let mut hit: Option<(&'static [u8], &'static [u8])> = None;
                for pair in RENAMES {
                    if name.starts_with(pair.0) {
                        hit = Some(pair);
                        break;
                    }
                }
                if let Some((from, to)) = hit {
                    let mut renamed = to.to_vec();
                    renamed.extend_from_slice(&name[from.len()..]);
                    out.extend_from_slice(&(renamed.len() as u64).to_le_bytes());
                    out.extend_from_slice(&renamed);
                    i += 8 + len;
                    continue;
                }
            }
        }
        out.push(blob[i]);
        i += 1;
    }
    out
}

#[test]
fn regenerate_table() {
    if std::env::var_os("REGEN_TABLE").is_none() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("translation");
    let manifest_path = dir.join("manifest.txt");
    let old = fs::read_to_string(&manifest_path).expect("manifest.txt");
    let (header_old, _) = old.rsplit_once("table ").expect("table line");
    let mut programs = None;
    let mut lines = Vec::new();
    for line in header_old.lines() {
        if let Some(rest) = line.strip_prefix(&format!("profile ")) {
            // `profile <name> <sig> settings=1 data=<hex>`
            let (head, settings) = rest.split_once(" settings=1 data=").expect("settings");
            let name = head.split_once(' ').expect("signature").0;
            let hex_text = settings;
            let bytes = (0..hex_text.len() / 2)
                .map(|k| u8::from_str_radix(&hex_text[k * 2..k * 2 + 2], 16).unwrap())
                .collect::<Vec<u8>>();
            let patched = patch_names(&bytes);
            let patched_hex = hex(&patched);
            let new_settings = format!("settings=1 data={patched_hex}");
            let signature = signature_of_text(&new_settings);
            lines.push(format!("profile {name} {} {new_settings}", hex(&signature)));
        } else if let Some(count) = line.strip_prefix("programs ") {
            programs = Some(count.to_string());
        }
    }
    let sources = SOURCES_DIGEST;
    let mut header = format!("format 1\nsources {sources}\n");
    header.push_str(&lines.join("\n"));
    header.push('\n');
    header.push_str(&format!("programs {}\n", programs.expect("programs line")));

    let files = PROFILES
        .iter()
        .map(|p| fs::read_to_string(dir.join(format!("{p}.digests"))).expect("digests"))
        .collect::<Vec<String>>();
    let (text, packed, ids) = assemble(&header, &files).expect("assemble");
    // Round-trip: the parse gate must hold for the new table.
    Manifest::parse(&text, &packed, &ids).expect("parse");
    fs::write(manifest_path, text).expect("write");
    println!("translation table regenerated for build {sources}");
}

/// `hash_text` over the exact settings line, mirroring the parser's check.
fn signature_of_text(settings: &str) -> [u8; 16] {
    hash_text(settings)[..16].try_into().unwrap()
}
