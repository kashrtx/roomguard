//! Updates. Release builds know which GitHub repository they came from (the
//! release workflow sets ROOMGUARD_REPO at build time). The app asks GitHub
//! for the latest release, and when there's a newer version it shows the
//! release notes and asks before downloading anything.
//!
//! On Windows and Linux the new program replaces the old one in place and
//! starts on the next launch. On macOS the new disk image opens so you can
//! drag the app into Applications. Your settings and history live in a
//! separate data folder, so updating never touches them.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::util;

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page: String,
    pub asset_url: Option<String>,
    pub asset_name: String,
    asset_digest: Option<String>,
    asset_size: Option<u64>,
}

#[derive(Clone, Debug)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading { got: u64, total: u64 },
    Ready(String),
    Failed(String),
    NoRepo,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    size: Option<u64>,
}

#[derive(Clone)]
pub struct Updater {
    state: Arc<Mutex<UpdateState>>,
}

pub fn asset_suffix() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows-x86_64.exe"
    } else if cfg!(target_os = "macos") {
        "macos-universal.dmg"
    } else if cfg!(target_arch = "aarch64") {
        "linux-aarch64"
    } else {
        "linux-x86_64"
    }
}

fn release_version(value: &str) -> Option<Version> {
    Version::parse(value.strip_prefix('v').unwrap_or(value)).ok()
}

fn prerelease_channel(version: &Version) -> Option<&str> {
    version.pre.as_str().split('.').next().filter(|part| !part.is_empty())
}

pub fn beta_build() -> bool {
    release_version(env!("CARGO_PKG_VERSION"))
        .is_some_and(|version| prerelease_channel(&version) == Some("beta"))
}

fn agent(secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(secs)).build()
}

pub fn experimental_build() -> Option<&'static str> {
    option_env!("ROOMGUARD_EXPERIMENTAL").filter(|build| !build.is_empty())
}

fn experimental_number(tag: &str) -> Option<(u64, u64)> {
    let (build, attempt) = tag.strip_prefix("experimental-")?.split_once('.')?;
    Some((build.parse().ok()?, attempt.parse().ok()?))
}

fn choose_release(releases: Vec<GhRelease>, experimental: Option<&str>, current_version: &str) -> Option<GhRelease> {
    if let Some(build) = experimental {
        let local = experimental_number(&format!("experimental-{build}")).unwrap_or_default();
        releases.into_iter().filter(|release| release.prerelease && !release.draft)
            .filter(|release| experimental_number(&release.tag_name).is_some_and(|version| version > local))
            .max_by_key(|release| experimental_number(&release.tag_name))
    } else {
        let local = release_version(current_version)?;
        let channel = prerelease_channel(&local);
        releases.into_iter().filter_map(|release| {
            let version = release_version(release.tag_name.strip_prefix('v')?)?;
            let remote_channel = prerelease_channel(&version);
            let eligible = !release.draft && release.prerelease == remote_channel.is_some()
                && (remote_channel.is_none() || remote_channel == channel)
                && version.cmp_precedence(&local).is_gt();
            eligible.then_some((version, release))
        }).max_by(|a, b| a.0.cmp_precedence(&b.0)).map(|(_, release)| release)
    }
}

fn fetch_latest(repo: &str) -> Result<Option<Release>, String> {
    let experimental = experimental_build();
    let include_prereleases = experimental.is_some() || beta_build();
    let endpoint = if include_prereleases { "releases?per_page=100" } else { "releases/latest" };
    let url = format!("https://api.github.com/repos/{repo}/{endpoint}");
    let resp = agent(20)
        .get(&url)
        .set("User-Agent", "RoomGuard")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(404, _) => "no releases have been published yet".to_string(),
            other => other.to_string(),
        })?;
    let body = resp.into_string().map_err(|e| e.to_string())?;
    let releases = if include_prereleases {
        serde_json::from_str::<Vec<GhRelease>>(&body).map_err(|e| e.to_string())?
    } else {
        vec![serde_json::from_str::<GhRelease>(&body).map_err(|e| e.to_string())?]
    };
    let Some(gh) = choose_release(releases, experimental, env!("CARGO_PKG_VERSION")) else {
        return Ok(None);
    };
    let version = gh.tag_name.trim_start_matches('v').to_string();
    let prefix = if experimental.is_some() { "experimental-roomguard" } else { "roomguard" };
    let asset_name = format!("{prefix}-{}", asset_suffix());
    let asset = gh.assets.into_iter().find(|asset| asset.name == asset_name);
    Ok(Some(Release {
        version,
        notes: gh.body.unwrap_or_default(),
        page: gh.html_url,
        asset_url: asset.as_ref().map(|a| a.browser_download_url.clone()),
        asset_name,
        asset_digest: asset.as_ref().and_then(|a| a.digest.clone()),
        asset_size: asset.and_then(|a| a.size),
    }))
}

impl Updater {
    pub fn new() -> Updater {
        Updater { state: Arc::new(Mutex::new(UpdateState::Idle)) }
    }

    pub fn repo() -> Option<&'static str> {
        option_env!("ROOMGUARD_REPO").filter(|r| r.contains('/') && !r.trim().is_empty())
    }

    pub fn state(&self) -> UpdateState {
        self.state.lock().map(|s| s.clone()).unwrap_or(UpdateState::Idle)
    }

    fn set(&self, s: UpdateState, ctx: &egui::Context) {
        if let Ok(mut g) = self.state.lock() {
            *g = s;
        }
        ctx.request_repaint();
    }

    pub fn check(&self, ctx: &egui::Context) {
        let Some(repo) = Self::repo() else {
            self.set(UpdateState::NoRepo, ctx);
            return;
        };
        {
            let Ok(mut state) = self.state.lock() else { return };
            if matches!(*state, UpdateState::Checking | UpdateState::Downloading { .. }) {
                return;
            }
            *state = UpdateState::Checking;
        }
        ctx.request_repaint();
        let me = self.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            clean_leftovers();
            match fetch_latest(repo) {
                Ok(Some(rel)) => me.set(UpdateState::Available(rel), &ctx),
                Ok(None) => me.set(UpdateState::UpToDate, &ctx),
                Err(e) => me.set(UpdateState::Failed(e), &ctx),
            }
        });
    }

    pub fn install(&self, ctx: &egui::Context) {
        let rel = {
            let Ok(mut state) = self.state.lock() else { return };
            let UpdateState::Available(release) = &*state else { return };
            let rel = release.clone();
            *state = UpdateState::Downloading { got: 0, total: 0 };
            rel
        };
        let Some(url) = rel.asset_url.clone() else {
            if let Err(err) = open::that(&rel.page) {
                self.set(UpdateState::Failed(format!("couldn't open the release page: {err}")), ctx);
            } else {
                self.set(UpdateState::Available(rel), ctx);
            }
            return;
        };
        ctx.request_repaint();
        let me = self.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            match me.download_and_install(&url, &rel, &ctx) {
                Ok(msg) => me.set(UpdateState::Ready(msg), &ctx),
                Err(e) => me.set(UpdateState::Failed(e), &ctx),
            }
        });
    }

    fn download(&self, url: &str, rel: &Release, mut file: std::fs::File, ctx: &egui::Context) -> Result<(), String> {
        let resp = agent(600).get(url).set("User-Agent", "RoomGuard").call().map_err(|e| e.to_string())?;
        let content_length = resp.header("Content-Length").and_then(|v| v.parse::<u64>().ok());
        let expected = rel.asset_size.filter(|&size| size > 0).or(content_length);
        let total = expected.unwrap_or(0);
        let mut reader = resp.into_reader();
        let mut digest = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut got = 0u64;
        let mut last = Instant::now();
        loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if expected.is_some_and(|size| got > size) {
                return Err("the download exceeded the published file size".to_string());
            }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            digest.update(&buf[..n]);
            if last.elapsed() > Duration::from_millis(150) {
                last = Instant::now();
                self.set(UpdateState::Downloading { got, total }, ctx);
            }
        }
        if expected.is_some_and(|size| got != size) {
            return Err("the download was cut short, please try again".to_string());
        }
        let actual = format!("sha256:{:x}", digest.finalize());
        if rel.asset_digest.as_ref().is_some_and(|published| published != &actual) {
            return Err("the download did not match the published SHA-256 checksum".to_string());
        }
        file.sync_all().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn download_and_install(&self, url: &str, rel: &Release, ctx: &egui::Context) -> Result<String, String> {
        let dir = if cfg!(target_os = "macos") {
            dirs::download_dir().unwrap_or_else(std::env::temp_dir)
        } else {
            util::data_dir()
        };
        let stage = dir.join(format!("roomguard-update-{}.part", util::random_token(16)));
        let file = std::fs::OpenOptions::new().write(true).create_new(true)
            .open(&stage).map_err(|e| e.to_string())?;
        let result = self.download(url, rel, file, ctx).and_then(|()| install_download(&stage, &dir, rel));
        let _ = std::fs::remove_file(&stage);
        result
    }
}

fn install_download(stage: &Path, dir: &Path, rel: &Release) -> Result<String, String> {
    if cfg!(target_os = "macos") {
        let dest = dir.join(&rel.asset_name);
        std::fs::rename(stage, &dest).map_err(|e| e.to_string())?;
        open::that(&dest).map_err(|e| format!("couldn't open {}: {e}", dest.display()))?;
        let name = if experimental_build().is_some() { "RoomGuard Experimental" } else { "RoomGuard" };
        return Ok(format!("The disk image is open. Drag {name} into Applications, then reopen it."));
    }
    // Never swap in something that isn't a program. A captive portal or a
    // proxy can answer with a web page instead of the file.
    let head = {
        let mut f = std::fs::File::open(stage).map_err(|e| e.to_string())?;
        let mut b = [0u8; 4];
        let n = f.read(&mut b).map_err(|e| e.to_string())?;
        b[..n].to_vec()
    };
    let size = std::fs::metadata(stage).map_err(|e| e.to_string())?.len();
    let looks_right = if cfg!(windows) { head.starts_with(b"MZ") } else { head.starts_with(b"\x7fELF") };
    if !looks_right || size < 1_000_000 {
        return Err("the download wasn't a RoomGuard program, so nothing was changed. Try again in a little while".to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(stage, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    self_replace::self_replace(stage).map_err(|e| format!("couldn't replace the program: {}", e))?;
    util::log(&format!("updated to {}", rel.version));
    Ok(format!("Version {} is installed. Restart RoomGuard to start using it.", rel.version))
}

/// Removes downloads left behind by an update that didn't finish.
fn clean_leftovers() {
    if let Ok(entries) = std::fs::read_dir(util::data_dir()) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with("roomguard-update-") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// Starts a fresh copy of the (possibly just updated) program. It's marked
/// as restarted, so it waits for this copy to close instead of deciding
/// RoomGuard is already open.
pub fn relaunch() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--restarted").spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(tag: &str, prerelease: bool, draft: bool) -> GhRelease {
        GhRelease { tag_name: tag.into(), prerelease, draft, body: None, html_url: String::new(), assets: Vec::new() }
    }

    #[test]
    fn stable_and_experimental_updates_stay_on_their_channels() {
        let releases = || vec![
            candidate("experimental-9.2", true, false),
            candidate("experimental-10.1", true, false),
            candidate("experimental-11.1", true, true),
            candidate("v2.4.0", false, false),
            candidate("v2.5.0-beta", true, false),
        ];
        assert_eq!(choose_release(releases(), None, "2.3.0").unwrap().tag_name, "v2.4.0");
        assert_eq!(choose_release(releases(), Some("9.2"), "2.3.0").unwrap().tag_name, "experimental-10.1");
        assert!(choose_release(releases(), Some("10.1"), "2.3.0").is_none());
        assert!(choose_release(releases(), None, "2.4.0").is_none());
    }

    #[test]
    fn beta_updates_use_numeric_precedence_and_pick_up_the_stable_release() {
        let beta = || vec![
            candidate("v2.4.0-beta.10", true, false),
            candidate("v2.4.0-beta.9", true, false),
            candidate("v2.4.0-beta.11", true, true),
            candidate("v2.5.0-rc.1", true, false),
            candidate("v2.4.0-beta.99", false, false),
            candidate("v2.4.0-beta.012", true, false),
        ];
        assert_eq!(choose_release(beta(), None, "2.4.0-beta.8").unwrap().tag_name, "v2.4.0-beta.10");
        assert!(choose_release(beta(), None, "2.3.0").is_none());
        let mut releases = beta();
        releases.extend([candidate("v2.4.0", false, false), candidate("v2.3.0", false, false)]);
        assert_eq!(choose_release(releases, None, "2.4.0-beta.10").unwrap().tag_name, "v2.4.0");
        assert!(choose_release(vec![candidate("v2.9.9", false, false)], None, "2.10.0").is_none());
    }
}
