//! Windows holds the running image open. A copy of the installed agent
//! doubles as the rollback binary and waits for the parent's process handle.
use super::{MAX_UNPACKED, Staged, Version};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Cursor, Read, Write},
    os::windows::{
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::{self, Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        QueryFullProcessImageNameW, WaitForSingleObject,
    },
    UI::Shell::IsUserAnAdmin,
};
use zip::ZipArchive;

const EXE: &str = "airarco.exe";
const BACKUP: &str = "airarco-previous.exe";
const READY: &[u8; 5] = b"READY";
const REPARSE_POINT: u32 = 0x400;

// These paths are always derived from this user's installation, never from
// the release metadata, archive entry names, shortcuts or command line.
pub(crate) fn installed_path() -> Result<PathBuf> {
    Ok(crate::update::local_app_data()?
        .join("Programs")
        .join("AirArco")
        .join(EXE))
}

fn installation_path(create: bool) -> Result<PathBuf> {
    // SAFETY: IsUserAnAdmin has no arguments or ownership requirements.
    ensure!(
        cfg!(target_arch = "x86_64") && unsafe { IsUserAnAdmin() } == 0,
        "unsupported or elevated installation"
    );
    let exe = installed_path()?;
    let dir = exe.parent().unwrap();
    let root = dir.parent().unwrap();
    for path in [root, dir] {
        if create && !path.try_exists()? {
            fs::create_dir(path)?;
        }
        let info = path.symlink_metadata()?;
        ensure!(
            info.is_dir() && info.file_attributes() & REPARSE_POINT == 0,
            "unexpected installation directory"
        );
    }
    Ok(exe)
}

fn installation() -> Result<PathBuf> {
    let path = installation_path(false)?;
    let info = path.symlink_metadata()?;
    ensure!(
        info.is_file()
            && !info.permissions().readonly()
            && info.file_attributes() & REPARSE_POINT == 0,
        "external installation"
    );
    Ok(path)
}

fn same_file(a: &Path, b: &Path) -> Result<bool> {
    Ok(a.canonicalize()?
        .as_os_str()
        .eq_ignore_ascii_case(b.canonicalize()?.as_os_str()))
}

pub(crate) fn target() -> Result<PathBuf> {
    let path = installation()?;
    ensure!(
        same_file(&env::current_exe()?, &path)?,
        "external installation"
    );
    // Confirm write access before offering an in-place update.
    tempfile::tempfile_in(path.parent().context("missing installation directory")?)?;
    Ok(path)
}

fn digest(path: &Path) -> Result<String> {
    let info = path.symlink_metadata()?;
    ensure!(
        info.is_file()
            && info.file_attributes() & REPARSE_POINT == 0
            && (1..MAX_UNPACKED).contains(&info.len()),
        "invalid executable"
    );
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path)?.take(MAX_UNPACKED), &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn extract(bytes: &[u8], candidate: &Path) -> Result<()> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    ensure!(!archive.has_duplicate_names(), "duplicate ZIP entries");
    // Compress-Archive has used both separator styles across PowerShell versions.
    let pos = archive.index_for_name_raw(b"AirArco/airarco.exe");
    let windows = archive.index_for_name_raw(br"AirArco\airarco.exe");
    ensure!(pos.is_none() || windows.is_none(), "ambiguous binary entry");
    let entry = archive.by_index(pos.or(windows).context("missing Windows executable")?)?;
    let size = entry.size();
    ensure!(
        entry.is_file()
            && !entry.is_symlink()
            && !entry.encrypted()
            && (1..MAX_UNPACKED).contains(&size),
        "invalid Windows executable"
    );
    let mut file = fs::File::create_new(candidate)?;
    ensure!(
        io::copy(&mut entry.take(size + 1), &mut file)? == size,
        "truncated Windows executable"
    );
    file.sync_all()?;
    Ok(())
}

pub(super) fn unpack(bytes: &[u8], dir: &TempDir) -> Result<(PathBuf, String, Output)> {
    let candidate = dir.path().join(EXE);
    extract(bytes, &candidate)?;
    let hash = digest(&candidate)?;
    let mut child = Command::new(&candidate)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Windows version check timed out");
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok((candidate, hash, child.wait_with_output()?))
}

#[derive(Serialize, Deserialize)]
enum Plan {
    Install { parent: u32 },
    Upgrade(Upgrade),
}

#[derive(Serialize, Deserialize)]
struct Upgrade {
    parent: u32,
    folder: String,
    version: String,
    digest: String,
}

impl Staged {
    pub fn restart(self) -> Result<()> {
        ensure!(
            target()? == self.target && digest(&self.candidate)? == self.digest,
            "installation changed"
        );
        let backup = self.target.with_file_name(BACKUP);
        let copy = self.dir.path().join(BACKUP);
        fs::copy(&self.target, &copy)?;
        ensure!(digest(&copy)? == digest(&self.target)?, "backup mismatch");
        fs::rename(copy, &backup)?;
        let plan = Upgrade {
            parent: process::id(),
            folder: self
                .dir
                .path()
                .file_name()
                .and_then(|s| s.to_str())
                .context("invalid staging folder")?
                .into(),
            version: self.version,
            digest: self.digest,
        };
        handoff(&backup, &Plan::Upgrade(plan))?;
        // The child owns cleanup from here. The caller exits the tray normally.
        let _ = self.dir.keep();
        Ok(())
    }
}

fn handoff(exe: &Path, plan: &Plan) -> Result<()> {
    let mut helper = Command::new(exe)
        .arg("--apply-update")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut out = helper.stdout.take().context("missing helper output")?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut response = [0; READY.len()];
        let _ = tx.send(out.read_exact(&mut response).is_ok() && response == *READY);
    });
    let mut input = helper.stdin.take().context("missing helper input")?;
    let sent = serde_json::to_writer(&mut input, plan);
    drop(input);
    if sent.is_err() || rx.recv_timeout(Duration::from_secs(15)) != Ok(true) {
        let _ = helper.kill();
        let _ = helper.wait();
        bail!("Windows updater failed before handoff");
    }
    Ok(())
}

// A portable copy is installed only on an explicit click. Never replace an
// existing installation or point a shortcut at a temporary staging path.
fn copy_new(source: &Path, target: &Path) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(target.parent().context("missing directory")?)?;
    io::copy(&mut fs::File::open(source)?, temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    ensure!(digest(source)? == digest(temp.path())?, "incomplete copy");
    temp.persist_noclobber(target)
        .context("Ya existe una instalación de AirArco o no se pudo guardar.")?;
    Ok(())
}

pub(crate) fn install_user() -> Result<()> {
    let target = installation_path(true)?;
    let source = env::current_exe()?;
    copy_new(&source, &target)?;
    if let Err(error) = handoff(
        &target,
        &Plan::Install {
            parent: process::id(),
        },
    ) {
        if digest(&target)? == digest(&source)? {
            let _ = fs::remove_file(&target);
        }
        return Err(error);
    }
    Ok(())
}

// Acquire the exact live process handle before asking the original tray to
// shut down. A reused PID or an unrelated process must not qualify.
fn open_parent(pid: u32) -> Result<(OwnedHandle, PathBuf)> {
    // SAFETY: OpenProcess returns a new handle or NULL. OwnedHandle closes it
    // exactly once, and the UTF-16 buffer remains live for the query.
    unsafe {
        let raw = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        ensure!(!raw.is_null(), "parent process unavailable");
        let parent = OwnedHandle::from_raw_handle(raw);
        let mut image = vec![0u16; 32768];
        let mut len = image.len() as u32;
        ensure!(
            QueryFullProcessImageNameW(raw, 0, image.as_mut_ptr(), &mut len) != 0,
            "parent image unavailable"
        );
        use std::os::windows::ffi::OsStringExt;
        let path = std::ffi::OsString::from_wide(&image[..len as usize]);
        Ok((parent, path.into()))
    }
}

fn wait_for_exit(parent: &OwnedHandle) -> Result<()> {
    io::stdout().write_all(READY)?;
    io::stdout().flush()?;
    // SAFETY: parent remains an owned, live synchronization handle for this wait.
    let wait = unsafe { WaitForSingleObject(parent.as_raw_handle(), 60_000) };
    ensure!(wait == WAIT_OBJECT_0, "tray shutdown timed out");
    Ok(())
}

fn staging_path(target: &Path, folder: &str) -> Result<PathBuf> {
    let suffix = folder
        .strip_prefix(".airarco-update-")
        .context("invalid staging folder")?;
    ensure!(
        !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_alphanumeric()),
        "invalid staging folder"
    );
    let path = target.with_file_name(folder);
    let info = path.symlink_metadata()?;
    ensure!(
        info.is_dir() && info.file_attributes() & REPARSE_POINT == 0,
        "unexpected staging directory"
    );
    Ok(path.join(EXE))
}

fn launch(path: &Path, version: Option<&str>) -> Result<()> {
    let mut app = Command::new(path);
    app.arg("--tray")
        .env_remove("AIRARCO_UPDATED")
        .env_remove("AIRARCO_UPDATE_FAILED");
    if let Some(v) = version {
        app.env("AIRARCO_UPDATED", v);
    } else {
        app.env("AIRARCO_UPDATE_FAILED", "1");
    }
    let mut process = app.spawn()?;
    // Detect immediate loader or initialization failures before committing.
    thread::sleep(Duration::from_secs(1));
    if let Some(exit) = process.try_wait()? {
        ensure!(exit.success(), "tray startup failed");
    }
    Ok(())
}

fn replace(
    target: &Path,
    candidate: &Path,
    version: &str,
    start: impl Fn(Option<&str>) -> Result<()>,
) -> Result<()> {
    let backup = target.with_file_name(BACKUP);
    ensure!(digest(target)? == digest(&backup)?, "installation changed");
    let deadline = Instant::now() + Duration::from_secs(6);
    // The parent exited, but shell indexing or an antivirus may briefly hold
    // the image open. Rename on the same filesystem keeps the original intact
    // if replacing the executable fails.
    while let Err(error) = fs::rename(candidate, target) {
        if Instant::now() >= deadline {
            start(None)?;
            return Err(error.into());
        }
        thread::sleep(Duration::from_millis(150));
    }
    if let Err(error) = start(Some(version)) {
        copy_new(&backup, candidate)?;
        fs::rename(candidate, target).context("could not restore previous version")?;
        start(None)?;
        return Err(error);
    }
    Ok(())
}

pub(crate) fn apply_update() -> Result<()> {
    let target = installation()?;
    let plan: Plan = serde_json::from_reader(io::stdin().lock().take(2048))?;
    let plan = match plan {
        Plan::Upgrade(plan) => plan,
        Plan::Install { parent } => {
            let (handle, source) = open_parent(parent)?;
            ensure!(
                same_file(&env::current_exe()?, &target)?
                    && !same_file(&source, &target)?
                    && digest(&source)? == digest(&target)?,
                "unexpected portable installation"
            );
            wait_for_exit(&handle)?;
            Command::new(target)
                .arg("--tray")
                .env_remove("AIRARCO_UPDATED")
                .spawn()?;
            return Ok(());
        }
    };
    let backup = target.with_file_name(BACKUP);
    ensure!(
        same_file(&env::current_exe()?, &backup)?,
        "unexpected helper"
    );
    let version = Version::parse(&plan.version)?;
    ensure!(
        version.pre.is_empty()
            && version.build.is_empty()
            && version > Version::parse(crate::update::VERSION)?,
        "invalid release version"
    );
    let candidate = staging_path(&target, &plan.folder)?;
    let (parent, source) = open_parent(plan.parent)?;
    ensure!(same_file(&source, &target)?, "unexpected parent image");
    let prior = digest(&backup)?;
    ensure!(
        digest(&candidate)? == plan.digest && prior == digest(&target)?,
        "handoff verification failed"
    );
    let result = (|| {
        wait_for_exit(&parent)?;
        ensure!(
            installation()? == target && digest(&target)? == prior,
            "installation changed during shutdown"
        );
        if !staging_path(&target, &plan.folder).is_ok_and(|path| path == candidate)
            || !digest(&candidate).is_ok_and(|sum| sum == plan.digest)
        {
            // The old tray is gone, but no replacement has taken place.
            launch(&target, None)?;
            bail!("verified candidate changed during shutdown");
        }
        replace(&target, &candidate, &plan.version, |v| launch(&target, v))
    })();
    // Never recursively remove a directory named by the handoff message.
    if staging_path(&target, &plan.folder).is_ok_and(|path| path == candidate) {
        if digest(&candidate).is_ok_and(|sum| sum == plan.digest) {
            let _ = fs::remove_file(&candidate);
        }
        if let Some(dir) = candidate.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn package(name: &str) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("AirArco/README.md", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"documentation").unwrap();
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(b"test binary").unwrap();
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn only_the_expected_exe_is_extracted() {
        for name in ["AirArco/airarco.exe", r"AirArco\airarco.exe"] {
            let dir = tempfile::tempdir().unwrap();
            let output = dir.path().join(EXE);
            extract(&package(name), &output).unwrap();
            assert_eq!(fs::read(output).unwrap(), b"test binary");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join(EXE);
        assert!(extract(&package("other/airarco.exe"), &output).is_err());
        assert!(extract(b"not a release", &output).is_err());
        assert!(!output.exists());
    }

    #[test]
    fn archive_checksum_failure_aborts_before_execution() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(EXE);
        fs::write(&target, b"original").unwrap();
        let bytes = package("AirArco/airarco.exe");
        let bad = super::super::Release {
            version: Version::new(1, 2, 3),
            size: bytes.len() as u64,
            sha256: "0".repeat(64),
        };
        assert!(super::super::stage(&bad, &bytes, &target).is_err());
        assert_eq!(fs::read(target).unwrap(), b"original");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn portable_copy_never_overwrites_an_installation() {
        let dir = tempfile::tempdir().unwrap();
        let portable = dir.path().join("portable.exe");
        let installed = dir.path().join(EXE);
        fs::write(&portable, b"first").unwrap();
        copy_new(&portable, &installed).unwrap();
        fs::write(&portable, b"second").unwrap();
        assert!(copy_new(&portable, &installed).is_err());
        assert_eq!(fs::read(&installed).unwrap(), b"first");
    }

    #[test]
    fn handoff_is_bound_to_the_expected_process_and_staging_folder() {
        let (_handle, image) = open_parent(process::id()).unwrap();
        assert!(same_file(&image, &env::current_exe().unwrap()).unwrap());
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(EXE);
        let name = ".airarco-update-J3Cu2D";
        fs::create_dir(dir.path().join(name)).unwrap();
        assert_eq!(
            staging_path(&exe, name).unwrap(),
            dir.path().join(name).join(EXE)
        );
        for bad in [
            "..",
            r".airarco-update-..\other",
            "C:\\temp",
            ".airarco-update-",
        ] {
            assert!(staging_path(&exe, bad).is_err());
        }
    }

    #[test]
    fn failed_restart_restores_and_relaunches_the_previous_executable() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join(EXE);
        let new = dir.path().join("incoming.exe");
        let backup = dir.path().join(BACKUP);
        fs::write(&old, b"old").unwrap();
        fs::write(&backup, b"old").unwrap();
        fs::write(&new, b"new").unwrap();
        let restored = std::cell::Cell::new(false);
        let result = replace(&old, &new, "1.0.0", |version| {
            if version.is_some() {
                assert_eq!(fs::read(&old)?, b"new");
                bail!("simulated startup failure");
            }
            assert_eq!(fs::read(&old)?, b"old");
            restored.set(true);
            Ok(())
        });
        assert!(result.is_err() && restored.get());
        assert_eq!(fs::read(&backup).unwrap(), b"old");
    }
}
