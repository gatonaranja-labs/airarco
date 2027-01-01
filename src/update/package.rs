//! GitHub is the only update source. Never run a downloaded installer or
//! unpack arbitrary paths from the archive into the user's home directory.
#[cfg(target_os = "linux")]
use anyhow::bail;
use anyhow::{Context, Result, ensure};
#[cfg(target_os = "linux")]
use flate2::read::GzDecoder;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
#[cfg(target_os = "linux")]
use std::{
    env, fs,
    io::{self, Read},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        process::CommandExt,
    },
    process::Command,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;

#[cfg(windows)]
#[path = "windows.rs"]
pub(super) mod windows;
#[cfg(windows)]
pub(super) use windows::target;

const API: &str = "https://api.github.com/repos/gatonaranja-labs/airarco/releases/latest";
const DOWNLOAD: &str = "https://github.com/gatonaranja-labs/airarco/releases/download";
#[cfg(target_os = "linux")]
const ARCHIVE: &str = "airarco-linux-x86_64.tar.gz";
#[cfg(windows)]
const ARCHIVE: &str = "airarco-windows-x86_64.zip";
const MAX_ARCHIVE: u64 = 64 * 1024 * 1024;
const MAX_UNPACKED: u64 = 192 * 1024 * 1024;

#[derive(Deserialize)]
struct Metadata {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}
#[derive(Debug)]
pub(super) struct Release {
    pub version: Version,
    size: u64,
    sha256: String,
}

fn fetch(url: &str, limit: u64, seconds: u64) -> Result<Vec<u8>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .user_agent(concat!("AirArco/", env!("CARGO_PKG_VERSION")))
        .timeout_global(Some(Duration::from_secs(seconds)))
        .build()
        .into();
    Ok(agent
        .get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()?)
}

pub(super) fn latest() -> Result<Option<Release>> {
    let data = fetch(API, 1024 * 1024, 15)?;
    select(&data, &Version::parse(env!("CARGO_PKG_VERSION"))?)
}

fn select(data: &[u8], installed: &Version) -> Result<Option<Release>> {
    let info: Metadata = serde_json::from_slice(data)?;
    if info.draft || info.prerelease {
        return Ok(None);
    }
    let version = Version::parse(info.tag_name.strip_prefix('v').context("invalid tag")?)?;
    if !version.pre.is_empty() || !version.build.is_empty() || version <= *installed {
        return Ok(None);
    }
    let mut matches = info.assets.into_iter().filter(|a| a.name == ARCHIVE);
    let asset = matches.next().context("missing platform package")?;
    ensure!(
        matches.next().is_none() && (1..=MAX_ARCHIVE).contains(&asset.size),
        "invalid release asset"
    );
    let digest = asset.digest.context("missing digest")?;
    let sha256 = digest.strip_prefix("sha256:").context("unknown digest")?;
    ensure!(
        sha256.len() == 64 && sha256.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid SHA-256"
    );
    Ok(Some(Release {
        version,
        size: asset.size,
        sha256: sha256.to_ascii_lowercase(),
    }))
}

// Only update the user-owned binary installed by AirArco on supported Linux.
// Re-check the inode at commit time in case another process updated it first.
#[cfg(target_os = "linux")]
pub(super) fn target() -> Result<PathBuf> {
    ensure!(
        cfg!(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_env = "gnu"
        )),
        "unsupported build"
    );
    let home = env::var_os("HOME").context("missing HOME")?;
    let path = PathBuf::from(home).join(".local/bin/airarco");
    let file = path.symlink_metadata()?;
    let active = fs::metadata("/proc/self/exe")?;
    let uid = fs::metadata("/proc/self")?.uid();
    ensure!(
        uid != 0
            && file.uid() == uid
            && file.is_file()
            && (file.dev(), file.ino()) == (active.dev(), active.ino()),
        "external installation"
    );
    Ok(path)
}

pub struct Staged {
    dir: TempDir,
    target: PathBuf,
    candidate: PathBuf,
    version: String,
    #[cfg(windows)]
    digest: String,
}

pub(super) fn prepare(release: &Release) -> Result<Staged> {
    let target = target()?;
    // Bind downloads to the exact version presented to the user, even if
    // another version arrives between clicking Check and clicking Update.
    let url = format!("{DOWNLOAD}/v{}/{ARCHIVE}", release.version);
    let bytes = fetch(&url, release.size, 120)?;
    stage(release, &bytes, &target)
}

fn stage(release: &Release, bytes: &[u8], target: &Path) -> Result<Staged> {
    ensure!(
        bytes.len() as u64 == release.size
            && format!("{:x}", Sha256::digest(bytes)) == release.sha256,
        "release checksum mismatch"
    );
    let dir = tempfile::Builder::new()
        .prefix(".airarco-update-")
        .tempdir_in(target.parent().context("missing parent")?)?;
    #[cfg(target_os = "linux")]
    let (candidate, output) = unpack_linux(bytes, &dir)?;
    #[cfg(windows)]
    let (candidate, digest, output) = windows::unpack(bytes, &dir)?;
    ensure!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).trim()
                == format!("AirArco {}", release.version),
        "incompatible executable or unexpected version"
    );
    Ok(Staged {
        dir,
        target: target.to_path_buf(),
        candidate,
        version: release.version.to_string(),
        #[cfg(windows)]
        digest,
    })
}

#[cfg(target_os = "linux")]
fn unpack_linux(bytes: &[u8], dir: &TempDir) -> Result<(PathBuf, std::process::Output)> {
    let candidate = dir.path().join("airarco");
    let mut archive = tar::Archive::new(GzDecoder::new(bytes).take(MAX_UNPACKED));
    let mut found = false;
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.path_bytes().as_ref() != b"AirArco/bin/airarco" {
            continue;
        }
        ensure!(
            !found
                && entry.header().entry_type().is_file()
                && (1..MAX_UNPACKED).contains(&entry.size()),
            "invalid binary entry"
        );
        found = true;
        let mut file = fs::File::create_new(&candidate)?;
        ensure!(
            io::copy(&mut entry, &mut file)? == entry.size(),
            "truncated binary"
        );
        file.set_permissions(fs::Permissions::from_mode(0o755))?;
        file.sync_all()?;
    }
    ensure!(found, "missing executable");
    let output = Command::new("timeout")
        .arg("10s")
        .arg(&candidate)
        .arg("--version")
        .output()?;
    Ok((candidate, output))
}

#[cfg(target_os = "linux")]
impl Staged {
    pub fn restart(self) -> Result<()> {
        ensure!(target()? == self.target, "installation changed");
        self.replace(|path| {
            // exec keeps the PID of the desktop agent (including systemd-run).
            Command::new(path)
                .arg("--tray")
                .env("AIRARCO_UPDATED", &self.version)
                .exec()
        })
    }

    fn replace(&self, restart: impl FnOnce(&Path) -> io::Error) -> Result<()> {
        let backup = self.target.with_file_name(".airarco-previous");
        let link = self.dir.path().join("previous");
        fs::hard_link(&self.target, &link)?;
        fs::rename(&link, &backup)?;
        fs::rename(&self.candidate, &self.target)?;
        // A successful exec never returns to run TempDir's destructor.
        let _ = fs::remove_dir(self.dir.path());
        let error = restart(&self.target);
        fs::rename(&backup, &self.target).context("could not restore previous version")?;
        bail!("failed to restart, previous version restored: {error}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use flate2::{Compression, write::GzEncoder};
    use serde_json::{Value, json};

    fn metadata(tag: &str) -> Value {
        json!({"tag_name":tag, "draft":false, "prerelease":false, "assets":[
            {"name":"install.sh","size":312},
            {"name":ARCHIVE,"size":1024,"digest":format!("sha256:{}", "a".repeat(64))}
        ]})
    }
    fn parse(value: &Value) -> Result<Option<Release>> {
        select(&serde_json::to_vec(value)?, &Version::new(0, 9, 0))
    }
    #[test]
    fn stable_releases_are_compared_numerically() {
        assert_eq!(
            parse(&metadata("v0.10.0")).unwrap().unwrap().version,
            Version::new(0, 10, 0)
        );
        for tag in ["v0.8.4", "v0.9.0", "v1.0.0-beta.3", "v1.2.0+local"] {
            assert!(parse(&metadata(tag)).unwrap().is_none());
        }
        for key in ["draft", "prerelease"] {
            let mut data = metadata("v1.0.0");
            data[key] = true.into();
            assert!(parse(&data).unwrap().is_none());
        }
        assert!(parse(&metadata("v1.0.0/other")).is_err());
    }
    #[test]
    fn missing_ambiguous_and_oversized_assets_are_rejected() {
        for (key, value) in [
            ("name", json!("install.sh")),
            ("digest", Value::Null),
            ("digest", json!("sha256:fake")),
            ("size", json!(MAX_ARCHIVE + 1)),
        ] {
            let mut data = metadata("v1.0.0");
            data["assets"][1][key] = value;
            assert!(parse(&data).is_err());
        }
        let mut data = metadata("v1.0.0");
        data["assets"][0] = data["assets"][1].clone();
        assert!(parse(&data).is_err());
    }

    #[cfg(target_os = "linux")]
    fn fixture(version: &str, copies: usize) -> (Release, Vec<u8>) {
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let script =
            format!("#!/bin/sh\ntest \"$1\" = --version || exit 1\necho 'AirArco {version}'\n");
        for _ in 0..copies {
            let mut header = tar::Header::new_gnu();
            header.set_size(script.len() as u64);
            header.set_cksum();
            tar.append_data(&mut header, "AirArco/bin/airarco", script.as_bytes())
                .unwrap();
        }
        let bytes = tar.into_inner().unwrap().finish().unwrap();
        (
            Release {
                version: Version::new(1, 2, 3),
                size: bytes.len() as u64,
                sha256: format!("{:x}", Sha256::digest(&bytes)),
            },
            bytes,
        )
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn bad_download_or_wrong_version_keeps_the_original_intact() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("airarco");
        fs::write(&exe, b"original").unwrap();
        let (release, mut bytes) = fixture("1.2.3", 1);
        bytes[5] ^= 1;
        assert!(stage(&release, &bytes, &exe).is_err());
        for (version, copies) in [("1.2.2", 1), ("1.2.3", 0), ("1.2.3", 2)] {
            let (release, bytes) = fixture(version, copies);
            assert!(stage(&release, &bytes, &exe).is_err());
        }
        assert_eq!(fs::read(&exe).unwrap(), b"original");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn restart_failure_rolls_back_an_atomic_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("airarco");
        fs::write(&exe, b"original").unwrap();
        let (release, bytes) = fixture("1.2.3", 1);
        let prepared = stage(&release, &bytes, &exe).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"original");
        let result = prepared.replace(|candidate| {
            assert!(
                fs::read_to_string(candidate)
                    .unwrap()
                    .contains("AirArco 1.2.3")
            );
            assert_eq!(
                fs::read(dir.path().join(".airarco-previous")).unwrap(),
                b"original"
            );
            io::Error::other("simulated exec failure")
        });
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("simulated exec failure")
        );
        assert_eq!(fs::read(exe).unwrap(), b"original");
    }
}
