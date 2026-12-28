//! Release selection is repeated at install time. The UI supplies a tag, never URLs.
use super::*;
use serde::de::DeserializeOwned;

// v0.4.15 introduced the shared launcher/core build stamp.
const FIRST_PAIRED_BUILD: &str = "0.4.15";

pub(super) fn stable(tag: &str) -> Option<SemVer> {
    let version = parse_semver(tag)?;
    (tag == format!("v{}.{}.{}", version.major, version.minor, version.patch)).then_some(version)
}

/// Parse a GitHub release tag used by `maximjames80-cell/ViceCry` (`v1.3.1`,
/// `1.3.1`, `ViceCry1.3.0`, `ViceCry-1.3.0`, `vicecry-v1.3.0`) into a stable
/// SemVer while rejecting whitespace, path traversal, pre-release suffixes,
/// build metadata, and leading zeros.
pub(super) fn parse_release_tag(tag: &str) -> Option<SemVer> {
    if tag.is_empty() || tag != tag.trim() || tag.contains(['/', '\\', '?', '#', ' ']) {
        return None;
    }
    let body = tag
        .strip_prefix("ViceCry-")
        .or_else(|| tag.strip_prefix("vicecry-"))
        .or_else(|| tag.strip_prefix("ViceCry"))
        .or_else(|| tag.strip_prefix("vicecry"))
        .unwrap_or(tag);
    let core = body
        .strip_prefix('v')
        .or_else(|| body.strip_prefix('V'))
        .unwrap_or(body);
    if core.contains('-') || core.contains('+') {
        return None;
    }
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    for p in &parts {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if p.len() > 1 && p.starts_with('0') {
            return None;
        }
    }
    Some(SemVer {
        major: parts[0].parse().ok()?,
        minor: parts[1].parse().ok()?,
        patch: parts[2].parse().ok()?,
        pre: String::new(),
    })
}

fn rollback_version(tag: &str) -> Result<SemVer> {
    let version = stable(tag).context("Choose a stable release tag such as v0.6.2")?;
    ensure!(
        version >= parse_semver(FIRST_PAIRED_BUILD).unwrap()
            && version < parse_semver(CURRENT_VERSION).context("Invalid launcher version")?,
        "Choose an older ViceCry release from v{FIRST_PAIRED_BUILD} onward"
    );
    Ok(version)
}

pub(super) fn response_text(response: reqwest::blocking::Response, limit: u64) -> Result<String> {
    ensure!(allowed_response_url(response.url()), "Unexpected release host");
    let mut text = String::new();
    response.take(limit + 1).read_to_string(&mut text)?;
    ensure!(
        text.len() as u64 <= limit,
        "Release response exceeds size limit"
    );
    Ok(text)
}

fn fetch<T: DeserializeOwned>(source: Source, suffix: &str) -> Result<T> {
    let client = http_client(Duration::from_secs(20))?;
    let mut request = client.get(format!("{}{suffix}", source.api()));
    request = request
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    let name = source.name();
    let response = request
        .send()
        .with_context(|| format!("Checking {name} for releases"))?;
    ensure!(
        response.status().is_success(),
        "{name} returned HTTP {}",
        response.status()
    );
    serde_json::from_str(&response_text(response, 8 * 1024 * 1024)?)
        .with_context(|| format!("Parsing {name} release metadata"))
}

fn find_asset<'a>(release: &'a GitHubRelease, page: &str, tag: &str, name: &str) -> Result<Option<&'a GitHubAsset>> {
    let mut matches = release
        .assets
        .iter()
        .filter(|a| a.name.eq_ignore_ascii_case(name));
    let Some(file) = matches.next() else {
        return Ok(None);
    };
    ensure!(
        matches.next().is_none() && file.name == name,
        "Ambiguous release asset {name}"
    );
    ensure!(
        file.browser_download_url == format!("{page}/download/{tag}/{name}"),
        "Unexpected {name} URL for {tag}"
    );
    Ok(Some(file))
}

fn info(source: Source, release: GitHubRelease, requested: Option<&str>) -> Result<UpdateInfo> {
    let tag = release.tag_name.as_str();
    let version = if requested.is_some() {
        stable(tag).context("Expected a canonical stable release tag")?
    } else {
        parse_release_tag(tag).context("Expected a stable release tag")?
    };
    ensure!(
        !release.draft && !release.prerelease,
        "Expected a stable release"
    );
    if let Some(expected) = requested {
        ensure!(
            tag == expected,
            "Requested {expected}, but {} returned {tag}",
            source.name()
        );
    }
    let page = source.page();
    let release_url = format!("{page}/tag/{tag}");
    ensure!(release.html_url == release_url, "Unexpected release page");
    let zip = find_asset(&release, &page, tag, ASSET_NAME)?
        .with_context(|| format!("{tag} is missing {ASSET_NAME}"))?;
    let sums = find_asset(&release, &page, tag, CHECKSUMS_NAME)?
        .with_context(|| format!("{tag} is missing {CHECKSUMS_NAME}"))?;
    let setup = find_asset(&release, &page, tag, SETUP_ASSET_NAME)?;
    ensure!(
        (1..=MAX_RELEASE_ZIP).contains(&zip.size) && (1..=65536).contains(&sums.size),
        "Invalid release asset size"
    );
    if let Some(s) = setup {
        ensure!((1..=MAX_RELEASE_ZIP).contains(&s.size), "Invalid installer asset size");
    }
    let latest_version = format!("{}.{}.{}", version.major, version.minor, version.patch);
    let tag_owned = tag.to_owned();
    let asset_url = Some(zip.browser_download_url.clone());
    let asset_size = Some(zip.size);
    let setup_url = setup.map(|s| s.browser_download_url.clone());
    let setup_size = setup.map(|s| s.size);
    let checksums_url = Some(sums.browser_download_url.clone());
    Ok(UpdateInfo {
        current_version: CURRENT_VERSION.to_owned(),
        update_available: is_newer(CURRENT_VERSION, &latest_version),
        latest_version,
        tag: tag_owned.clone(),
        release_name: release
            .name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(tag_owned),
        release_url,
        notes: release.body.unwrap_or_default(),
        asset_url,
        asset_size,
        setup_url,
        setup_size,
        checksums_url,
        install_mode: detect_install_mode().to_owned(),
        source: source.name().to_owned(),
    })
}

/// Extract a release tag from a GitHub `/releases/latest` redirect URL
/// (`https://github.com/maximjames80-cell/ViceCry/releases/tag/<tag>`).
pub(super) fn tag_from_release_url(url: &Url, page: &str) -> Option<String> {
    let prefix = format!("{page}/tag/");
    let rest = url.as_str().strip_prefix(&prefix)?;
    let tag = rest.split(['?', '#']).next()?;
    parse_release_tag(tag)?;
    Some(tag.to_owned())
}

/// Parse downloadable asset names from GitHub's `/releases/expanded_assets/<tag>`
/// HTML fragment without consuming GitHub REST API quota.
pub(super) fn parse_expanded_assets(html: &str, page: &str, tag: &str) -> Vec<String> {
    let marker = format!("/releases/download/{tag}/");
    let mut found = Vec::new();
    let mut search = html;
    while let Some(pos) = search.find(&marker) {
        let after = &search[pos + marker.len()..];
        let end = after
            .find(|c: char| matches!(c, '"' | '\'' | '?' | '#' | '<' | '>' | ' ' | '\n' | '\r' | '\t'))
            .unwrap_or(after.len());
        let name = &after[..end];
        if !name.is_empty() && !name.contains('/') && !found.iter().any(|n| n == name) {
            let full = format!("{page}/download/{tag}/{name}");
            if allowed_update_url(&full) {
                found.push(name.to_owned());
            }
        }
        search = &after[end..];
    }
    found
}

/// Extract plain-text release notes from a GitHub release HTML page.
pub(super) fn extract_release_notes(html: &str) -> String {
    let Some(idx) = html.find("class=\"markdown-body") else {
        return String::new();
    };
    let rest = &html[idx..];
    let Some(gt) = rest.find('>') else {
        return String::new();
    };
    let body = &rest[gt + 1..];
    let end = body.find("</div>").unwrap_or(body.len().min(16_384));
    let mut out = String::new();
    let mut in_tag = false;
    for ch in body[..end].chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                if !out.ends_with('\n') {
                    out.push(' ');
                }
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(2000)
        .collect()
}

/// Zero-API-quota fallback via GitHub's web releases pages when `api.github.com`
/// is rate-limited (HTTP 403/429) or unreachable.
pub(super) fn release_web(requested_tag: Option<&str>) -> Result<UpdateInfo> {
    let source = Source::Mirror;
    let page = source.page();
    let client = http_client(Duration::from_secs(20))?;
    let (tag, release_url, notes) = if let Some(expected) = requested_tag {
        ensure!(parse_release_tag(expected).is_some(), "Invalid release tag");
        let url = format!("{page}/tag/{expected}");
        let resp = client.get(&url).send().with_context(|| format!("Fetching {url}"))?;
        ensure!(resp.status().is_success(), "GitHub release page returned HTTP {}", resp.status());
        let html = response_text(resp, 2 * 1024 * 1024).unwrap_or_default();
        (expected.to_owned(), url, extract_release_notes(&html))
    } else {
        let latest_url = format!("{page}/latest");
        let resp = client.get(&latest_url).send().with_context(|| "Fetching latest GitHub release page")?;
        ensure!(resp.status().is_success(), "GitHub releases/latest returned HTTP {}", resp.status());
        let final_url = resp.url().clone();
        let tag = tag_from_release_url(&final_url, &page)
            .with_context(|| format!("Could not determine latest release tag from {final_url}"))?;
        let html = response_text(resp, 2 * 1024 * 1024).unwrap_or_default();
        let notes = extract_release_notes(&html);
        (tag.clone(), format!("{page}/tag/{tag}"), notes)
    };
    let version = parse_release_tag(&tag).context("Unexpected release tag format")?;
    let expanded_url = format!("{page}/expanded_assets/{tag}");
    let exp_resp = client.get(&expanded_url).send().with_context(|| format!("Fetching assets for {tag}"))?;
    ensure!(exp_resp.status().is_success(), "GitHub assets page returned HTTP {}", exp_resp.status());
    let exp_html = response_text(exp_resp, 512 * 1024)?;
    let assets = parse_expanded_assets(&exp_html, &page, &tag);
    let has = |name: &str| assets.iter().any(|a| a.eq_ignore_ascii_case(name));
    ensure!(has(ASSET_NAME), "{tag} is missing {ASSET_NAME}");
    ensure!(has(CHECKSUMS_NAME), "{tag} is missing {CHECKSUMS_NAME}");
    let asset_url = format!("{page}/download/{tag}/{ASSET_NAME}");
    let checksums_url = format!("{page}/download/{tag}/{CHECKSUMS_NAME}");
    let setup_url = has(SETUP_ASSET_NAME).then(|| format!("{page}/download/{tag}/{SETUP_ASSET_NAME}"));
    let latest_version = format!("{}.{}.{}", version.major, version.minor, version.patch);
    Ok(UpdateInfo {
        current_version: CURRENT_VERSION.to_owned(),
        update_available: is_newer(CURRENT_VERSION, &latest_version),
        latest_version,
        tag: tag.clone(),
        release_name: tag,
        release_url,
        notes,
        asset_url: Some(asset_url),
        asset_size: None,
        setup_url,
        setup_size: None,
        checksums_url: Some(checksums_url),
        install_mode: detect_install_mode().to_owned(),
        source: source.name().to_owned(),
    })
}

pub(super) fn release(source: Source, tag: Option<&str>) -> Result<UpdateInfo> {
    if source == Source::Mirror {
        return release_web(tag);
    }
    let suffix = match tag {
        Some(tag) => {
            ensure!(stable(tag).is_some(), "Invalid release tag");
            format!("/tags/{tag}")
        }
        None => "/latest".to_owned(),
    };
    info(source, fetch(source, &suffix)?, tag)
}

pub(super) fn rollback(tag: &str) -> Result<UpdateInfo> {
    rollback_version(tag)?;
    release(Source::GitHub, Some(tag)).or_else(|github| {
        release(Source::Mirror, Some(tag)).map_err(|mirror| {
            anyhow!("Could not verify {tag}. GitHub: {github:#}. Mirror: {mirror:#}")
        })
    })
}

fn eligible(source: Source, releases: Vec<GitHubRelease>) -> Vec<UpdateInfo> {
    let mut versions = std::collections::BTreeMap::new();
    for release in releases {
        if let Ok(version) = rollback_version(&release.tag_name)
            && let Ok(info) = info(source, release, None)
        {
            versions.entry(version).or_insert(info);
        }
    }
    versions.into_values().rev().collect()
}

fn list(source: Source) -> Result<Vec<UpdateInfo>> {
    let suffix = "?per_page=100";
    let fetch_source = if source == Source::Mirror { Source::GitHub } else { source };
    Ok(eligible(fetch_source, fetch(fetch_source, suffix)?))
}

pub fn previous_releases() -> Result<Vec<UpdateInfo>> {
    list(Source::GitHub).or_else(|github| {
        list(Source::Mirror).map_err(|mirror| {
            anyhow!("Could not list releases. GitHub: {github:#}. Mirror: {mirror:#}")
        })
    })
}

// The checksum authenticates the ZIP against the release metadata. Check the
// actual payload as well to catch mislabelled or mixed release artifacts.
pub(super) fn build_stamp(exe: &[u8]) -> Result<&[u8]> {
    ensure!(exe.starts_with(b"MZ"), "Not a ViceCry executable");
    let mut stamp = None;
    for (offset, _) in exe.iter().enumerate().filter(|(_, b)| **b == b'V') {
        let Some(id) = exe[offset..]
            .strip_prefix(b"VICECRY-BUILD-ID:")
            .and_then(|tail| tail.get(..28))
        else {
            continue;
        };
        if id[..12].iter().all(u8::is_ascii_hexdigit)
            && id[12] == b'-'
            && id[13..27].iter().all(u8::is_ascii_digit)
            && id[27] == b';'
        {
            ensure!(
                stamp.is_none_or(|prev| prev == id),
                "Conflicting ViceCry build IDs"
            );
            stamp = Some(id);
        }
    }
    stamp.context("Missing ViceCry build ID")
}

// A suffix alone does not prove this is a self-update artifact. The runner
// also carries a build ID, so require the launcher's config filename as well.
pub(super) fn launcher_backup(bytes: &[u8]) -> bool {
    const CONFIG: &[u8] = b"launcher-config.json";
    build_stamp(bytes).is_ok() && bytes.windows(CONFIG.len()).any(|word| word == CONFIG)
}

pub(super) fn verify_pair(tag: &str, core: &[u8], launcher: &[u8]) -> Result<()> {
    let version = rollback_version(tag)?;
    ensure!(
        build_stamp(core)? == build_stamp(launcher)?,
        "Launcher and runner builds do not match"
    );
    // Tauri writes both file and product versions in VS_FIXEDFILEINFO.
    // Include its resource key and padding to avoid matching a stray DWORD.
    let ms =
        u32::from(u16::try_from(version.major)?) << 16 | u32::from(u16::try_from(version.minor)?);
    let ls = u32::from(u16::try_from(version.patch)?) << 16;
    let fixed: Vec<u8> = [0xfeef04bd, 0x10000, ms, ls, ms, ls]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let key = b"V\0S\0_\0V\0E\0R\0S\0I\0O\0N\0_\0I\0N\0F\0O\0\0\0\0\0";
    ensure!(
        launcher.iter().enumerate().any(|(i, byte)| *byte == 0xbd
            && launcher[..i].ends_with(key)
            && launcher[i..].starts_with(&fixed)),
        "Downloaded launcher does not report version {tag}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(source: Source, tag: &str) -> GitHubRelease {
        GitHubRelease {
            tag_name: tag.into(),
            name: None,
            body: None,
            html_url: format!("{}/tag/{tag}", source.page()),
            draft: false,
            prerelease: false,
            assets: [ASSET_NAME, CHECKSUMS_NAME]
                .map(|name| GitHubAsset {
                    name: name.into(),
                    size: 42,
                    browser_download_url: format!("{}/download/{tag}/{name}", source.page()),
                })
                .into(),
        }
    }

    #[test]
    fn accepts_only_canonical_paired_older_versions() {
        for tag in [
            "0.5.0",
            "v0.5",
            "v00.5.0",
            "V0.5.0",
            "v0.5.0 ",
            "v0.5.0/../",
            "v0.5.0+local",
            "v0.5.1-beta",
            "v0.4.14",
            "v999.0.0",
            &format!("v{CURRENT_VERSION}"),
        ] {
            assert!(rollback_version(tag).is_err(), "{tag}");
        }
        assert!(rollback_version("v0.4.15").is_ok());
    }

    #[test]
    fn history_excludes_incomplete_drafts_and_duplicates_and_sorts_numerically() {
        let source = Source::GitHub;
        let mut input: Vec<_> = [
            "v0.4.15", "v0.5.0", "v0.4.15", "v0.4.10", "v0.5.1", "v0.5.2", "v0.5.3", "v0.5.4",
        ]
        .map(|tag| fixture(source, tag))
        .into();
        input[4].draft = true;
        input[5].prerelease = true;
        input[6].assets.pop();
        input[7].assets.remove(0);
        assert_eq!(
            eligible(source, input)
                .into_iter()
                .map(|i| i.latest_version)
                .collect::<Vec<_>>(),
            ["0.5.0", "0.4.15"]
        );
    }

    #[test]
    fn release_tag_parser_accepts_repo_conventions_and_rejects_unsafe_tags() {
        for (raw, expected) in [
            ("v1.3.1", (1, 3, 1)),
            ("V1.3.1", (1, 3, 1)),
            ("1.3.1", (1, 3, 1)),
            ("ViceCry1.3.0", (1, 3, 0)),
            ("ViceCry-1.2.0", (1, 2, 0)),
            ("vicecry-v1.0.6", (1, 0, 6)),
        ] {
            let parsed = parse_release_tag(raw).unwrap_or_else(|| panic!("expected valid tag: {raw}"));
            assert_eq!((parsed.major, parsed.minor, parsed.patch), expected);
        }
        for bad in ["", " v1.3.1", "v1.3.1 ", "v1.3", "v01.3.1", "v1.3.1-beta.1", "v1.3.1+build", "v1.3.1/../", "ViceCry"] {
            assert!(parse_release_tag(bad).is_none(), "expected rejected tag: {bad:?}");
        }
    }

    #[test]
    fn expanded_assets_and_release_url_parse_all_release_artifacts() {
        let page = Source::GitHub.page();
        let latest = Url::parse(&format!("{page}/tag/v1.4.0")).unwrap();
        assert_eq!(tag_from_release_url(&latest, &page).as_deref(), Some("v1.4.0"));
        let html = r#"
          <a href="/maximjames80-cell/ViceCry/releases/download/v1.4.0/SHA256SUMS.txt">SHA256SUMS.txt</a>
          <a href="/maximjames80-cell/ViceCry/releases/download/v1.4.0/ViceCrySetup.exe">ViceCrySetup.exe</a>
          <a href="/maximjames80-cell/ViceCry/releases/download/v1.4.0/vicecry-win64.zip">vicecry-win64.zip</a>
          <a href="/maximjames80-cell/ViceCry/releases/download/v1.4.0/ViceCrySetup.exe">duplicate</a>
        "#;
        assert_eq!(
            parse_expanded_assets(html, &page, "v1.4.0"),
            ["SHA256SUMS.txt", "ViceCrySetup.exe", "vicecry-win64.zip"]
        );
        let page_html = r#"<div data-pjax="true" class="markdown-body my-3"><h3>Highlights</h3><p>Faster &amp; smoother!</p></div>"#;
        assert_eq!(extract_release_notes(page_html), "Highlights Faster & smoother!");
    }

    #[test]
    fn info_exposes_setup_exe_when_present_and_keeps_zip_required() {
        let mut release = fixture(Source::GitHub, "v1.4.0");
        release.assets.push(GitHubAsset {
            name: SETUP_ASSET_NAME.into(),
            size: 123456,
            browser_download_url: format!("{}/download/v1.4.0/{SETUP_ASSET_NAME}", Source::GitHub.page()),
        });
        let parsed = info(Source::GitHub, release, None).unwrap();
        assert_eq!(parsed.tag, "v1.4.0");
        assert_eq!(parsed.latest_version, "1.4.0");
        assert_eq!(parsed.setup_size, Some(123456));
        assert!(parsed.setup_url.as_deref().unwrap().ends_with("/ViceCrySetup.exe"));
        assert!(parsed.asset_url.as_deref().unwrap().ends_with("/vicecry-win64.zip"));
    }

    #[test]
    fn mirror_must_match_requested_tag_and_all_urls() {
        let mirror = Source::Mirror;
        let tag = "v0.5.0";
        assert!(info(mirror, fixture(mirror, tag), Some(tag)).is_ok());
        assert!(info(mirror, fixture(mirror, tag), Some("v0.5.1")).is_err());
        let mut bad = fixture(mirror, tag);
        bad.assets[1].browser_download_url = fixture(Source::GitHub, tag)
            .assets
            .remove(1)
            .browser_download_url;
        assert!(info(mirror, bad, Some(tag)).is_err());
        let mut dup = fixture(mirror, tag);
        dup.assets.push(fixture(mirror, tag).assets.remove(0));
        assert!(info(mirror, dup, Some(tag)).is_err());
    }

    #[test]
    fn launcher_must_match_tag_and_core_stamp() {
        let core = b"MZ...VICECRY-BUILD-ID:123456789abc-20261212000000;";
        let mut exe = core.to_vec();
        for c in "VS_VERSION_INFO\0\0".encode_utf16() {
            exe.extend(c.to_le_bytes());
        }
        for word in [0xfeef04bdu32, 0x10000, 5, 0, 5, 0] {
            exe.extend(word.to_le_bytes());
        }
        verify_pair("v0.5.0", core, &exe).unwrap();
        assert!(verify_pair("v0.5.1", core, &exe).is_err());
        exe[20] = b'f';
        assert!(verify_pair("v0.5.0", core, &exe).is_err());
        assert!(build_stamp(b"MZ...VICECRY-BUILD-ID:dev;").is_err());
    }

    #[test]
    fn missing_or_null_title_and_notes_use_the_release_tag() {
        for nullable in [false, true] {
            let mut json = serde_json::json!({
                "tag_name":"v0.5.0", "draft":false, "prerelease":false,
                "html_url":"https://github.com/maximjames80-cell/ViceCry/releases/tag/v0.5.0"
            });
            if nullable {
                json["name"] = serde_json::Value::Null;
                json["body"] = serde_json::Value::Null;
            }
            let mut release: GitHubRelease = serde_json::from_value(json).unwrap();
            release.assets = fixture(Source::GitHub, "v0.5.0").assets;
            let result = info(Source::GitHub, release, None).unwrap();
            assert_eq!(result.release_name, "v0.5.0");
            assert_eq!(result.notes, "");
        }
    }

    #[test]
    #[ignore = "Live read-only request to both release hosts"]
    fn official_history_and_mirror_tags_are_usable() {
        for source in [Source::GitHub, Source::Mirror] {
            let history = list(source).unwrap();
            let first = history.first().expect("no eligible versions");
            let tag = format!("v{}", first.latest_version);
            let exact = release(source, Some(&tag)).unwrap();
            assert_eq!(first.asset_url, exact.asset_url);
            assert_eq!(first.checksums_url, exact.checksums_url);
            assert_eq!(first.asset_size, exact.asset_size);
            println!("{source:?}: {} releases through {tag}", history.len());
        }
    }
}
