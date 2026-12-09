//! Verify the exact named release checksum before using it as a trust anchor.
use super::{error, run_tool_cancellable, Client, PROVENANCE_LIMIT, RELEASES_URL, REPOSITORY};
use std::{
    fs::File,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
    time::Duration,
};

const OUTPUT_LIMIT: u64 = 64 * 1024;
const PACKAGE_LIMIT: u64 = 24 * 1024 * 1024;
const BINARY_LIMIT: u64 = 64 * 1024 * 1024;
const GH_VERSION: &str = "2.106.1";

pub(super) struct Verifier {
    work: tempfile::TempDir,
    executable_dir: Option<tempfile::TempDir>,
    gh: PathBuf,
}

impl Verifier {
    pub(super) fn prepare(client: &Client, cancel: Option<&AtomicBool>) -> Result<Self, String> {
        let mut verifier = Self {
            work: tempfile::tempdir().map_err(error)?,
            executable_dir: None,
            gh: client.gh.clone(),
        };
        let output = tempfile::tempfile().map_err(error)?;
        let check = run_tool_cancellable(
            verifier.command().args(["attestation", "verify", "--help"]),
            &output,
            OUTPUT_LIMIT,
            Duration::from_secs(10),
            cancel,
        )
        .and_then(|()| {
            let help = super::read_text(&output, OUTPUT_LIMIT)?;
            [
                "--bundle",
                "--source-ref",
                "--cert-identity",
                "--deny-self-hosted-runners",
            ]
            .iter()
            .all(|flag| help.contains(flag))
            .then_some(())
            .ok_or("GitHub CLI lacks release attestation verification.".into())
        });
        if check.is_err() {
            verifier.gh = verifier.fetch_pinned_cli(client, cancel).map_err(|error| {
                format!("Could not prepare release verification. Install a recent GitHub CLI or retry the download.\n{error}")
            })?;
        }
        Ok(verifier)
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.work.path().join(name)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.gh);
        command
            .env("GH_CONFIG_DIR", self.work.path())
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GH_ENTERPRISE_TOKEN")
            .env_remove("GITHUB_ENTERPRISE_TOKEN");
        command
    }

    pub(super) fn verify(
        &self,
        client: &Client,
        tag: &str,
        checksum: &Path,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), String> {
        let bundle_path = self.path("provenance.json");
        let bundle = File::create(&bundle_path).map_err(error)?;
        let url = format!("{RELEASES_URL}/download/{tag}/hedit-{tag}.provenance.json");
        run_tool_cancellable(
            &mut client.curl(&url, PROVENANCE_LIMIT),
            &bundle,
            PROVENANCE_LIMIT,
            Duration::from_secs(60),
            cancel,
        )
        .map_err(|error| format!("The exact release {tag} has no available provenance bundle. For a source build, configure a helper built from the same checkout.\n{error}"))?;

        let output = tempfile::tempfile().map_err(error)?;
        let source_ref = format!("refs/tags/{tag}");
        let identity =
            format!("https://github.com/{REPOSITORY}/.github/workflows/release.yml@{source_ref}");
        run_tool_cancellable(
            self.command()
                .args(["attestation", "verify"])
                .arg(checksum)
                .args(["--repo", REPOSITORY, "--hostname", "github.com", "--bundle"])
                .arg(bundle_path)
                .args([
                    "--cert-identity",
                    &identity,
                    "--source-ref",
                    &source_ref,
                    "--deny-self-hosted-runners",
                ]),
            &output,
            OUTPUT_LIMIT,
            Duration::from_secs(90),
            cancel,
        )
        .map_err(|error| format!("Release provenance could not be verified.\n{error}"))
    }

    fn fetch_pinned_cli(
        &mut self,
        client: &Client,
        cancel: Option<&AtomicBool>,
    ) -> Result<PathBuf, String> {
        let (platform, extension, digest) = pinned_package().ok_or(
            "There is no bundled verifier download for this platform. Install a recent GitHub CLI.",
        )?;
        self.executable_dir = executable_directory(self.work.path()).map_err(error)?;
        let executable_dir = self.executable_dir.as_ref().unwrap_or(&self.work);
        let gh = executable_dir
            .path()
            .join(if cfg!(windows) { "gh.exe" } else { "gh" });
        let name = format!("gh_{GH_VERSION}_{platform}.{extension}");
        let package = self.path(&name);
        let file = File::create(&package).map_err(error)?;
        let url = format!("https://github.com/cli/cli/releases/download/v{GH_VERSION}/{name}");
        run_tool_cancellable(
            &mut client.curl(&url, PACKAGE_LIMIT),
            &file,
            PACKAGE_LIMIT,
            Duration::from_secs(120),
            cancel,
        )?;
        drop(file);
        super::verify_checksum(&package, &format!("{digest}  {name}"), &name)
            .map_err(|e| format!("The pinned GitHub CLI package did not verify.\n{e}"))?;
        extract_cli(client, &package, &gh, platform, cancel)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o700)).map_err(error)?;
        }
        Ok(gh)
    }
}

#[cfg(unix)]
fn executable_directory(work: &Path) -> std::io::Result<Option<tempfile::TempDir>> {
    if allows_execution(work)? {
        return Ok(None);
    }

    // Keep downloaded data in the original temporary directory. Only the
    // verified executable goes into an owner-controlled location.
    let home = directories::BaseDirs::new().ok_or_else(|| {
        std::io::Error::other(
            "The temporary directory disallows execution and no home directory is available.",
        )
    })?;
    let home = std::fs::canonicalize(home.home_dir())?;
    check_executable_parent(&home)?;
    if !allows_execution(&home)? {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "The temporary and home directories both disallow execution. Install a compatible GitHub CLI on an executable volume.",
        ));
    }
    let directory = tempfile::Builder::new()
        .prefix(".hedit-release-verifier-")
        .tempdir_in(home)?;
    hedit_core::private_io::verify(&File::open(directory.path())?)?;
    Ok(Some(directory))
}

#[cfg(windows)]
fn executable_directory(_work: &Path) -> std::io::Result<Option<tempfile::TempDir>> {
    Ok(None)
}

#[cfg(unix)]
fn check_executable_parent(home: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let uid = rustix::process::geteuid().as_raw();
    for ancestor in home.ancestors() {
        let entry = std::fs::symlink_metadata(ancestor)?;
        if !entry.is_dir() || (entry.uid() != uid && entry.uid() != 0) || entry.mode() & 0o022 != 0
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "The temporary directory disallows execution and the home directory path is not private enough for the verifier.",
            ));
        }
        hedit_core::file_io::reject_extended_acl_grants(&File::open(ancestor)?)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn allows_execution(path: &Path) -> std::io::Result<bool> {
    let mount = rustix::fs::statvfs(path)?;
    Ok(!mount.f_flag.contains(rustix::fs::StatVfsMountFlags::NOEXEC))
}

#[cfg(target_os = "macos")]
fn allows_execution(path: &Path) -> std::io::Result<bool> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut mount = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: path is terminated and mount points to writable statfs storage.
    if unsafe { libc::statfs(path.as_ptr(), mount.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: statfs initialized the structure on success.
    Ok(unsafe { mount.assume_init() }.f_flags & libc::MNT_NOEXEC as u32 == 0)
}

// Digests are pinned to the upstream GitHub CLI release and are independent of
// the hedit release being verified.
fn pinned_package() -> Option<(&'static str, &'static str, &'static str)> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => (
            "linux_amd64",
            "tar.gz",
            "1bbab1a7006c882dcfb729ea48dd592958b0a681b38da26692018f941955266d",
        ),
        ("linux", "aarch64") => (
            "linux_arm64",
            "tar.gz",
            "b661012cb007e5bb27ddc95946c1a4280d266f93af0c99cae7623b7480b72024",
        ),
        ("macos", "x86_64") => (
            "macOS_amd64",
            "zip",
            "58e9120d5a62718d5e9f467478e58177fe27a5764c421181742bcd10d961a5ba",
        ),
        ("macos", "aarch64") => (
            "macOS_arm64",
            "zip",
            "629e8b6ea3d0e915091e65ef6477515c839885eba7c188383dc8773702c746d1",
        ),
        ("windows", "x86_64") => (
            "windows_amd64",
            "zip",
            "13a7ffb0aee8d0a172a6749916dd6d7b6b5013d4c3b08ef0533c6be769f61425",
        ),
        ("windows", "aarch64") => (
            "windows_arm64",
            "zip",
            "b52787c41fe94a0b38b33c703e24214fc74b05181f9f64d3c628e720e6867396",
        ),
        _ => return None,
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
fn extract_cli(
    client: &Client,
    package: &Path,
    gh: &Path,
    platform: &str,
    cancel: Option<&AtomicBool>,
) -> Result<(), String> {
    let output = File::create(gh).map_err(error)?;
    let member = format!("gh_{GH_VERSION}_{platform}/bin/gh");
    run_tool_cancellable(
        Command::new(&client.tar)
            .arg("-xOzf")
            .arg(package)
            .arg("--")
            .arg(member)
            .env_remove("TAR_OPTIONS"),
        &output,
        BINARY_LIMIT,
        Duration::from_secs(60),
        cancel,
    )
}

#[cfg(any(windows, target_os = "macos"))]
fn extract_cli(
    _client: &Client,
    package: &Path,
    gh: &Path,
    platform: &str,
    _cancel: Option<&AtomicBool>,
) -> Result<(), String> {
    use std::io::Read as _;
    let mut zip = zip::ZipArchive::new(File::open(package).map_err(error)?).map_err(error)?;
    let name = if cfg!(windows) {
        "bin/gh.exe".to_owned()
    } else {
        format!("gh_{GH_VERSION}_{platform}/bin/gh")
    };
    let entry = zip.by_name(&name).map_err(error)?;
    if entry.size() == 0 || entry.size() > BINARY_LIMIT {
        return Err("The GitHub CLI archive has an invalid executable size.".into());
    }
    let written = std::io::copy(
        &mut entry.take(BINARY_LIMIT + 1),
        &mut File::create(gh).map_err(error)?,
    )
    .map_err(error)?;
    if written == 0 || written > BINARY_LIMIT {
        return Err("The GitHub CLI executable exceeded its size limit.".into());
    }
    Ok(())
}
