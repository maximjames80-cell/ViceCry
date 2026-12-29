//! Release selection is repeated at install time. The UI supplies a tag, never URLs.
use super::*;
use serde::de::DeserializeOwned;

// v0.4.15 introduced the shared launcher/core build stamp.
const FIRST_PAIRED_BUILD: &str = "0.4.15";

pub(super) fn stable(tag: &str) -> Option<SemVer> {
    let version = parse_semver(tag)?;
    (tag == format!("v{}.{}.{}", version.major, version.minor, version.patch)).then_some(version)
}

/// Pre-release identifiers that mark a tag as a pre-release rather than an
/// edition name. `v1.3.2-beta`, `v1.3.2-rc.1`, `v1.3.2beta2` stay pre-releases.
const PRERELEASE_WORDS: &[&str] = &[
    "alpha", "beta", "rc", "pre", "preview", "dev", "nightly", "canary", "snapshot",
];

fn is_prerelease_suffix(suffix: &str) -> bool {
    let word: String = suffix
        .trim_start_matches(['-', '_', '.', ' '])
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_lowercase();
    PRERELEASE_WORDS.contains(&word.as_str())
}

/// Edition names may only contain plain word characters, so a tag can never
/// smuggle a path, query or fragment into a release URL.
fn valid_edition(suffix: &str) -> bool {
    let name = suffix.trim_start_matches(['-', '_', '.', ' ']);
    !name.is_empty()
        && name.len() <= 48
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
        && name.chars().any(|c| c.is_ascii_alphabetic())
}

fn parse_number(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if part.len() > 1 && part.starts_with('0') {
        return None;
    }
    part.parse().ok()
}

/// Parse a GitHub release tag used by `maximjames80-cell/ViceCry` into a stable
/// SemVer. Accepts `v1.3.2`, `1.3.2`, `ViceCry1.3.0`, `ViceCry-1.3.0`,
/// `vicecry-v1.3.0`, and edition suffixes such as `v1.3.1Silvester`,
/// `v1.3.1Christmas`, `v1.3.2-silvester` or `v1.3.2 Silvester Edition`.
/// An edition name is not a pre-release; real pre-release markers (`-beta`,
/// `-rc.1`, `beta2`) are still rejected, as are path traversal, queries,
/// build metadata and leading zeros.
pub(super) fn parse_release_tag(tag: &str) -> Option<SemVer> {
    if tag.is_empty() || tag.len() > 96 || tag != tag.trim() {
        return None;
    }
    if tag.contains(['/', '\\', '?', '#', '%', '&', '=', ':', '"', '\'', '<', '>'])
        || tag.chars().any(char::is_control)
    {
        return None;
    }
    let lower = tag.to_ascii_lowercase();
    let body = if lower.starts_with("vicecry") {
        tag["vicecry".len()..].strip_prefix('-').unwrap_or(&tag["vicecry".len()..])
    } else {
        tag
    };
    let core = body
        .strip_prefix('v')
        .or_else(|| body.strip_prefix('V'))
        .unwrap_or(body);
    if core.contains('+') {
        return None;
    }
    // Leading `MAJOR.MINOR.PATCH`, then an optional edition suffix.
    let bytes = core.as_bytes();
    let mut end = 0;
    let mut dots = 0;
    while end < bytes.len() && (bytes[end].is_ascii_digit() || (bytes[end] == b'.' && dots < 2)) {
        if bytes[end] == b'.' {
            dots += 1;
        }
        end += 1;
    }
    let (numbers, suffix) = core.split_at(end);
    let parts: Vec<&str> = numbers.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let major = parse_number(parts[0])?;
    let minor = parse_number(parts[1])?;
    let patch = parse_number(parts[2])?;
    if !suffix.is_empty() {
        // A fourth numeric component (`1.3.2.4`) is not an edition.
        if suffix.starts_with('.') && suffix[1..].starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        if is_prerelease_suffix(suffix) || !valid_edition(suffix) {
            return None;
        }
    }
    Some(SemVer {
        major,
        minor,
        patch,
        pre: String::new(),
    })
}

/// Percent-decode a tag taken from a URL path (`v1.3.2%20Silvester` -> `v1.3.2 Silvester`).
fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = raw.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Percent-encode a tag for use in a URL path.
pub(super) fn encode_tag(tag: &str) -> String {
    let mut out = String::new();
    for b in tag.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn version_string(version: &SemVer) -> String {
    format!("{}.{}.{}", version.major, version.minor, version.patch)
}

fn rollback_version(tag: &str) -> Result<SemVer> {
    let version = parse_release_tag(tag).context("Choose a stable release tag such as v0.6.2")?;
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

/// Turns an HTTP error from GitHub into a message that says what to do, in
/// English and German.
pub(super) fn http_status_error(name: &str, response: &reqwest::blocking::Response) -> anyhow::Error {
    let status = response.status();
    if status.as_u16() == 429 {
        return anyhow!(
            "{name} returned HTTP {status}: GitHub rate limit reached, please try again later. / GitHub-Ratenlimit erreicht, bitte später erneut versuchen."
        );
    }
    if status.as_u16() == 403 {
        return anyhow!(
            "{name} returned HTTP 403: access denied or GitHub rate limit reached, please try again later. / Zugriff verweigert oder GitHub-Ratenlimit erreicht, bitte später erneut versuchen."
        );
    }
    if status.as_u16() == 404 {
        return anyhow!("{name} returned HTTP 404: release not found. / Release nicht gefunden.");
    }
    anyhow!("{name} returned HTTP {status}")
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
        .with_context(|| format!("Checking {name} for releases / {name} auf Releases prüfen fehlgeschlagen"))?;
    if !response.status().is_success() {
        return Err(http_status_error(name, &response));
    }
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
    let encoded = encode_tag(tag);
    let url = percent_decode(&file.browser_download_url).unwrap_or_else(|| file.browser_download_url.clone());
    ensure!(
        url == format!("{page}/download/{tag}/{name}")
            || file.browser_download_url == format!("{page}/download/{encoded}/{name}"),
        "Unexpected {name} URL for {tag}"
    );
    Ok(Some(file))
}

fn info(source: Source, release: GitHubRelease, requested: Option<&str>) -> Result<UpdateInfo> {
    let tag = release.tag_name.as_str();
    let version = parse_release_tag(tag).with_context(|| {
        format!("Expected a stable release tag, got {tag:?} / Erwartet wurde ein stabiles Release-Tag, erhalten: {tag:?}")
    })?;
    ensure!(
        !release.draft && !release.prerelease,
        "Expected a stable release"
    );
    if let Some(expected) = requested {
        // The UI may ask for `v1.3.1` while the published tag of that version
        // carries an edition name (`v1.3.1Silvester`).
        let same_version = parse_release_tag(expected) == Some(version.clone());
        ensure!(
            tag == expected || same_version,
            "Requested {expected}, but {} returned {tag}",
            source.name()
        );
    }
    let page = source.page();
    let encoded = encode_tag(tag);
    let release_url = format!("{page}/tag/{tag}");
    let html = percent_decode(&release.html_url).unwrap_or_else(|| release.html_url.clone());
    ensure!(
        html == release_url || release.html_url == format!("{page}/tag/{encoded}"),
        "Unexpected release page"
    );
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
    let tag = percent_decode(tag)?;
    parse_release_tag(&tag)?;
    Some(tag)
}

/// Parse downloadable asset names from GitHub's `/releases/expanded_assets/<tag>`
/// HTML fragment without consuming GitHub REST API quota.
pub(super) fn parse_expanded_assets(html: &str, page: &str, tag: &str) -> Vec<String> {
    let mut found = parse_expanded_assets_with(html, page, &format!("/releases/download/{tag}/"));
    if found.is_empty() && encode_tag(tag) != tag {
        found = parse_expanded_assets_with(html, page, &format!("/releases/download/{}/", encode_tag(tag)));
    }
    found
}

fn parse_expanded_assets_with(html: &str, page: &str, marker: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut search = html;
    while let Some(pos) = search.find(&marker) {
        let after = &search[pos + marker.len()..];
        let end = after
            .find(|c: char| matches!(c, '"' | '\'' | '?' | '#' | '<' | '>' | ' ' | '\n' | '\r' | '\t'))
            .unwrap_or(after.len());
        let name = &after[..end];
        if !name.is_empty() && !name.contains('/') && !found.iter().any(|n| n == name) {
            let full = format!("{page}/download/tag/{name}");
            if name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
                && allowed_update_url(&full) {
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
        let url = format!("{page}/tag/{}", encode_tag(expected));
        let resp = client.get(&url).send().with_context(|| format!("Fetching {url}"))?;
        if !resp.status().is_success() {
            return Err(http_status_error("GitHub Web", &resp));
        }
        let html = response_text(resp, 2 * 1024 * 1024).unwrap_or_default();
        (expected.to_owned(), url, extract_release_notes(&html))
    } else {
        let latest_url = format!("{page}/latest");
        let resp = client.get(&latest_url).send().with_context(|| "Fetching latest GitHub release page")?;
        if !resp.status().is_success() {
            return Err(http_status_error("GitHub Web", &resp));
        }
        let final_url = resp.url().clone();
        let tag = tag_from_release_url(&final_url, &page)
            .with_context(|| format!("Could not determine latest release tag from {final_url}"))?;
        let html = response_text(resp, 2 * 1024 * 1024).unwrap_or_default();
        let notes = extract_release_notes(&html);
        (tag.clone(), format!("{page}/tag/{tag}"), notes)
    };
    let version = parse_release_tag(&tag).context("Unexpected release tag format")?;
    let expanded_url = format!("{page}/expanded_assets/{}", encode_tag(&tag));
    let exp_resp = client.get(&expanded_url).send().with_context(|| format!("Fetching assets for {tag}"))?;
    if !exp_resp.status().is_success() {
        return Err(http_status_error("GitHub Web", &exp_resp));
    }
    let exp_html = response_text(exp_resp, 512 * 1024)?;
    let assets = parse_expanded_assets(&exp_html, &page, &tag);
    let has = |name: &str| assets.iter().any(|a| a.eq_ignore_ascii_case(name));
    ensure!(has(ASSET_NAME), "{tag} is missing {ASSET_NAME}");
    ensure!(has(CHECKSUMS_NAME), "{tag} is missing {CHECKSUMS_NAME}");
    let asset_url = format!("{page}/download/{}/{ASSET_NAME}", encode_tag(&tag));
    let checksums_url = format!("{page}/download/{}/{CHECKSUMS_NAME}", encode_tag(&tag));
    let setup_url = has(SETUP_ASSET_NAME).then(|| format!("{page}/download/{}/{SETUP_ASSET_NAME}", encode_tag(&tag)));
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

/// Look up one published tag. When the caller names only a version
/// (`v1.3.1`) and no release carries exactly that tag, fall back to the
/// release of the same version whose tag has an edition suffix.
fn release_exact(source: Source, tag: &str) -> Result<UpdateInfo> {
    if source == Source::Mirror {
        return release_web(Some(tag));
    }
    info(source, fetch(source, &format!("/tags/{}", encode_tag(tag)))?, Some(tag))
}

fn release_by_version(source: Source, version: &SemVer) -> Result<UpdateInfo> {
    let releases = list_all(source)?;
    releases
        .into_iter()
        .find(|info| parse_release_tag(&info.tag).as_ref() == Some(version))
        .with_context(|| format!("No release for version {}", version_string(version)))
}

pub(super) fn release(source: Source, tag: Option<&str>) -> Result<UpdateInfo> {
    let Some(tag) = tag else {
        if source == Source::Mirror {
            return release_web(None);
        }
        return info(source, fetch(source, "/latest")?, None);
    };
    let wanted = parse_release_tag(tag).context("Invalid release tag / Ungültiges Release-Tag")?;
    match release_exact(source, tag) {
        Ok(found) => Ok(found),
        Err(exact) => {
            // Only a plain version request may resolve to an edition tag.
            let plain = tag == format!("v{}", version_string(&wanted)) || tag == version_string(&wanted);
            if !plain {
                return Err(exact);
            }
            release_by_version(source, &wanted).map_err(|by_version| {
                anyhow!("{exact:#}; {by_version:#}")
            })
        }
    }
}

pub(super) fn rollback(tag: &str) -> Result<UpdateInfo> {
    rollback_version(tag)?;
    release(Source::GitHub, Some(tag)).or_else(|github| {
        release(Source::Mirror, Some(tag)).map_err(|mirror| {
            anyhow!("Could not verify {tag}. GitHub: {github:#}. Retry: {mirror:#} / Version {tag} konnte nicht geprüft werden.")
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

/// Every published, parseable release (including the current and newer ones),
/// newest first, one entry per version.
fn all_versions(source: Source, releases: Vec<GitHubRelease>) -> Vec<UpdateInfo> {
    let mut versions = std::collections::BTreeMap::new();
    for release in releases {
        if let Some(version) = parse_release_tag(&release.tag_name)
            && let Ok(info) = info(source, release, None)
        {
            versions.entry(version).or_insert(info);
        }
    }
    versions.into_values().rev().collect()
}

fn list(source: Source) -> Result<Vec<UpdateInfo>> {
    if source == Source::Mirror {
        let all = list_web()?;
        let current = parse_semver(CURRENT_VERSION).context("Invalid launcher version")?;
        let first = parse_semver(FIRST_PAIRED_BUILD).unwrap();
        let mut versions = std::collections::BTreeMap::new();
        for info in all {
            if let Some(version) = parse_release_tag(&info.tag)
                && version >= first
                && version < current
            {
                versions.entry(version).or_insert(info);
            }
        }
        return Ok(versions.into_values().rev().collect());
    }
    Ok(eligible(source, fetch(source, "?per_page=100")?))
}

fn list_all(source: Source) -> Result<Vec<UpdateInfo>> {
    if source == Source::Mirror {
        return list_web();
    }
    Ok(all_versions(source, fetch(source, "?per_page=100")?))
}

/// Release tags listed on the public releases page, newest first.
fn tags_from_releases_page(html: &str, page: &str) -> Vec<String> {
    let path = page.strip_prefix("https://github.com").unwrap_or(page);
    let mut found: Vec<String> = Vec::new();
    for marker in [format!("{path}/tag/"), format!("{page}/tag/")] {
        let mut search = html;
        while let Some(pos) = search.find(&marker) {
            let after = &search[pos + marker.len()..];
            let end = after
                .find(|c: char| matches!(c, '"' | '\'' | '?' | '#' | '<' | '>' | '\\'))
                .unwrap_or(after.len());
            if let Some(tag) = percent_decode(&after[..end])
                && parse_release_tag(&tag).is_some()
                && !found.contains(&tag)
            {
                found.push(tag);
            }
            search = &after[end..];
        }
    }
    found
}

/// Zero-API listing through the public releases page, used when the REST API
/// is rate-limited or unreachable.
fn list_web() -> Result<Vec<UpdateInfo>> {
    let page = Source::GitHub.page();
    let client = http_client(Duration::from_secs(20))?;
    let url = format!("{page}");
    let resp = client.get(&url).send().with_context(|| format!("Fetching {url}"))?;
    if !resp.status().is_success() {
        return Err(http_status_error("GitHub Web", &resp));
    }
    let html = response_text(resp, 4 * 1024 * 1024)?;
    let mut out = Vec::new();
    for tag in tags_from_releases_page(&html, &page).into_iter().take(30) {
        if let Ok(info) = release_web(Some(&tag)) {
            out.push(info);
        }
    }
    ensure!(!out.is_empty(), "No releases found on {url} / Keine Releases auf {url} gefunden");
    Ok(out)
}

pub fn previous_releases() -> Result<Vec<UpdateInfo>> {
    list(Source::GitHub).or_else(|github| {
        list(Source::Mirror).map_err(|mirror| {
            anyhow!("Could not list releases. GitHub: {github:#}. Retry: {mirror:#} / Versionsliste konnte nicht geladen werden.")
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
        // `0.5.0` (no `v`) is accepted since tags are parsed tolerantly.
        assert!(rollback_version("0.5.0").is_ok());
        assert!(rollback_version("V0.5.0").is_ok());
        for tag in [
            "v0.5",
            "v00.5.0",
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
    fn release_tag_parser_accepts_edition_suffixes_but_not_prereleases() {
        for raw in [
            "v1.3.2",
            "1.3.2",
            "v1.3.2-silvester",
            "v1.3.1Silvester",
            "v1.3.2 Silvester Edition",
            "v1.3.1Christmas",
            "v1.3.2_Silvester",
            "V1.3.2-Silvester",
            "ViceCry1.3.0",
        ] {
            let parsed = parse_release_tag(raw).unwrap_or_else(|| panic!("expected valid tag: {raw}"));
            assert!(parsed.pre.is_empty(), "{raw} must be stable");
        }
        let silvester = parse_release_tag("v1.3.1Silvester").unwrap();
        assert_eq!((silvester.major, silvester.minor, silvester.patch), (1, 3, 1));
        for bad in [
            "v1.3.2-beta",
            "v1.3.2-beta.1",
            "v1.3.2-rc.1",
            "v1.3.2beta2",
            "v1.3.2-alpha",
            "v1.3.2-preview",
            "v1.3.2.1",
            "v1.3.2/../x",
            "v1.3.2?x",
            "v1.3.2-",
            "v1.3.2%20Silvester",
        ] {
            assert!(parse_release_tag(bad).is_none(), "expected rejected tag: {bad:?}");
        }
    }

    #[test]
    fn edition_tags_compare_by_their_leading_version() {
        let v = |tag: &str| {
            let p = parse_release_tag(tag).unwrap();
            format!("{}.{}.{}", p.major, p.minor, p.patch)
        };
        assert!(is_newer("1.3.1", &v("v1.3.2")));
        assert!(is_newer("1.3.1", &v("v1.3.2 Silvester Edition")));
        assert!(is_newer("1.3.1", &v("v1.3.2-silvester")));
        assert!(!is_newer("1.3.1", &v("v1.3.1Silvester")));
        assert!(!is_newer("1.3.2", &v("v1.3.1Silvester")));
        assert!(!is_newer("1.3.2", &v("v1.3.2")));
        assert!(is_newer("1.3.2", "1.3.10"));
        assert!(is_newer("1.9.9", "1.10.0"));
        assert!(parse_release_tag("v1.3.2") > parse_release_tag("v1.3.1Silvester"));
        assert_eq!(parse_release_tag("v1.3.1Silvester"), parse_release_tag("v1.3.1Christmas"));
    }

    #[test]
    fn silvester_release_metadata_is_accepted_with_its_assets() {
        let mut release = fixture(Source::GitHub, "v1.3.1Silvester");
        release.name = Some("v1.3.1 Silvester".into());
        release.assets.push(GitHubAsset {
            name: SETUP_ASSET_NAME.into(),
            size: 4242,
            browser_download_url: format!("{}/download/v1.3.1Silvester/{SETUP_ASSET_NAME}", Source::GitHub.page()),
        });
        let parsed = info(Source::GitHub, release, None).unwrap();
        assert_eq!(parsed.tag, "v1.3.1Silvester");
        assert_eq!(parsed.latest_version, "1.3.1");
        assert!(parsed.setup_url.as_deref().unwrap().ends_with("/v1.3.1Silvester/ViceCrySetup.exe"));
        assert!(parsed.checksums_url.as_deref().unwrap().ends_with("/SHA256SUMS.txt"));
        let page = Source::GitHub.page();
        let latest = Url::parse(&format!("{page}/tag/v1.3.1Silvester")).unwrap();
        assert_eq!(tag_from_release_url(&latest, &page).as_deref(), Some("v1.3.1Silvester"));
        let spaced = Url::parse(&format!("{page}/tag/v1.3.2%20Silvester%20Edition")).unwrap();
        assert_eq!(tag_from_release_url(&spaced, &page).as_deref(), Some("v1.3.2 Silvester Edition"));
    }

    #[test]
    fn releases_page_tags_are_listed_newest_first() {
        let page = Source::GitHub.page();
        let html = r#"<a href="/maximjames80-cell/ViceCry/releases/tag/v1.3.1Silvester">x</a>
          <a href="/maximjames80-cell/ViceCry/releases/tag/v1.3.1Christmas">y</a>
          <a href="/maximjames80-cell/ViceCry/releases/tag/v1.3.1">z</a>
          <a href="/maximjames80-cell/ViceCry/releases/tag/ViceCry1.3.0">w</a>
          <a href="/maximjames80-cell/ViceCry/releases/tag/v1.3.1Silvester">dup</a>"#;
        assert_eq!(
            tags_from_releases_page(html, &page),
            ["v1.3.1Silvester", "v1.3.1Christmas", "v1.3.1", "ViceCry1.3.0"]
        );
    }

    #[test]
    fn edition_tags_are_valid_rollback_choices_when_older() {
        // Only meaningful once the launcher itself is newer than 1.3.1.
        if parse_semver(CURRENT_VERSION).unwrap() > parse_release_tag("v1.3.1").unwrap() {
            assert!(rollback_version("v1.3.1Silvester").is_ok());
            assert!(rollback_version("v1.3.1Christmas").is_ok());
        }
        assert!(rollback_version("v1.3.2-beta").is_err());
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
