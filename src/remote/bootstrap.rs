//! Bounded SSH setup; helper bytes come from this installation or its exact release.
mod preview;
pub use preview::{browse_directories, DirectoryPreview};

use super::{diagnostics::SetupPhase, Config};
use crate::process_output::{self, WaitError};
use hedit_broker::workspace::{local_executable_stamp, Stamp};
use hedit_core::file_io;
use hedit_remote::client::{SetupInfo, SETUP_VERSION};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::Path,
    process::{Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const LIMIT: u64 = 64 * 1024;
const HELPER_LIMIT: u64 = 64 * 1024 * 1024;
const CACHE_MISS: &str = "HEDIT_CACHE_MISS";

#[derive(Debug)]
struct Account {
    uid: u32,
    home: String,
    os: &'static str,
    arch: &'static str,
}
impl Account {
    fn parse(value: &str) -> Result<Self, String> {
        let lines: Vec<_> = value.lines().collect();
        if lines.len() != 5 || lines[0] != "HEDIT_SETUP_V1" {
            return Err("Cannot identify the SSH account. Ensure its shell does not write startup messages to stdout.".into());
        }
        let uid = lines[1]
            .parse::<u32>()
            .map_err(|_| "Invalid remote account ID.")?;
        if uid == 0 {
            return Err("Automatic SSH setup requires a non-root SSH account. Choose a user alias in your SSH configuration.".into());
        }
        let os = match lines[2] {
            "Linux" => "linux",
            "Darwin" => "macos",
            _ => return Err("SSH helpers support Linux and macOS hosts.".into()),
        };
        let arch = match lines[3] {
            "x86_64" | "amd64" => "x86_64",
            "aarch64" | "arm64" => "aarch64",
            _ => return Err("SSH helpers support x86-64 and ARM64 hosts.".into()),
        };
        if os == "macos" && arch != "aarch64" {
            return Err("Automatic SSH setup on macOS requires Apple Silicon.".into());
        }
        absolute(lines[4])?;
        if lines[4] == "/" {
            return Err("The remote account needs its own home directory.".into());
        }
        Ok(Self {
            uid,
            home: lines[4].trim_end_matches('/').into(),
            os,
            arch,
        })
    }
    fn helper(&self) -> String {
        format!(
            "{}/.local/share/hedit/remote/{VERSION}/{}-{}/hedit-remote",
            self.home, self.os, self.arch
        )
    }
    fn asset(&self) -> String {
        format!("hedit-remote-{VERSION}-{}-{}", self.os, self.arch)
    }
    fn resolve(&self, mut config: Config, output: &str) -> Result<Config, String> {
        let info: SetupInfo =
            serde_json::from_str(output).map_err(|e| format!("Invalid SSH setup response: {e}"))?;
        let root = if config.root.is_empty() {
            self.home.clone()
        } else {
            config.root.clone()
        };
        let key = Sha256::digest(root.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let state = if config.target.state.is_empty() {
            format!("{}/.local/state/hedit/remote/{key}", self.home)
        } else {
            config.target.state.clone()
        };
        if info.version != VERSION
            || info.uid != self.uid
            || info.home != self.home
            || info.root != root
            || info.helper != self.helper()
            || info.state != state
        {
            return Err("The SSH setup response did not match the requested account, version, or workspace.".into());
        }
        config.root = info.root;
        config.target.helper = info.helper;
        config.target.state = info.state;
        config.validate()?;
        Ok(config)
    }
}

pub(super) fn absolute(value: &str) -> Result<(), String> {
    if !value.starts_with('/')
        || value.len() > 4096
        || value.contains(['\0', '\r', '\n'])
        || value.split('/').any(|c| c == ".." || c == ".")
    {
        return Err("Use an absolute remote path without parent components or line breaks.".into());
    }
    Ok(())
}
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Probe the authenticated account and check its cached helper in one
/// SSH session. The client validates the account header and setup receipt
/// before using any of their paths.
fn cached_probe(config: &Config) -> String {
    format!(
        r#"set -eu
uid=$(id -u)
os=$(uname -s)
arch=$(uname -m)
home=$HOME
printf 'HEDIT_SETUP_V1\n%s\n%s\n%s\n%s\n' "$uid" "$os" "$arch" "$home"
miss() {{ printf '%s\n' '{cache_miss}'; exit 0; }}
case "$uid" in 0|*[!0-9]*|'') miss ;; esac
case "$os" in Linux) platform=linux ;; Darwin) platform=macos ;; *) miss ;; esac
case "$arch" in x86_64|amd64) arch=x86_64 ;; aarch64|arm64) arch=aarch64 ;; *) miss ;; esac
case "$home" in /*) ;; *) miss ;; esac
case "$home/" in *'/../'*|*'/./'*) miss ;; esac
nl='
'
cr=$(printf '\r')
case "$home" in /|*/|*"$nl"*|*"$cr"*) miss ;; esac
LC_ALL=C
export LC_ALL
test "${{#home}}" -le 4096 || miss
path="$home"
for part in .local share hedit remote {version} "$platform-$arch"; do
    test -d "$path" && test ! -L "$path" || miss
    test -n "$(find "$path" -prune -user "$uid" ! -perm -0020 ! -perm -0002)" || miss
    path="$path/$part"
done
test -d "$path" && test ! -L "$path" || miss
test -n "$(find "$path" -prune -type d -user "$uid" -perm 0700)" || miss
helper="$path/hedit-remote"
test -f "$helper" && test -x "$helper" && test ! -L "$helper" || miss
test -n "$(find "$helper" -prune -type f -user "$uid" -perm 0700)" || miss
test "$("$helper" --version)" = {expected} || miss
test "$("$helper" --setup-version)" = {setup_version} || miss
exec "$helper" setup --workspace {workspace} --state {state}
"#,
        cache_miss = CACHE_MISS,
        version = quote(VERSION),
        expected = quote(&format!("hedit-remote {VERSION}")),
        workspace = quote(&config.root),
        state = quote(&config.target.state),
        setup_version = SETUP_VERSION,
    )
}

fn read_probe(output: &str) -> Result<(Account, Option<&str>), String> {
    let (header, split) = output
        .match_indices('\n')
        .nth(4)
        .map(|(at, _)| output.split_at(at))
        .ok_or("Cannot identify the SSH account or read the setup response.")?;
    let account = Account::parse(header)?;
    let setup = split.trim();
    if setup.is_empty() {
        return Err("The SSH setup response was empty.".into());
    }
    Ok((account, (setup != CACHE_MISS).then_some(setup)))
}

/// Install into the SSH user's private home directory; never invokes sudo or a package manager.
pub fn prepare(
    config: Config,
    cancel: &AtomicBool,
    progress: impl Fn(SetupPhase),
) -> Result<Config, String> {
    config.validate()?;
    if !config.managed {
        return Ok(config);
    }
    if !config.root.is_empty() {
        absolute(&config.root)?;
    }
    if !config.target.state.is_empty() {
        absolute(&config.target.state)?;
    }
    progress(SetupPhase::Connect);
    let (status, output) = run(config.setup_command(&cached_probe(&config))?, None, cancel)?;
    if !status.success() {
        return Err(output);
    }
    progress(SetupPhase::CheckHelper);
    let (account, setup) = read_probe(&output)?;
    if let Some(setup) = setup {
        progress(SetupPhase::OpenWorkspace);
        return account.resolve(config, setup);
    }

    let mut temporary = tempfile::Builder::new();
    temporary.prefix("hedit-ssh-helper-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let download = temporary.tempdir().map_err(|e| e.to_string())?;
    let input = match bundled(&account, cancel)? {
        Some(file) => file,
        None => {
            progress(SetupPhase::DownloadHelper);
            let asset = account.asset();
            let path = download.path().join(&asset);
            crate::update::Client::default().download_helper(VERSION, &asset, &path, cancel)?;
            File::open(path).map_err(|e| e.to_string())?
        }
    };
    progress(SetupPhase::InstallHelper);
    let command = format!(
        r#"set -eu
umask 077
uid=$(id -u)
test "$uid" != 0 && test "$uid" = {uid} || exit 1
test "$HOME" = {home} || exit 1
test -d "$HOME" && test ! -L "$HOME" || exit 1
test -n "$(find "$HOME" -prune -user "$uid" ! -perm -0020 ! -perm -0002)" || exit 1
stage=$(mktemp -d "$HOME/.hedit-setup.XXXXXXXX")
trap 'rm -f "$stage/hedit-remote"; rmdir "$stage"' 0
trap 'exit 1' 1 2 15
cat > "$stage/hedit-remote"
chmod 700 "$stage/hedit-remote"
if ! test "$("$stage/hedit-remote" --version)" = {expected} ||
   ! test "$("$stage/hedit-remote" --setup-version)" = {setup_version}; then
    printf '%s\n' 'The SSH helper is incompatible with this hedit build.' >&2
    exit 1
fi
"$stage/hedit-remote" setup --workspace {workspace} --state {state}
"#,
        uid = account.uid,
        home = quote(&account.home),
        expected = quote(&format!("hedit-remote {VERSION}")),
        setup_version = SETUP_VERSION,
        workspace = quote(&config.root),
        state = quote(&config.target.state),
    );
    let size = input.metadata().map_err(|e| e.to_string())?.len();
    if size == 0 || size > HELPER_LIMIT {
        return Err("Invalid SSH helper size.".into());
    }
    let (status, output) = run(config.setup_command(&command)?, Some(input), cancel)?;
    if !status.success() {
        return Err(format!(
            "Could not install the SSH helper for this user. {output}"
        ));
    }
    progress(SetupPhase::OpenWorkspace);
    account.resolve(config, &output)
}

fn bundled(account: &Account, cancel: &AtomicBool) -> Result<Option<File>, String> {
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    let parent = executable
        .parent()
        .ok_or("Cannot locate the editor installation.")?;
    // These are installation files, under the same trust boundary as the
    // adjacent native helper. Cross-platform source builds can stage exact
    // candidate binaries here without contacting the public release channel.
    let assets = parent.join("ssh-helpers");
    let asset = assets.join(account.asset());
    let packaged = trusted_helper_directory(&assets).and_then(|()| open_helper_file(&asset));
    match packaged {
        Ok((file, _)) => return Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "Cannot open the staged SSH helper {}: {error}",
                asset.display()
            ))
        }
    }
    if account.os != std::env::consts::OS || account.arch != std::env::consts::ARCH {
        return Ok(None);
    }
    let mut candidates = vec![parent.join("hedit-remote")];
    // Cargo's test executables live one directory below the development binaries.
    if cfg!(debug_assertions)
        && parent
            .file_name()
            .is_some_and(|s| s == "deps" || s == "examples")
    {
        if let Some(parent) = parent.parent() {
            candidates.push(parent.join("hedit-remote"));
        }
    }
    for path in candidates {
        if let Some(file) = matching_native_helper(&path, cancel) {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

fn matching_native_helper(path: &Path, cancel: &AtomicBool) -> Option<File> {
    let (file, stamp) = open_helper_file(path).ok()?;
    let version = format!("hedit-remote {VERSION}");
    let setup_version = SETUP_VERSION.to_string();
    let compatible = [
        ("--version", version.as_str()),
        ("--setup-version", setup_version.as_str()),
    ]
    .into_iter()
    .all(|(flag, expected)| {
        let mut command = file_io::command_for_pinned_file(path, &file);
        command.arg(flag);
        run(command, None, cancel)
            .is_ok_and(|(status, output)| status.success() && output.trim() == expected)
    });
    (compatible && open_helper_file(path).is_ok_and(|(_, current)| current == stamp))
        .then_some(file)
}

fn trusted_helper_directory(path: &Path) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Err(std::io::Error::other(
            "SSH helper assets require a real directory.",
        ));
    }
    trusted_helper_metadata(&metadata)
}

fn open_helper_file(path: &Path) -> std::io::Result<(File, Stamp)> {
    let file = file_io::open_pinned_regular(path)?;
    let stamp = local_executable_stamp(&file)?;
    file_io::reject_extended_acl_grants(&file)?;
    let metadata = file.metadata()?;
    if metadata.len() == 0 || metadata.len() > HELPER_LIMIT {
        return Err(std::io::Error::other("Invalid SSH helper size."));
    }
    trusted_helper_metadata(&metadata)?;
    Ok((file, stamp))
}

fn trusted_helper_metadata(metadata: &std::fs::Metadata) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = rustix::process::geteuid().as_raw();
        if ![0, uid, std::fs::metadata("/")?.uid()].contains(&metadata.uid())
            || metadata.mode() & 0o022 != 0
        {
            return Err(std::io::Error::other(
                "The SSH helper installation is writable by other users.",
            ));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::other(
                "The SSH helper installation cannot use reparse points.",
            ));
        }
    }
    Ok(())
}

fn run(
    mut command: Command,
    input: Option<File>,
    cancel: &AtomicBool,
) -> Result<(ExitStatus, String), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("SSH connection cancelled.".into());
    }
    let output = tempfile::tempfile().map_err(|e| e.to_string())?;
    let stderr = tempfile::tempfile().map_err(|e| e.to_string())?;
    command
        .stdin(input.map(Stdio::from).unwrap_or_else(Stdio::null))
        .stdout(output.try_clone().map_err(|e| e.to_string())?)
        .stderr(stderr.try_clone().map_err(|e| e.to_string())?);
    let timeout = super::askpass::setup_timeout(&command);
    let child = command.spawn().map_err(|e| e.to_string())?;
    let status = process_output::wait(
        child,
        (&output, LIMIT),
        (&stderr, LIMIT),
        timeout,
        Some(cancel),
    )
    .map_err(|error| match error {
        WaitError::Cancelled => "SSH connection cancelled.".into(),
        WaitError::TooLarge => "SSH setup output exceeded its size limit.".into(),
        WaitError::TimedOut => "SSH setup timed out.".into(),
        WaitError::Io(error) => error.to_string(),
    })?;
    let stream = if status.success() { &output } else { &stderr };
    let mut text = process_output::read_text(stream, LIMIT).map_err(|e| e.to_string())?;
    if text.trim().is_empty() && !status.success() {
        text =
            format!("SSH setup failed ({status}). Check the account's home directory permissions.");
    }
    Ok((status, text))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::time::{Duration, Instant};
    #[test]
    fn identifies_supported_accounts_and_refuses_root_and_malformed_probes() {
        let account = Account::parse("HEDIT_SETUP_V1\n1000\nLinux\naarch64\n/home/me").unwrap();
        assert_eq!(account.os, "linux");
        assert_eq!(account.arch, "aarch64");
        let account = Account::parse("HEDIT_SETUP_V1\n1000\nDarwin\narm64\n/Users/me").unwrap();
        assert_eq!(
            account.asset(),
            format!("hedit-remote-{VERSION}-macos-aarch64")
        );
        assert!(
            Account::parse("HEDIT_SETUP_V1\n1000\nDarwin\nx86_64\n/Users/me")
                .unwrap_err()
                .contains("Apple Silicon")
        );
        assert!(Account::parse("HEDIT_SETUP_V1\n0\nLinux\nx86_64\n/root")
            .unwrap_err()
            .contains("non-root"));
        for raw in [
            "login banner\nHEDIT_SETUP_V1\n1000\nLinux\nx86_64\n/home/me",
            "HEDIT_SETUP_V1\n1000\nWindows\nx86_64\n/home/me",
            "HEDIT_SETUP_V1\n1000\nLinux\nx86_64\n/home/me/../other",
        ] {
            assert!(Account::parse(raw).is_err());
        }
    }
    #[test]
    fn cancellation_prevents_starting_a_process() {
        assert!(
            run(Command::new("does-not-exist"), None, &AtomicBool::new(true))
                .unwrap_err()
                .contains("cancelled")
        );
    }
    #[cfg(unix)]
    #[test]
    fn bundled_native_helper_can_be_hard_linked_by_the_installation() {
        use std::{fs, os::unix::fs::PermissionsExt};

        let directory = tempfile::tempdir().unwrap();
        let built_helper = directory.path().join("hedit-remote-artifact");
        let bundled_helper = directory.path().join("hedit-remote");
        fs::write(
            &built_helper,
            format!(
                r#"#!/bin/sh
case "$1" in
    --version) printf '%s\n' 'hedit-remote {VERSION}' ;;
    --setup-version) printf '%s\n' '{SETUP_VERSION}' ;;
    *) exit 1 ;;
esac
"#
            ),
        )
        .unwrap();
        fs::set_permissions(&built_helper, fs::Permissions::from_mode(0o700)).unwrap();
        fs::hard_link(&built_helper, &bundled_helper).unwrap();

        let file = matching_native_helper(&bundled_helper, &AtomicBool::new(false)).unwrap();
        assert_eq!(
            local_executable_stamp(&file).unwrap(),
            local_executable_stamp(&File::open(&built_helper).unwrap()).unwrap()
        );
        assert!(hedit_broker::workspace::local_file_identity(&file).is_err());
    }
    #[test]
    fn setup_replies_cannot_change_account_version_workspace_or_install_location() {
        let account = Account::parse("HEDIT_SETUP_V1\n1000\nLinux\nx86_64\n/home/me").unwrap();
        let config = Config {
            target: hedit_remote::client::SshTarget {
                routing: Default::default(),
                host: "devbox".into(),
                user: None,
                port: 0,
                config: None,
                helper: String::new(),
                state: String::new(),
            },
            root: String::new(),
            managed: true,
            interactive_auth: false,
            takeover: false,
        };
        let key = Sha256::digest(b"/home/me")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let info = SetupInfo {
            version: VERSION.into(),
            uid: 1000,
            home: "/home/me".into(),
            root: "/home/me".into(),
            helper: account.helper(),
            state: format!("/home/me/.local/state/hedit/remote/{key}"),
        };
        let value = serde_json::to_value(info).unwrap();
        let resolved = account.resolve(config.clone(), &value.to_string()).unwrap();
        assert_eq!(resolved.root, "/home/me");
        assert!(resolved.managed);
        for (field, wrong) in [
            ("uid", serde_json::json!(0)),
            ("version", serde_json::json!("0.0.1")),
            ("home", serde_json::json!("/home/other")),
            ("root", serde_json::json!("/etc")),
            ("helper", serde_json::json!("/usr/bin/hedit-remote")),
            ("state", serde_json::json!("/tmp/state")),
        ] {
            let mut invalid = value.clone();
            invalid[field] = wrong;
            assert!(
                account
                    .resolve(config.clone(), &invalid.to_string())
                    .is_err(),
                "{field}"
            );
        }
        let mut custom = config.clone();
        custom.target.state = "/private/existing-recovery".into();
        let mut response = value.clone();
        response["state"] = serde_json::json!(custom.target.state);
        assert_eq!(
            account
                .resolve(custom, &response.to_string())
                .unwrap()
                .target
                .state,
            "/private/existing-recovery"
        );
    }
    #[cfg(unix)]
    #[test]
    fn setup_process_output_is_bounded_and_running_work_can_be_cancelled() {
        for script in [
            "head -c 131072 /dev/zero",
            "head -c 131072 /dev/zero >&2",
            "head -c 131072 /dev/zero; exit 1",
        ] {
            let mut oversized = Command::new("sh");
            oversized.args(["-c", script]);
            assert!(run(oversized, None, &AtomicBool::new(false))
                .unwrap_err()
                .contains("size limit"));
        }
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            flag.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        let mut command = Command::new("sh");
        command.args(["-c", "exec sleep 10"]);
        assert!(run(command, None, &cancel)
            .unwrap_err()
            .contains("cancelled"));
        thread.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
