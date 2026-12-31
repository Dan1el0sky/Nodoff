// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only
// The test build swaps the calls to Windows for fakes, which leaves their imports unused.
#![cfg_attr(feature = "harness", allow(unused_imports, dead_code))]

//! Asks GitHub for a newer release, and installs it when told to. A program of its own that exits
//! when done, so no network code stays in memory while Nodoff is watching.
//!
//! --check    prints the newer version's number, or nothing. Fails if GitHub cannot be asked.
//!
//! A development build also looks at the builds made for pull requests, and prints a build
//! number after the version for one of those.
//! --install  downloads that release's installer, checks it against GitHub's checksum and runs it.
#![windows_subsystem = "windows"]

#[path = "../shared.rs"]
mod shared;

#[cfg(not(feature = "harness"))]
use std::ffi::c_void;
use std::os::windows::process::CommandExt;

use shared::*;
use windows::core::{Result, HSTRING, PCWSTR};
use windows::Data::Json::JsonObject;
use windows::Win32::Foundation::E_FAIL;
#[cfg(not(feature = "harness"))]
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

const LATEST: &str = "https://api.github.com/repos/Dan1el0sky/Nodoff/releases/latest";
/// The only place an installer is taken from.
const DOWNLOADS: &str = "https://github.com/Dan1el0sky/Nodoff/releases/download/";
/// The one pre-release that holds the builds of open pull requests. Development builds only.
const DEVELOPMENT: &str = "https://api.github.com/repos/Dan1el0sky/Nodoff/releases/tags/dev-builds";
/// Far more than an installer or a release's description will ever be.
const LARGEST: usize = 50 << 20;

struct Release {
    version: u32,
    /// The build number of a development build, or 0 for a release.
    build: u32,
    url: String,
    size: usize,
    sha256: [u8; 32],
}

fn main() {
    let install = std::env::args().any(|a| a == "--install");
    let done = if install { download_and_run() } else { check() };
    if done.is_err() {
        std::process::exit(1);
    }
}

fn failed(what: &str) -> windows::core::Error {
    windows::core::Error::new(E_FAIL, what)
}

fn text(url: &str) -> Result<Option<String>> {
    get(url)?.map(|bytes| String::from_utf8(bytes).map_err(|_| failed("not text"))).transpose()
}

/// What to move to, if anything: the latest release, or for a development build also the newest
/// pull request build.
fn newer() -> Result<Option<Release>> {
    let latest = read_release(&text(LATEST)?.ok_or_else(|| failed("no release"))?)?;
    let running = version_number(VERSION).unwrap_or(0);
    let dev = dev_build();
    let is_news = |r: &Release| is_newer(r.version, r.build, running, dev.map(|d| d.1));
    let release = Some(latest).filter(is_news);
    let built = match dev {
        // No such pre-release means there are no builds to have.
        Some(_) => text(DEVELOPMENT)?.map(|t| read_builds(&t)).transpose()?.flatten().filter(is_news),
        None => None,
    };
    Ok(match (release, built) {
        // The release wins a tie: it is what the build became.
        (Some(release), Some(built)) => Some(if built.version > release.version { built } else { release }),
        (release, built) => release.or(built),
    })
}

fn check() -> Result<()> {
    if let Some(release) = newer()? {
        match release.build {
            0 => println!("{}", version_text(release.version)),
            build => println!("{} {build}", version_text(release.version)),
        }
    }
    Ok(())
}

fn download_and_run() -> Result<()> {
    let release = newer()?.ok_or_else(|| failed("nothing newer"))?;
    let installer = get(&release.url)?.ok_or_else(|| failed("the installer is gone"))?;
    if installer.len() != release.size || sha256(&installer)? != release.sha256 {
        return Err(failed("the download does not match its checksum"));
    }
    let folder = data_dir().join("update");
    let _ = std::fs::remove_dir_all(&folder);
    // The name was checked against what it has to be when the answer was read.
    let path = folder.join(release.url.rsplit('/').next().unwrap_or("Nodoff-Setup.exe"));
    std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&path, &installer)).map_err(|_| failed("cannot save it"))?;
    // The installer quits Nodoff, replaces it and starts it again. This program has to be gone by
    // then, since it is one of the files replaced.
    const DETACHED_PROCESS: u32 = 0x8;
    std::process::Command::new(&path)
        .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .creation_flags(DETACHED_PROCESS)
        .spawn()
        .map_err(|_| failed("cannot start the installer"))?;
    Ok(())
}

/// What GitHub says about a release. Anything not exactly as expected is refused.
fn read_release(text: &str) -> Result<Release> {
    let release = JsonObject::Parse(&HSTRING::from(text))?;
    let tag = release.GetNamedString(&HSTRING::from("tag_name"))?.to_string();
    let version = version_number(&tag).ok_or_else(|| failed("no version"))?;
    let name = format!("Nodoff-Setup-{}.exe", version_text(version));
    let assets = release.GetNamedArray(&HSTRING::from("assets"))?;
    for index in 0..assets.Size()? {
        let asset = assets.GetObjectAt(index)?;
        if asset.GetNamedString(&HSTRING::from("name"))?.to_string() == name {
            return read_asset(&asset, version, 0, DOWNLOADS);
        }
    }
    Err(failed("no installer"))
}

fn read_asset(asset: &JsonObject, version: u32, build: u32, from: &str) -> Result<Release> {
    let url = asset.GetNamedString(&HSTRING::from("browser_download_url"))?.to_string();
    let digest = asset.GetNamedString(&HSTRING::from("digest"))?.to_string();
    let size = asset.GetNamedNumber(&HSTRING::from("size"))? as usize;
    let sha256 = digest.strip_prefix("sha256:").and_then(from_hex).ok_or_else(|| failed("no checksum"))?;
    if !url.starts_with(from) {
        return Err(failed("the installer is somewhere unexpected"));
    }
    Ok(Release { version, build, url, size, sha256 })
}

/// "Nodoff-Dev-Setup-1.4.0-pr3-b12.exe" as its version and build number.
fn build_name(name: &str) -> Option<(u32, u32)> {
    let rest = name.strip_prefix("Nodoff-Dev-Setup-")?.strip_suffix(".exe")?;
    let (version, rest) = rest.split_once("-pr")?;
    let (pull_request, build) = rest.split_once("-b")?;
    pull_request.parse::<u32>().ok()?;
    Some((version_number(version)?, build.parse().ok().filter(|&b| b > 0)?))
}

/// The newest of the pull request builds on offer, if there is any.
fn read_builds(text: &str) -> Result<Option<Release>> {
    let release = JsonObject::Parse(&HSTRING::from(text))?;
    let assets = release.GetNamedArray(&HSTRING::from("assets"))?;
    let mut best: Option<((u32, u32), u32)> = None;
    for index in 0..assets.Size()? {
        let name = assets.GetObjectAt(index)?.GetNamedString(&HSTRING::from("name"))?.to_string();
        if let Some(found) = build_name(&name) {
            if best.is_none_or(|(most, _)| found > most) {
                best = Some((found, index));
            }
        }
    }
    let from = format!("{DOWNLOADS}dev-builds/");
    best.map(|((version, build), index)| read_asset(&assets.GetObjectAt(index)?, version, build, &from)).transpose()
}

fn from_hex(text: &str) -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

fn sha256(data: &[u8]) -> Result<[u8; 32]> {
    let mut hash = [0; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) }.ok()?;
    Ok(hash)
}

#[cfg(not(feature = "harness"))]
struct Handle(*mut c_void);

#[cfg(not(feature = "harness"))]
impl Handle {
    fn new(raw: *mut c_void) -> Result<Handle> {
        if raw.is_null() {
            Err(windows::core::Error::from_thread())
        } else {
            Ok(Handle(raw))
        }
    }
}

#[cfg(not(feature = "harness"))]
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

/// The fake GitHub is a folder: `latest.json` and the files it names.
#[cfg(feature = "harness")]
fn get(url: &str) -> Result<Option<Vec<u8>>> {
    fake::signal(&format!("github {url}"));
    let folder = std::path::PathBuf::from(fake::get("github").ok_or_else(|| failed("GitHub cannot be reached"))?);
    let name = match url {
        LATEST => "latest.json",
        DEVELOPMENT => "dev-builds.json",
        _ => url.rsplit('/').next().unwrap_or_default(),
    };
    Ok(std::fs::read(folder.join(name)).ok())
}

/// Fetches an https address, or None if there is nothing there. Redirects are followed, never to
/// plain http.
#[cfg(not(feature = "harness"))]
fn get(url: &str) -> Result<Option<Vec<u8>>> {
    let rest = url.strip_prefix("https://").ok_or_else(|| failed("not https"))?;
    let (host, path) = rest.split_once('/').ok_or_else(|| failed("no path"))?;
    let (host, path) = (HSTRING::from(host), HSTRING::from(format!("/{path}")));
    // Only the program's name and version, which GitHub asks every client to give.
    let agent = HSTRING::from(format!("Nodoff/{VERSION}"));
    unsafe {
        let session = Handle::new(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 30_000)?;
        let connection = Handle::new(WinHttpConnect(session.0, &host, INTERNET_DEFAULT_HTTPS_PORT, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0, windows::core::w!("GET"), &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(
            request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(),
            Some((&mut status as *mut u32).cast()), &mut size, std::ptr::null_mut(),
        )?;
        if status == 404 {
            return Ok(None);
        }
        if status != 200 {
            return Err(failed("GitHub said no"));
        }
        let mut body = Vec::new();
        let mut part = vec![0u8; 64 << 10];
        loop {
            let mut read = 0;
            WinHttpReadData(request.0, part.as_mut_ptr().cast(), part.len() as u32, &mut read)?;
            if read == 0 {
                return Ok(Some(body));
            }
            body.extend_from_slice(&part[..read as usize]);
            if body.len() > LARGEST {
                return Err(failed("far too large"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(name: &str, url: &str, digest: &str) -> String {
        format!(r#"{{"tag_name":"v2.0.1","assets":[{{"name":"{name}","browser_download_url":"{url}","size":10,"digest":"{digest}"}}]}}"#)
    }

    #[test]
    fn only_this_projects_checksummed_installer_is_accepted() {
        let good_url = format!("{DOWNLOADS}v2.0.1/Nodoff-Setup-2.0.1.exe");
        let digest = format!("sha256:{}", "ab".repeat(32));
        let read = read_release(&release("Nodoff-Setup-2.0.1.exe", &good_url, &digest)).unwrap();
        assert_eq!((read.version, read.size, read.sha256), (2_000_001, 10, [0xab; 32]));
        assert!(read_release(&release("Other.exe", &good_url, &digest)).is_err());
        assert!(read_release(&release("Nodoff-Setup-2.0.1.exe", "https://example.com/x.exe", &digest)).is_err());
        assert!(read_release(&release("Nodoff-Setup-2.0.1.exe", &good_url, "")).is_err());
    }

    #[test]
    fn the_newest_pull_request_build_is_picked() {
        let digest = format!("sha256:{}", "cd".repeat(32));
        let asset = |name: &str, folder: &str| format!(r#"{{"name":"{name}","browser_download_url":"{DOWNLOADS}{folder}/{name}","size":10,"digest":"{digest}"}}"#);
        let list = |assets: &[String]| format!(r#"{{"assets":[{}]}}"#, assets.join(","));
        let builds = list(&[
            asset("Nodoff-Dev-Setup-1.4.0-pr3-b12.exe", "dev-builds"),
            asset("Nodoff-Dev-Setup-1.3.1-pr4-b30.exe", "dev-builds"),
            asset("Nodoff-Dev-Setup-1.4.0-pr5-b13.exe", "dev-builds"),
            asset("notes.txt", "dev-builds"),
        ]);
        let best = read_builds(&builds).unwrap().unwrap();
        assert_eq!((best.version, best.build), (1_004_000, 13));
        assert!(read_builds(&list(&[])).unwrap().is_none());
        // From anywhere but the pre-release, it is refused.
        assert!(read_builds(&list(&[asset("Nodoff-Dev-Setup-1.4.0-pr3-b12.exe", "v1.4.0")])).is_err());
    }

    #[test]
    fn only_the_exact_build_name_counts() {
        assert_eq!(build_name("Nodoff-Dev-Setup-1.3.1-pr3-b12.exe"), Some((1_003_001, 12)));
        for wrong in ["Nodoff-Setup-1.3.1.exe", "Nodoff-Dev-Setup-1.3.1-pr3-b0.exe", "Nodoff-Dev-Setup-1.3.1-b4.exe", "Nodoff-Dev-Setup-1.3.1-pr3-b12.exe.txt"] {
            assert_eq!(build_name(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_checksum_of_known_bytes() {
        assert_eq!(sha256(b"abc").unwrap()[..4], [0xba, 0x78, 0x16, 0xbf]);
    }
}
