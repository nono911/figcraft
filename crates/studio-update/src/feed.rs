//! Public GitHub Studio release feed and verified, atomic download cache.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha256};
use ureq::http::Uri;

const FEED: &str = "https://api.github.com/repos/nono911/figcraft/releases?per_page=100";
const DOWNLOAD_ROOT: &str = "https://github.com/nono911/figcraft/releases/download/";
const ASSET: &str = "FigCraft-Studio-macos-arm64.zip";
const MAX_FEED_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ASSET_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub sha256: String,
    pub size: u64,
    pub download_url: String,
}

fn release_version(tag: &str) -> Option<Version> {
    let text = tag.strip_prefix('v')?;
    let version = Version::parse(text).ok()?;
    if version.to_string() != text || !version.build.is_empty() {
        return None;
    }
    if !version.pre.is_empty() {
        let number = version.pre.as_str().strip_prefix("beta.")?;
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
    }
    Some(version)
}

fn asset_url(version: &str) -> String {
    format!("{DOWNLOAD_ROOT}v{version}/{ASSET}")
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn release_asset(release: &Value, version: Version) -> Result<Release, String> {
    let version = version.to_string();
    let asset = release["assets"]
        .as_array()
        .and_then(|assets| assets.iter().find(|asset| asset["name"].as_str() == Some(ASSET)))
        .ok_or_else(|| format!("Studio {version} is missing its macOS arm64 archive."))?;
    let sha256 = asset["digest"]
        .as_str()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|digest| valid_digest(digest))
        .ok_or_else(|| "The release does not provide a valid SHA-256 digest.".to_string())?
        .to_ascii_lowercase();
    let size = asset["size"]
        .as_u64()
        .filter(|size| *size > 0 && *size <= MAX_ASSET_BYTES)
        .ok_or_else(|| "The release archive has an invalid size.".to_string())?;
    let download_url = asset_url(&version);
    if asset["browser_download_url"].as_str() != Some(&download_url) {
        return Err("The release archive has an untrusted download address.".into());
    }
    Ok(Release { version, notes: release["body"].as_str().unwrap_or_default().into(), sha256, size, download_url })
}

fn select_release(feed: &Value, current: &str, beta: bool) -> Result<Option<Release>, String> {
    let current = Version::parse(current).map_err(|_| "The installed Studio version is invalid.")?;
    let releases = feed.as_array().ok_or("GitHub returned an invalid release list.")?;
    releases
        .iter()
        .filter_map(|entry| {
            let version = release_version(entry["tag_name"].as_str()?)?;
            let prerelease = !version.pre.is_empty();
            (entry["draft"].as_bool() == Some(false)
                && entry["prerelease"].as_bool() == Some(prerelease)
                && (!prerelease || beta)
                && version.cmp_precedence(&current).is_gt())
            .then_some((entry, version))
        })
        .max_by(|(_, a), (_, b)| a.cmp(b))
        .map(|(entry, version)| release_asset(entry, version))
        .transpose()
}

// A local server can only be used by debug builds, and only on the loopback address.
fn request_url(url: &str) -> Result<String, String> {
    #[cfg(all(debug_assertions, feature = "test-feed"))]
    if let Ok(base) = std::env::var("FIGCRAFT_STUDIO_TEST_FEED") {
        let uri: Uri = base.parse().map_err(|_| "Invalid Studio test feed address.")?;
        if uri.scheme_str() != Some("http")
            || uri.host() != Some("127.0.0.1")
            || uri.port_u16().is_none()
            || uri.authority().is_none_or(|a| a.as_str().contains('@'))
            || uri.path() != "/"
            || uri.query().is_some()
        {
            return Err("Studio test feed must use a loopback HTTP address and port.".into());
        }
        if let Some(path) = url.strip_prefix("https://api.github.com").or_else(|| url.strip_prefix("https://github.com")) {
            return Ok(format!("{}{path}", base.trim_end_matches('/')));
        }
    }
    Ok(url.into())
}

fn client(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent("FigCraft-Studio")
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_global(Some(timeout))
        .build()
        .into()
}

pub fn check(current: &str, beta: bool) -> Result<Option<Release>, String> {
    let mut response = client(Duration::from_secs(30))
        .get(request_url(FEED)?)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(|e| format!("Could not reach the Studio release feed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("GitHub release feed returned HTTP {}.", response.status().as_u16()));
    }
    let mut bytes = Vec::new();
    response.body_mut().with_config().reader().take(MAX_FEED_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_FEED_BYTES {
        return Err("GitHub release list exceeds the download limit.".into());
    }
    let feed = serde_json::from_slice(&bytes).map_err(|_| "GitHub returned an invalid release list.")?;
    select_release(&feed, current, beta)
}

fn trusted_redirect(url: &str) -> bool {
    url.parse::<Uri>().is_ok_and(|uri| {
        uri.scheme_str() == Some("https")
            && uri
                .authority()
                .is_some_and(|authority| matches!(authority.as_str(), "release-assets.githubusercontent.com" | "objects.githubusercontent.com"))
    })
}

fn archive_response(url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    let agent = client(Duration::from_secs(15 * 60));
    let mut url = request_url(url)?;
    for _ in 0..5 {
        let response = agent.get(&url).call().map_err(|_| "Could not download the Studio release archive.")?;
        if response.status().is_success() {
            return Ok(response);
        }
        if !response.status().is_redirection() {
            return Err(format!("Studio download returned HTTP {}.", response.status().as_u16()));
        }
        url = response
            .headers()
            .get("Location")
            .and_then(|value| value.to_str().ok())
            .filter(|url| trusted_redirect(url))
            .ok_or("Studio download redirected to an untrusted address.")?
            .into();
    }
    Err("Studio download redirected too many times.".into())
}

fn verify(mut file: impl Read, release: &Release) -> Result<bool, String> {
    let mut hash = Sha256::new();
    let mut reader = (&mut file).take(release.size + 1);
    let size = std::io::copy(&mut reader, &mut hash).map_err(|error| error.to_string())?;
    Ok(size == release.size && format!("{:x}", hash.finalize()) == release.sha256)
}

/// Fetch the entire archive, hash it as it arrives and publish it to the cache only after verification.
/// A preexisting cache entry is verified again before use.
pub fn download(release: &Release, dir: &Path, progress: impl Fn(u64)) -> Result<PathBuf, String> {
    if release_version(&format!("v{}", release.version)).is_none()
        || !valid_digest(&release.sha256)
        || release.size == 0
        || release.size > MAX_ASSET_BYTES
        || release.download_url != asset_url(&release.version)
    {
        return Err("Invalid Studio release archive metadata.".into());
    }
    fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    let destination = dir.join(format!("studio-{}-{}.zip", release.version, release.sha256));
    if let Ok(file) = File::open(&destination)
        && verify(file, release)?
    {
        progress(release.size);
        return Ok(destination);
    }
    let mut response = archive_response(&release.download_url)?;
    let mut archive = tempfile::NamedTempFile::new_in(dir).map_err(|error| error.to_string())?;
    let mut body = response.body_mut().with_config().reader().take(release.size + 1);
    let mut hash = Sha256::new();
    let mut downloaded = 0;
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = body.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        downloaded += count as u64;
        if downloaded > release.size {
            return Err("Studio archive is larger than its declared size.".into());
        }
        hash.update(&buffer[..count]);
        archive.write_all(&buffer[..count]).map_err(|error| error.to_string())?;
        progress(downloaded);
    }
    if downloaded != release.size || format!("{:x}", hash.finalize()) != release.sha256 {
        return Err("Studio archive failed SHA-256 or size verification.".into());
    }
    archive.as_file().sync_all().map_err(|error| error.to_string())?;
    archive.persist(&destination).map_err(|error| error.to_string())?;
    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::{ASSET, asset_url, release_version, select_release, trusted_redirect, verify};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};

    fn entry(tag: &str, prerelease: bool, draft: bool) -> Value {
        json!({"tag_name": tag, "draft": draft, "prerelease": prerelease, "body": "New features", "assets": [{
            "name": ASSET, "size": 4, "digest": format!("sha256:{:x}", Sha256::digest(b"test")), "browser_download_url": asset_url(tag.trim_start_matches('v'))
        }]})
    }

    #[test]
    fn selects_highest_strict_version_and_channel() {
        let feed = json!([
            entry("v0.22.0-beta.1", true, false),
            entry("v0.21.0", false, false),
            entry("v0.22.0-beta.10", true, false),
            entry("v2.0.0", false, true),
            entry("v3.0.0-rc.1", true, false),
            entry("v4.0.0-beta.1", false, false),
            entry("v9.0.0+build", false, false)
        ]);
        let stable = select_release(&feed, "0.21.0-live14.1", false).unwrap().unwrap();
        assert_eq!(stable.version, "0.21.0");
        assert!(select_release(&feed, "0.21.0", false).unwrap().is_none());
        assert_eq!(select_release(&feed, "0.21.0", true).unwrap().unwrap().version, "0.22.0-beta.10");
        assert!(release_version("v1.0.0-beta.01").is_none());
    }

    #[test]
    fn refuses_untrusted_metadata_and_redirects() {
        let mut release = entry("v1.0.1", false, false);
        release["assets"][0]["browser_download_url"] = json!("https://github.com.evil.example/archive.zip");
        assert!(select_release(&json!([release]), "1.0.0", false).is_err());
        let mut release = entry("v1.0.1", false, false);
        release["assets"][0]["digest"] = json!("sha256:bad");
        assert!(select_release(&json!([release]), "1.0.0", false).is_err());
        assert!(trusted_redirect("https://release-assets.githubusercontent.com/object?token=1"));
        assert!(!trusted_redirect("https://release-assets.githubusercontent.com@evil.example/object"));
        assert!(!trusted_redirect("http://release-assets.githubusercontent.com/object"));
    }

    #[test]
    fn verifies_digest_and_exact_size() {
        let release = select_release(&json!([entry("v1.0.1", false, false)]), "1.0.0", false).unwrap().unwrap();
        assert!(verify(&b"test"[..], &release).unwrap());
        assert!(!verify(&b"bad!"[..], &release).unwrap());
        assert!(!verify(&b"testlong"[..], &release).unwrap());
        assert!(!verify(&b"tes"[..], &release).unwrap());
    }
}
