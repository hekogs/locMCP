//! Only the public, stable Windows release of this repository is eligible.
use reqwest::{StatusCode, blocking::Client, redirect::Policy};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;
mod install;
pub use install::{acknowledge, helper_mode};
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "https://api.github.com/repos/hekogs/locMCP";
const SITE: &str = "https://github.com/hekogs/locMCP/releases";
const LIMIT: u64 = 128 * 1024 * 1024;
const NETWORK: &str = "Cannot reach GitHub. Try again.";
const INVALID: &str = "Release files could not be verified.";
const DISK: &str = "Cannot prepare the update. Check folder permissions and disk space.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize, Clone, Debug, PartialEq)]
struct Asset {
    name: String,
    size: u64,
    state: String,
    digest: Option<String>,
    browser_download_url: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub version: String,
    pub tag: String,
    zip: Asset,
    sums: Asset,
}
impl Offer {
    pub fn notes(&self) -> String {
        format!("{SITE}/tag/{}", self.tag)
    }
}
fn client() -> Result<Client> {
    Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .user_agent(concat!("locMCP/", env!("CARGO_PKG_VERSION")))
        .redirect(Policy::custom(|a| {
            let u = a.url();
            if a.previous().len() < 4
                && u.scheme() == "https"
                && u.port().is_none()
                && u.username().is_empty()
                && u.password().is_none()
                && matches!(
                    u.host_str(),
                    Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
                )
            {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .build()
        .map_err(|_| NETWORK)
}
fn get(client: &Client, url: &str, max: u64, seconds: u64) -> Result<Vec<u8>> {
    let response = client
        .get(url)
        .timeout(Duration::from_secs(seconds))
        .send()
        .map_err(|_| NETWORK)?;
    match response.status() {
        StatusCode::OK => (),
        StatusCode::NOT_FOUND if url.ends_with("/releases/latest") => {
            return Err("No public stable release found.");
        }
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
            return Err("GitHub request limit reached. Try later.");
        }
        _ => return Err(NETWORK),
    }
    if response.content_length().is_some_and(|v| v > max) {
        return Err(INVALID);
    }
    let mut bytes = Vec::new();
    response
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| NETWORK)?;
    if bytes.len() as u64 > max {
        return Err(INVALID);
    }
    Ok(bytes)
}
fn digest(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
}
fn parse_version(v: &str) -> Result<semver::Version> {
    let parsed = semver::Version::parse(v).map_err(|_| INVALID)?;
    if !parsed.pre.is_empty() || !parsed.build.is_empty() || v.len() > 32 {
        return Err(INVALID);
    }
    Ok(parsed)
}
fn select(release: Release, current: &str) -> Result<Option<Offer>> {
    let tag = release.tag_name;
    let v = tag.strip_prefix('v').unwrap_or(&tag);
    if release.draft || release.prerelease {
        return Err(INVALID);
    }
    if parse_version(v)? <= semver::Version::parse(current).map_err(|_| INVALID)? {
        return Ok(None);
    }
    let asset = |name: &str, limit: u64| -> Result<Asset> {
        let mut found = release.assets.iter().filter(|a| a.name == name);
        let a = found.next().ok_or(INVALID)?;
        if found.next().is_some()
            || a.state != "uploaded"
            || !(1..=limit).contains(&a.size)
            || a.browser_download_url != format!("{SITE}/download/{tag}/{name}")
            || !a
                .digest
                .as_deref()
                .and_then(|d| d.strip_prefix("sha256:"))
                .is_some_and(valid_hash)
        {
            return Err(INVALID);
        }
        Ok(a.clone())
    };
    let zip = asset(&format!("locMCP-{v}-windows-x64.zip"), LIMIT)?;
    let sums = if release.assets.iter().any(|a| a.name == "SHA256SUMS.txt") {
        asset("SHA256SUMS.txt", 65536)?
    } else {
        asset(&format!("{}.sha256", zip.name), 65536)?
    };
    Ok(Some(Offer {
        version: v.to_owned(),
        tag,
        zip,
        sums,
    }))
}
pub fn check() -> Result<Option<Offer>> {
    let c = client()?;
    let repo: serde_json::Value =
        serde_json::from_slice(&get(&c, REPO, 128 * 1024, 15)?).map_err(|_| INVALID)?;
    if repo["id"].as_u64() != Some(1506503384) {
        return Err(INVALID);
    }
    let data = get(&c, &format!("{REPO}/releases/latest"), 1024 * 1024, 15)?;
    select(serde_json::from_slice(&data).map_err(|_| INVALID)?, CURRENT)
}
fn download(c: &Client, a: &Asset) -> Result<Vec<u8>> {
    let bytes = get(c, &a.browser_download_url, a.size, 150)?;
    if bytes.len() as u64 != a.size
        || a.digest.as_deref() != Some(format!("sha256:{}", digest(&bytes)).as_str())
    {
        return Err(INVALID);
    }
    Ok(bytes)
}
fn checksums(bytes: &[u8]) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for line in std::str::from_utf8(bytes)
        .map_err(|_| INVALID)?
        .trim_start_matches('\u{feff}')
        .lines()
    {
        if line.trim().is_empty() {
            continue;
        }
        let (hash, name) = line.split_once("  ").ok_or(INVALID)?;
        if !valid_hash(hash)
            || map
                .insert(name.to_owned(), hash.to_ascii_lowercase())
                .is_some()
        {
            return Err(INVALID);
        }
    }
    Ok(map)
}
pub struct Prepared {
    dir: PathBuf,
    version: String,
    hashes: BTreeMap<String, String>,
}
impl Drop for Prepared {
    fn drop(&mut self) {
        if !self.dir.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}
pub fn prepare(offer: &Offer) -> Result<Prepared> {
    let exe = std::env::current_exe().map_err(|_| DISK)?;
    let root = exe.parent().ok_or(DISK)?;
    if exe.file_name() != Some("locmcp.exe".as_ref())
        || !root.join("SHA256SUMS.txt").is_file()
        || !root.join("tunnel-client").is_dir()
    {
        return Err("Install updates from an extracted portable release.");
    }
    if check()?.as_ref() != Some(offer) {
        return Err("The release changed. Check again.");
    }
    let c = client()?;
    let sums = checksums(&download(&c, &offer.sums)?)?;
    let bytes = download(&c, &offer.zip)?;
    if sums.get(&offer.zip.name) != Some(&digest(&bytes)) {
        return Err(INVALID);
    }
    let dir = root.join(format!(".locmcp-update-{}", Uuid::new_v4()));
    fs::create_dir(&dir).map_err(|_| DISK)?;
    let mut prepared = Prepared {
        dir,
        version: offer.version.clone(),
        hashes: BTreeMap::new(),
    };
    prepared.hashes = extract(&bytes, &offer.version, &prepared.dir.join("new"))?;
    fs::copy(&exe, prepared.dir.join("apply.exe")).map_err(|_| DISK)?;
    Ok(prepared)
}
fn allowed(name: &str) -> bool {
    if matches!(
        name,
        "locmcp.exe"
            | "docs/TUNNEL.md"
            | "README.md"
            | "SHA256SUMS.txt"
            | "LICENSE"
            | "THIRD_PARTY_NOTICES.md"
    ) {
        return true;
    }
    let Some((v, f)) = name
        .strip_prefix("tunnel-client/v")
        .and_then(|s| s.split_once('/'))
    else {
        return false;
    };
    parse_version(v).is_ok()
        && (matches!(
            f,
            "tunnel-client.exe"
                | "cloudflared.exe"
                | "LICENSE"
                | "NOTICE"
                | "cloudflared-manifest.json"
        ) || f == format!("tunnel-client-v{v}-windows-amd64-licenses.txt")
            || f == format!("tunnel-client-v{v}-windows-amd64.spdx.json"))
}
fn layout(files: &BTreeMap<String, String>) -> Result<()> {
    if !files.iter().all(|(n, h)| allowed(n) && valid_hash(h))
        || ![
            "locmcp.exe",
            "README.md",
            "docs/TUNNEL.md",
            "SHA256SUMS.txt",
        ]
        .iter()
        .all(|n| files.contains_key(*n))
    {
        return Err(INVALID);
    }
    let bundle: Vec<_> = files
        .keys()
        .filter(|n| n.starts_with("tunnel-client/"))
        .collect();
    if bundle.len() != 7
        || bundle
            .iter()
            .any(|n| n.split('/').nth(1) != bundle[0].split('/').nth(1))
    {
        return Err(INVALID);
    }
    Ok(())
}
fn extract(data: &[u8], version: &str, to: &Path) -> Result<BTreeMap<String, String>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| INVALID)?;
    if zip.len() > 32 {
        return Err(INVALID);
    }
    zip.validate_header_consistency().map_err(|_| INVALID)?;
    let prefix = format!("locMCP-{version}-windows-x64/");
    let mut total = 0u64;
    let mut hashes = BTreeMap::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|_| INVALID)?;
        let path = entry.name().map_err(|_| INVALID)?.replace('\\', "/");
        let n = path.strip_prefix(&prefix).ok_or(INVALID)?;
        if entry.is_symlink() {
            return Err(INVALID);
        }
        if n.ends_with('/') || n.is_empty() {
            if entry.size() != 0 || n.split('/').any(|x| x == ".." || x.contains(':')) {
                return Err(INVALID);
            }
            continue;
        }
        if !allowed(n)
            || (n == "SHA256SUMS.txt" && entry.size() > 65536)
            || entry.size() > LIMIT
            || total + entry.size() > 2 * LIMIT
            || hashes.contains_key(n)
        {
            return Err(INVALID);
        }
        total += entry.size();
        let mut bytes = Vec::new();
        let len = entry.size();
        entry
            .by_ref()
            .take(len + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| INVALID)?;
        if bytes.len() as u64 != len || (n.ends_with(".exe") && !bytes.starts_with(b"MZ")) {
            return Err(INVALID);
        }
        let target = to.join(n);
        fs::create_dir_all(target.parent().ok_or(DISK)?).map_err(|_| DISK)?;
        fs::write(target, &bytes).map_err(|_| DISK)?;
        hashes.insert(n.to_string(), digest(&bytes));
    }
    layout(&hashes)?;
    let mut internal = checksums(&fs::read(to.join("SHA256SUMS.txt")).map_err(|_| DISK)?)?;
    if internal
        .insert("SHA256SUMS.txt".into(), hashes["SHA256SUMS.txt"].clone())
        .is_some()
        || internal != hashes
    {
        return Err(INVALID);
    }
    Ok(hashes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn release(tag: &str) -> Release {
        let v = tag.trim_start_matches('v');
        let asset = |name: String| Asset {
            browser_download_url: format!("{SITE}/download/{tag}/{name}"),
            name,
            size: 10,
            state: "uploaded".to_owned(),
            digest: Some(format!("sha256:{}", "a".repeat(64))),
        };
        Release {
            tag_name: tag.into(),
            prerelease: false,
            draft: false,
            assets: vec![
                asset(format!("locMCP-{v}-windows-x64.zip")),
                asset("SHA256SUMS.txt".into()),
            ],
        }
    }
    #[test]
    fn stable_versions_are_ordered_numerically() {
        assert!(select(release("v0.1.10"), "0.1.9").unwrap().is_some());
        assert!(select(release("0.1.6"), "0.1.6").unwrap().is_none());
        assert!(select(release("0.1.5"), "0.1.6").unwrap().is_none());
        for tag in ["v0.1.7-beta.1", "nightly", "v0.1.7/../", "v0.1.7+test"] {
            assert!(select(release(tag), "0.1.6").is_err())
        }
    }
    #[test]
    fn reject_untrusted_or_ambiguous_assets() {
        for i in 0..6 {
            let mut r = release("v0.1.7");
            match i {
                0 => r.assets[0].browser_download_url = "https://example.org/app.zip".into(),
                1 => r.assets[1].digest = None,
                2 => r.assets.push(r.assets[0].clone()),
                3 => r.assets[0].size = LIMIT + 1,
                4 => r.prerelease = true,
                _ => r.draft = true,
            }
            assert!(select(r, "0.1.6").is_err());
        }
        assert!(checksums(format!("{0}  a\n{0}  a", "a".repeat(64)).as_bytes()).is_err());
    }
    #[test]
    fn restricted_files() {
        for n in [
            "workspace/file",
            "Logs/a",
            "settings.json",
            "../locmcp.exe",
            "C:/locmcp.exe",
            "docs/TUNNEL.md:stream",
            "tunnel-client/v../LICENSE",
            "tunnel-client/v0.0.23/other.exe",
        ] {
            assert!(!allowed(n))
        }
    }
    pub(super) fn fixture(corrupt: bool) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut sums = String::new();
        let options = zip::write::SimpleFileOptions::default();
        for n in [
            "locmcp.exe".to_owned(),
            "README.md".into(),
            "docs/TUNNEL.md".into(),
        ]
        .into_iter()
        .chain(
            crate::bundle::FILES
                .iter()
                .map(|(name, _)| format!("tunnel-client/{}/{name}", crate::bundle::VERSION)),
        ) {
            let bytes = format!("MZ-{n}");
            z.start_file(format!("locMCP-0.1.7-windows-x64/{n}"), options)
                .unwrap();
            z.write_all(bytes.as_bytes()).unwrap();
            sums.push_str(&format!("{}  {n}\n", digest(bytes.as_bytes())));
        }
        if corrupt {
            sums.clear()
        }
        z.start_file("locMCP-0.1.7-windows-x64/SHA256SUMS.txt", options)
            .unwrap();
        z.write_all(sums.as_bytes()).unwrap();
        z.finish().unwrap().into_inner()
    }
    #[test]
    fn reject_corrupt_package() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        assert!(extract(&fixture(true), "0.1.7", &dir).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    #[ignore = "Queries the public locMCP repository"]
    fn live_github() {
        match check() {
            Ok(_) => (),
            Err("No public stable release found.") => {
                println!("GitHub reachable: no published release")
            }
            Err(e) => panic!("{e}"),
        }
    }
    #[test]
    #[ignore = "Requires a local portable ZIP"]
    fn real_package() {
        let path = std::env::var_os("LOCMCP_TEST_ZIP").unwrap();
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        extract(&fs::read(path).unwrap(), CURRENT, &dir).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}
