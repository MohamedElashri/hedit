//! Managed files are private to hedit. External executables are never removed.
use super::{cache, error};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const DOWNLOAD_LIMIT: u64 = 256 * 1024 * 1024;
const EXPANDED_LIMIT: u64 = 512 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub languages: Vec<String>,
    pub repository: String,
    pub requirements: String,
}
pub fn catalog() -> Vec<CatalogEntry> {
    let entries = [
        (
            "rust-analyzer",
            "Rust",
            "rust",
            "rust-lang/rust-analyzer",
            "Rust toolchain and project dependencies",
        ),
        (
            "clangd",
            "C / C++",
            "c,cpp,cuda",
            "clangd/clangd",
            "C/C++ toolchain; compile_commands.json recommended",
        ),
        (
            "ty",
            "Python · ty",
            "python",
            "astral-sh/ty",
            "Python environment and project dependencies",
        ),
        (
            "ruff",
            "Python · Ruff",
            "python",
            "astral-sh/ruff",
            "Python linting and formatting; works alongside ty",
        ),
        (
            "lua-language-server",
            "Lua",
            "lua",
            "LuaLS/lua-language-server",
            "Lua project; bundled runtime included",
        ),
        (
            "tombi",
            "TOML · Tombi",
            "toml",
            "tombi-toml/tombi",
            "TOML completion, validation and formatting",
        ),
        (
            "gopls",
            "Go",
            "go",
            "",
            "Install gopls with your Go toolchain, then detect its executable",
        ),
        (
            "typescript-language-server",
            "JavaScript / TypeScript",
            "javascript,typescript",
            "",
            "Install typescript and typescript-language-server with npm",
        ),
        (
            "vscode-html-language-server",
            "HTML",
            "html",
            "",
            "Install vscode-langservers-extracted with npm",
        ),
        (
            "vscode-css-language-server",
            "CSS",
            "css",
            "",
            "Install vscode-langservers-extracted with npm",
        ),
        (
            "vscode-json-language-server",
            "JSON",
            "json",
            "",
            "Install vscode-langservers-extracted with npm",
        ),
        (
            "yaml-language-server",
            "YAML",
            "yaml",
            "",
            "Install yaml-language-server with npm",
        ),
        (
            "bash-language-server",
            "Shell",
            "shell",
            "",
            "Install bash-language-server with npm",
        ),
        (
            "taplo",
            "TOML · Taplo",
            "toml",
            "",
            "Install a Taplo build with language-server support",
        ),
        (
            "pylsp",
            "Python · pylsp",
            "python",
            "",
            "Install python-lsp-server in your Python environment",
        ),
    ];
    entries
        .into_iter()
        .map(
            |(id, name, languages, repository, requirements)| CatalogEntry {
                id: id.into(),
                name: name.into(),
                languages: languages.split(',').map(str::to_owned).collect(),
                repository: repository.into(),
                requirements: requirements.into(),
            },
        )
        .collect()
}
pub fn default_arguments(id: &str) -> Vec<String> {
    match id {
        "ty" | "ruff" => vec!["server".into()],
        "tombi" => vec!["lsp".into()],
        "taplo" => vec!["lsp".into(), "stdio".into()],
        "bash-language-server" => vec!["start".into()],
        "typescript-language-server"
        | "vscode-html-language-server"
        | "vscode-css-language-server"
        | "vscode-json-language-server"
        | "yaml-language-server" => vec!["--stdio".into()],
        _ => vec![],
    }
}
/// Defaults for a new registration; existing registrations retain their settings.
pub fn preset(id: &str) -> Registration {
    let mut registration = Registration {
        languages: catalog()
            .into_iter()
            .find(|e| e.id == id)
            .map(|e| e.languages)
            .unwrap_or_default(),
        initialization_options: Some(serde_json::json!({})),
        ..Registration::default()
    };
    registration.arguments = catalog()
        .iter()
        .find(|e| e.id == id)
        .filter(|e| e.repository.is_empty())
        .map(|_| default_arguments(id));
    let section = match id {
        "lua-language-server" => Some("Lua"),
        "vscode-html-language-server" => Some("html"),
        "vscode-css-language-server" => Some("css"),
        "vscode-json-language-server" => Some("json"),
        "yaml-language-server" => Some("yaml"),
        "bash-language-server" => Some("bashIde"),
        _ => None,
    };
    if let Some(section) = section {
        registration.configuration = serde_json::json!({(section):{}});
    }
    if id == "typescript-language-server" {
        registration.configuration = serde_json::json!({"typescript":{},"javascript":{}});
    }
    if id == "ty" {
        registration.priority = 50;
        registration.features.formatting = false;
    }
    if id == "ruff" {
        registration.features = Features {
            completion: false,
            hover: false,
            definition: false,
            references: false,
            ..Features::default()
        };
        registration.initialization_options = Some(serde_json::json!({"settings":{}}));
    }
    registration
}
/// Find a preset executable on this host. Never searches relative PATH entries.
/// Detection does not launch the program or change a registration.
pub fn detect(id: &str) -> Result<PathBuf, String> {
    if !catalog().iter().any(|e| e.id == id) {
        return Err("Detection requires a known server preset; enter an absolute executable path for custom servers.".into());
    }
    let path = std::env::var_os("PATH").ok_or("PATH is not available on this host.")?;
    detect_in(id, &path)
}
fn detect_in(id: &str, path: &std::ffi::OsStr) -> Result<PathBuf, String> {
    let mut names = vec![id.to_owned()];
    if cfg!(windows) {
        // Shell wrappers (.cmd/.bat) are not direct stdio executables. A native
        // .exe or an explicit runtime launch is required for predictable argv.
        names = vec![format!("{id}.exe")];
    }
    for directory in std::env::split_paths(path)
        .take(512)
        .filter(|p| p.is_absolute())
    {
        for name in &names {
            let candidate = directory.join(name);
            if !candidate.is_file() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if !fs::metadata(&candidate).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) {
                    continue;
                }
            }
            return Ok(candidate);
        }
    }
    Err(format!("{id} was not found on this host's PATH. Install it separately or choose an absolute executable path."))
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Features {
    pub completion: bool,
    pub hover: bool,
    pub definition: bool,
    pub references: bool,
    pub formatting: bool,
    pub rename: bool,
    pub quick_fixes: bool,
    pub diagnostics: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic_highlighting: Option<bool>,
}
impl Default for Features {
    fn default() -> Self {
        Self {
            completion: true,
            hover: true,
            definition: true,
            references: true,
            formatting: true,
            rename: true,
            quick_fixes: true,
            diagnostics: true,
            semantic_highlighting: None,
        }
    }
}
impl Features {
    pub fn any_enabled(&self) -> bool {
        self.completion
            || self.hover
            || self.definition
            || self.references
            || self.rename
            || self.quick_fixes
            || self.formatting
            || self.diagnostics
            || self.semantic_highlighting == Some(true)
    }
    pub fn semantic_highlighting(&self) -> bool {
        // A saved configuration with every feature disabled keeps its server stopped.
        self.semantic_highlighting
            .unwrap_or_else(|| self.any_enabled())
    }
    pub fn enabled(&self, feature: super::Feature) -> bool {
        match feature {
            super::Feature::Completion | super::Feature::SignatureHelp => self.completion,
            super::Feature::Hover => self.hover,
            super::Feature::Definition => self.definition,
            super::Feature::References => self.references,
            super::Feature::Formatting => self.formatting,
            super::Feature::Rename => self.rename,
            super::Feature::QuickFixes => self.quick_fixes,
            super::Feature::SemanticTokens => self.semantic_highlighting(),
            super::Feature::InlayHints => true,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launch {
    pub executable: PathBuf,
    #[serde(default)]
    pub arguments: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub version: String,
    pub digest: String,
    pub source: String,
    pub directory: String,
    pub executable: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable_digest: Option<String>,
    #[serde(default)]
    pub arguments: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Registration {
    pub languages: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_language_id: Option<String>,
    pub enabled: bool,
    pub external: Option<Launch>,
    pub managed: Option<Receipt>,
    pub configuration: serde_json::Value,
    /// None retains the pre-0.5.2 behavior of using configuration at initialize.
    pub initialization_options: Option<serde_json::Value>,
    pub arguments: Option<Vec<String>>,
    pub environment: BTreeMap<String, String>,
    pub root_markers: Vec<String>,
    pub priority: i16,
    pub features: Features,
    pub workspaces: BTreeMap<String, bool>,
}
impl Default for Registration {
    fn default() -> Self {
        Self {
            languages: vec![],
            protocol_language_id: None,
            enabled: true,
            external: None,
            managed: None,
            configuration: serde_json::json!({}),
            workspaces: BTreeMap::new(),
            initialization_options: None,
            arguments: None,
            environment: BTreeMap::new(),
            root_markers: vec![],
            priority: 0,
            features: Features::default(),
        }
    }
}
impl Registration {
    pub fn enabled_at(&self, root: &Path) -> bool {
        self.workspaces
            .get(&root.to_string_lossy().into_owned())
            .copied()
            .unwrap_or(self.enabled)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Installed {
    pub id: String,
    pub registration: Registration,
}
#[derive(Default)]
pub(super) struct RegistrationCache(BTreeMap<String, (cache::Version, Arc<Registration>)>);

#[derive(Clone)]
pub struct Manager {
    root: PathBuf,
}
impl Manager {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn validate_id(id: &str) -> Result<(), String> {
        let conventional = !id.is_empty()
            && id.len() <= 80
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !conventional && !qualified_language_id(id) {
            return Err(
                "Use a server ID of 1–80 letters, digits, underscores or hyphens, or an extension language ID.".into(),
            );
        }
        Ok(())
    }
    fn directory(&self, id: &str) -> Result<PathBuf, String> {
        Self::validate_id(id)?;
        Ok(self.root.join(id))
    }
    fn prepare(&self, id: &str) -> Result<PathBuf, String> {
        let dir = self.directory(id)?;
        create_server_directories(&self.root)?;
        let _root = crate::private_io::open_state_directory(&self.root).map_err(error)?;
        create_server_directories(&dir)?;
        crate::private_io::open_state_directory(&dir).map_err(error)?;
        Ok(dir)
    }
    fn lock(&self, id: &str, shared: bool) -> Result<File, String> {
        let dir = self.prepare(id)?;
        let lock_path = dir.join("lock");
        let file = crate::file_io::open_regular_lock(&lock_path, true).map_err(error)?;
        crate::private_io::verify_state_file(&file).map_err(error)?;
        // Concurrent fork/exec briefly inherits other threads' CLOEXEC
        // descriptors. Allow that transient lease to close before reporting a
        // genuinely busy installation; all acquisition happens on workers.
        let started = Instant::now();
        loop {
            match if shared{file.try_lock_shared()}else{file.try_lock()}{
                Ok(())=>return Ok(file),
                Err(_) if started.elapsed()<Duration::from_millis(250)=>std::thread::sleep(Duration::from_millis(5)),
                Err(_)=>return Err("This server is in use or being changed by another hedit window. Stop it there and retry.".into()),
            }
        }
    }
    pub fn list(&self) -> Result<Vec<Installed>, String> {
        Ok(self
            .list_with(|id| self.read(id))?
            .into_iter()
            .map(|(id, registration)| Installed { id, registration })
            .collect())
    }

    pub(super) fn list_cached(
        &self,
        cache: &mut RegistrationCache,
    ) -> Result<Vec<(String, Arc<Registration>)>, String> {
        let mut next = BTreeMap::new();
        let registrations = self.list_with(|id| {
            let Some((path, file)) = self.open_registration(id)? else {
                return Ok(None);
            };
            let current = cache::file(&file);
            if let Some((version, registration)) = cache
                .0
                .get(id)
                .filter(|(version, _)| Some(*version) == current)
            {
                next.insert(id.to_owned(), (*version, registration.clone()));
                return Ok(Some(registration.clone()));
            }
            let registration = Arc::new(Self::read_registration(
                id,
                &path,
                file.try_clone().map_err(error)?,
            )?);
            if let Some(version) = current.filter(|&version| cache::file(&file) == Some(version)) {
                next.insert(id.to_owned(), (version, registration.clone()));
            }
            Ok(Some(registration))
        })?;
        cache.0 = next;
        Ok(registrations)
    }

    fn list_with<T>(
        &self,
        mut load: impl FnMut(&str) -> Result<Option<T>, String>,
    ) -> Result<Vec<(String, T)>, String> {
        if !self.root.exists() {
            return Ok(vec![]);
        }
        let mut entries = vec![];
        for entry in fs::read_dir(&self.root).map_err(error)? {
            let entry = entry.map_err(error)?;
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if Self::validate_id(&id).is_err() || !entry.file_type().map_err(error)?.is_dir() {
                continue;
            }
            if let Some(registration) = load(&id)? {
                entries.push((id, registration));
            }
            if entries.len() > 128 {
                return Err("Too many registered language servers.".into());
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(entries)
    }

    fn open_registration(&self, id: &str) -> Result<Option<(PathBuf, File)>, String> {
        let path = self.directory(id)?.join("server.json");
        match crate::file_io::open_regular_nofollow(&path) {
            Ok(file) => {
                crate::private_io::verify_state_file(&file).map_err(error)?;
                Ok(Some((path, file)))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(error(e)),
        }
    }

    fn read_registration(id: &str, path: &Path, file: File) -> Result<Registration, String> {
        let data = crate::file_io::read_bounded(file, 1024 * 1024).map_err(error)?;
        let registration: Registration =
            serde_json::from_slice(&data).map_err(|e| format!("{}: {e}", path.display()))?;
        validate(&registration)?;
        validate_registration_id(id, &registration)?;
        Ok(registration)
    }

    pub fn read(&self, id: &str) -> Result<Option<Registration>, String> {
        self.open_registration(id)?
            .map(|(path, file)| Self::read_registration(id, &path, file))
            .transpose()
    }
    pub fn configure(&self, id: &str, registration: Registration) -> Result<(), String> {
        self.configure_inner(id, registration, false)
    }
    pub(crate) fn register(&self, id: &str, registration: Registration) -> Result<(), String> {
        self.configure_inner(id, registration, true)
    }
    fn configure_inner(
        &self,
        id: &str,
        mut registration: Registration,
        create_only: bool,
    ) -> Result<(), String> {
        validate(&registration)?;
        validate_registration_id(id, &registration)?;
        let _lock = self.lock(id, false)?;
        let existing = self.read(id)?;
        if create_only && existing.is_some() {
            return Err(format!(
                "Language server '{id}' is already registered. Use Configure to edit it."
            ));
        }
        // Receipts can only be created by a verified managed installation.
        registration.managed = existing.and_then(|r| r.managed);
        self.write(id, &registration)
    }
    fn write(&self, id: &str, registration: &Registration) -> Result<(), String> {
        validate(registration)?;
        let dir = self.prepare(id)?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir).map_err(error)?;
        serde_json::to_writer_pretty(&mut temp, registration).map_err(error)?;
        temp.flush().map_err(error)?;
        temp.as_file().sync_all().map_err(error)?;
        temp.persist(dir.join("server.json")).map_err(error)?;
        sync_dir(&dir)
    }
    pub fn launch(&self, id: &str) -> Result<(Launch, File), String> {
        self.launch_checked(id)
            .map(|(launch, lease, _)| (launch, lease))
    }

    pub(crate) fn launch_checked(
        &self,
        id: &str,
    ) -> Result<(Launch, File, Option<ManagedImage>), String> {
        let lease = self.lock(id, true)?;
        let registration = self
            .read(id)?
            .ok_or("Server is not installed or registered.")?;
        let (mut launch, image) = if let Some(external) = registration.external {
            (external, None)
        } else if let Some(r) = registration.managed {
            let image = self.verified_image(id, &r)?;
            (
                Launch {
                    executable: image.path.clone(),
                    arguments: r.arguments,
                },
                Some(image),
            )
        } else {
            return Err(
                "Server is not installed. Select Install or configure an executable.".into(),
            );
        };
        if let Some(arguments) = registration.arguments {
            launch.arguments = arguments;
        }
        if !launch.executable.is_absolute() {
            return Err("Choose an absolute executable path.".into());
        }
        if image.is_none() {
            let metadata = fs::metadata(&launch.executable)
                .map_err(|e| format!("{}: {e}", launch.executable.display()))?;
            if !metadata.is_file() {
                return Err("Language server must be a regular executable file.".into());
            }
        }
        Ok((launch, lease, image))
    }

    fn verified_image(&self, id: &str, receipt: &Receipt) -> Result<ManagedImage, String> {
        let expected = receipt.executable_digest.as_deref().ok_or(
            "The managed server needs verification. Choose Verify installed version in Language Servers before starting it.",
        )?;
        let base = self.directory(id)?.join(&receipt.directory);
        let image = managed_image(&base, &receipt.executable)?;
        if image_digest(&image.file)? != expected {
            return Err(
                "The managed server executable changed. Reinstall the server before running it."
                    .into(),
            );
        }
        Ok(image)
    }

    pub fn verify(
        &self,
        id: &str,
        cancel: &AtomicBool,
        progress: impl Fn(&str),
    ) -> Result<(), String> {
        let lease = self.lock(id, true)?;
        let receipt = self
            .read(id)?
            .and_then(|registration| registration.managed)
            .ok_or("There is no managed installation to verify.")?;
        check_cancel(cancel)?;
        if receipt.executable_digest.is_some() {
            self.verified_image(id, &receipt)?;
            return Ok(());
        }
        drop(lease);
        progress("Verifying recorded release…");
        self.verify_legacy(id, &receipt, cancel, download).map_err(|detail| {
            format!("Cannot verify the installed language server: {detail} Use Update / Repair to install a verified release.")
        })
    }

    fn verify_legacy(
        &self,
        id: &str,
        legacy: &Receipt,
        cancel: &AtomicBool,
        fetch: impl FnOnce(&str, &Path, u64, &AtomicBool) -> Result<(), String>,
    ) -> Result<(), String> {
        check_cancel(cancel)?;
        let package = Package::legacy(id, legacy, std::env::consts::OS, std::env::consts::ARCH)?;
        let directory = self.prepare(id)?;
        // The installer removes abandoned staging directories. Use a distinct
        // prefix while fetching without an exclusive registration lock.
        let stage = crate::private_io::temp_directory(&directory, ".verify-").map_err(error)?;
        let archive = stage.path().join("package");
        fetch(&package.url, &archive, DOWNLOAD_LIMIT, cancel)?;
        verify_archive(&archive, &package.digest, package.size, cancel)?;
        let unpacked = stage.path().join("files");
        create_server_directories(&unpacked)?;
        unpack(&archive, &unpacked, &package, cancel)?;
        let expected = image_digest(&managed_image(&unpacked, &package.executable)?.file)?;

        let _lock = self.lock(id, false)?;
        let mut registration = self.read(id)?.ok_or("Server is no longer installed.")?;
        let current = registration
            .managed
            .as_mut()
            .ok_or("Server is no longer installed.")?;
        if current.executable_digest.is_some() {
            self.verified_image(id, current)?;
            return Ok(());
        }
        if current != legacy {
            return Err("The installation changed during verification.".into());
        }
        let image = managed_image(&directory.join(&current.directory), &current.executable)?;
        if image_digest(&image.file)? != expected {
            return Err("The installed executable differs from its verified release.".into());
        }
        check_cancel(cancel)?;
        current.executable_digest = Some(expected);
        self.write(id, &registration)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let _lock = self.lock(id, false)?;
        let dir = self.directory(id)?;
        // Unregister atomically first. Cleanup only installation directories
        // created by hedit; never follow receipt paths to external files.
        let path = dir.join("server.json");
        if path.exists() {
            fs::remove_file(path).map_err(error)?;
            sync_dir(&dir)?;
        }
        for entry in fs::read_dir(&dir).map_err(error)? {
            let entry = entry.map_err(error)?;
            if entry.file_name().to_string_lossy().starts_with("install-")
                && entry.file_type().map_err(error)?.is_dir()
            {
                fs::remove_dir_all(entry.path()).map_err(error)?;
            }
        }
        Ok(())
    }
    pub fn install(
        &self,
        id: &str,
        cancel: &AtomicBool,
        progress: impl Fn(&str),
    ) -> Result<(), String> {
        let entry = managed_catalog_entry(id)
            .ok_or("This server has no managed installer; configure an existing executable.")?;
        let _lock = self.lock(id, false)?;
        let dir = self.prepare(id)?;
        for entry in fs::read_dir(&dir).map_err(error)?.flatten() {
            if entry.file_name().to_string_lossy().starts_with(".staging-")
                && entry.file_type().is_ok_and(|t| t.is_dir())
            {
                fs::remove_dir_all(entry.path()).map_err(error)?;
            }
        }
        let stage = crate::private_io::temp_directory(&dir, ".staging-").map_err(error)?;
        progress("Resolving release…");
        let metadata = stage.path().join("release.json");
        download(
            &format!(
                "https://api.github.com/repos/{}/releases/latest",
                entry.repository
            ),
            &metadata,
            2 * 1024 * 1024,
            cancel,
        )?;
        let value: serde_json::Value = serde_json::from_slice(
            &crate::file_io::read_bounded(File::open(metadata).map_err(error)?, 2 * 1024 * 1024)
                .map_err(error)?,
        )
        .map_err(error)?;
        let package = Package::resolve(
            id,
            &entry.repository,
            &value,
            std::env::consts::OS,
            std::env::consts::ARCH,
        )?;
        progress("Downloading and verifying…");
        let archive = stage.path().join("package");
        download(&package.url, &archive, DOWNLOAD_LIMIT, cancel)?;
        self.activate(id, &package, &archive, cancel, progress)
    }
    fn activate(
        &self,
        id: &str,
        package: &Package,
        archive: &Path,
        cancel: &AtomicBool,
        progress: impl Fn(&str),
    ) -> Result<(), String> {
        verify_archive(archive, &package.digest, package.size, cancel)?;
        progress("Installing…");
        let dir = self.prepare(id)?;
        let stage = crate::private_io::temp_directory(&dir, "install-").map_err(error)?;
        unpack(archive, stage.path(), package, cancel)?;
        let executable = stage.path().join(&package.executable);
        if !executable.is_file() {
            return Err("The server archive does not contain its executable.".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).map_err(error)?;
        }
        check_cancel(cancel)?;
        let image = managed_image(stage.path(), &package.executable)?;
        let executable_digest = image_digest(&image.file)?;
        if package.probe {
            progress("Checking executable…");
            probe_command(
                image.command()?,
                &executable,
                cancel,
                Duration::from_secs(10),
            )?;
        }
        drop(image);
        let mut registration = self.read(id)?.unwrap_or_else(|| preset(id));
        if registration.languages.is_empty() {
            registration.languages = catalog()
                .into_iter()
                .find(|e| e.id == id)
                .unwrap()
                .languages;
        }
        registration.external = None;
        let receipt = Receipt {
            version: package.version.clone(),
            digest: package.digest.clone(),
            source: package.url.clone(),
            directory: stage
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            executable: package.executable.clone(),
            executable_digest: Some(executable_digest),
            arguments: default_arguments(id),
        };
        let previous = registration.managed.as_ref().map(|r| r.directory.clone());
        let current = receipt.directory.clone();
        registration.managed = Some(receipt);
        sync_tree_dirs(stage.path(), cancel)?;
        // Keep the immutable directory before publishing its receipt. A crash
        // can leave an unused installation, never a receipt to deleted files.
        progress("Activating…");
        check_cancel(cancel)?;
        let _installed = stage.keep();
        // A write error can occur after the receipt was atomically replaced
        // (for example during directory sync). Preserve the candidate in that
        // uncertain case so a published receipt never points to deleted files.
        self.write(id,&registration).map_err(|e|format!("Cannot confirm server activation: {e}. Installation files were preserved; refresh to inspect the active version."))?;
        for entry in fs::read_dir(&dir).map_err(error)?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("install-")
                && name != current
                && previous.as_ref() != Some(&name)
                && entry.file_type().is_ok_and(|t| t.is_dir())
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        Ok(())
    }
}
fn qualified_language_id(value: &str) -> bool {
    value.split_once('.').is_some_and(|(extension, language)| {
        [extension, language].into_iter().all(|part| {
            part.len() <= 48
                && part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    })
}

fn validate_registration_id(id: &str, registration: &Registration) -> Result<(), String> {
    if qualified_language_id(id) && !registration.languages.iter().any(|language| language == id) {
        return Err("A qualified server ID must match one of its extension languages.".into());
    }
    Ok(())
}

fn valid_language_id(id: &str) -> bool {
    (!id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+')))
        || qualified_language_id(id)
}

pub fn validate(registration: &Registration) -> Result<(), String> {
    if serde_json::to_vec_pretty(registration)
        .map_err(error)?
        .len()
        > 1024 * 1024
    {
        return Err("Server configuration is too large.".into());
    }

    if registration.languages.is_empty()
        || registration.languages.len() > 32
        || registration
            .languages
            .iter()
            .any(|id| !valid_language_id(id))
        || registration
            .protocol_language_id
            .as_deref()
            .is_some_and(|id| !valid_language_id(id))
    {
        return Err("Specify 1–32 language IDs, such as rust, python, or cpp.".into());
    }
    if !registration.configuration.is_object()
        || serde_json::to_vec(&registration.configuration)
            .map_err(error)?
            .len()
            > 256 * 1024
        || registration.workspaces.len() > 1024
    {
        return Err("Server configuration must be a bounded JSON object.".into());
    }
    let valid_arguments = |args: &[String]| {
        args.len() <= 128 && args.iter().all(|s| s.len() <= 8192 && !s.contains('\0'))
    };
    if registration
        .arguments
        .as_ref()
        .is_some_and(|a| !valid_arguments(a))
        || registration.environment.len() > 128
        || registration.environment.iter().any(|(k, v)| {
            k.is_empty()
                || k.len() > 256
                || k.contains(['=', '\0'])
                || v.len() > 8192
                || v.contains('\0')
        })
        || registration.root_markers.len() > 32
        || registration
            .root_markers
            .iter()
            .any(|s| s.len() > 256 || s.contains('\0') || !safe_relative(Path::new(s)))
        || registration
            .initialization_options
            .as_ref()
            .is_some_and(|v| {
                !v.is_object() || serde_json::to_vec(v).map_or(true, |b| b.len() > 256 * 1024)
            })
    {
        return Err(
            "Invalid arguments, environment, root markers or initialization options.".into(),
        );
    }
    if let Some(launch) = &registration.external {
        if !launch.executable.is_absolute()
            || launch.executable.as_os_str().len() > 4096
            || launch.executable.to_string_lossy().contains('\0')
            || launch.arguments.len() > 128
            || launch
                .arguments
                .iter()
                .any(|s| s.len() > 8192 || s.contains('\0'))
        {
            return Err("Choose an absolute executable path and valid arguments.".into());
        }
    }
    if let Some(r) = &registration.managed {
        if !r.directory.starts_with("install-")
            || Path::new(&r.directory).components().count() != 1
            || !safe_relative(&r.executable)
            || !valid_arguments(&r.arguments)
            || r.executable_digest.as_ref().is_some_and(|digest| {
                digest.len() != 64
                    || !digest
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
        {
            return Err("Invalid managed installation receipt.".into());
        }
    }
    Ok(())
}

fn create_server_directories(path: &Path) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(error)
}

pub(crate) struct ManagedImage {
    path: PathBuf,
    file: File,
    _directories: Vec<File>,
    #[cfg(unix)]
    stamp: ImageStamp,
}

#[cfg(unix)]
#[derive(PartialEq, Eq)]
struct ImageStamp {
    dev: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

#[cfg(unix)]
impl ImageStamp {
    fn read(file: &File) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let view = file.metadata()?;
        Ok(Self {
            dev: view.dev(),
            inode: view.ino(),
            length: view.len(),
            modified: (view.mtime(), view.mtime_nsec()),
            changed: (view.ctime(), view.ctime_nsec()),
        })
    }
}

impl ManagedImage {
    pub(crate) fn command(&self) -> Result<Command, String> {
        #[cfg(unix)]
        {
            let actual = crate::file_io::open_regular_nofollow(&self.path).map_err(error)?;
            if ImageStamp::read(&actual).map_err(error)? != self.stamp
                || ImageStamp::read(&self.file).map_err(error)? != self.stamp
            {
                return Err("The managed server executable changed before launch.".into());
            }
        }
        Ok(crate::file_io::command_for_pinned_file(
            &self.path, &self.file,
        ))
    }
}

fn managed_image(base: &Path, relative: &Path) -> Result<ManagedImage, String> {
    let mut directory = base.to_owned();
    let mut directories = vec![crate::private_io::open_state_directory(&directory).map_err(error)?];
    for component in relative.parent().into_iter().flat_map(Path::components) {
        directory.push(component.as_os_str());
        directories.push(crate::private_io::open_state_directory(&directory).map_err(error)?);
    }
    let path = base.join(relative);
    let file = crate::file_io::open_pinned_regular(&path).map_err(error)?;
    crate::private_io::verify_state_file(&file).map_err(error)?;
    Ok(ManagedImage {
        path,
        #[cfg(unix)]
        stamp: ImageStamp::read(&file).map_err(error)?,
        file,
        _directories: directories,
    })
}

fn image_digest(file: &File) -> Result<String, String> {
    let size = file.metadata().map_err(error)?.len();
    if size == 0 || size > EXPANDED_LIMIT {
        return Err("The managed server executable exceeds the installation limits.".into());
    }
    crate::file_io::sha256(file, size)
        .map(|digest| digest.iter().map(|byte| format!("{byte:02x}")).collect())
        .map_err(error)
}

fn verify_archive(
    archive: &Path,
    digest: &str,
    expected_size: Option<u64>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    check_cancel(cancel)?;
    let mut file = File::open(archive).map_err(error)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut size = 0;
    loop {
        check_cancel(cancel)?;
        let n = file.read(&mut buffer).map_err(error)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > DOWNLOAD_LIMIT {
            return Err("Server archive is too large.".into());
        }
        hasher.update(&buffer[..n]);
    }
    let actual: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if size == 0 || expected_size.is_some_and(|expected| size != expected) || actual != digest {
        return Err("Language-server archive checksum or size does not match its release.".into());
    }
    Ok(())
}

fn sync_tree_dirs(root: &Path, cancel: &AtomicBool) -> Result<(), String> {
    #[cfg(unix)]
    {
        let mut directories = vec![root.to_owned()];
        let mut at = 0;
        while at < directories.len() {
            check_cancel(cancel)?;
            for entry in fs::read_dir(&directories[at]).map_err(error)? {
                let entry = entry.map_err(error)?;
                if entry.file_type().map_err(error)?.is_dir() {
                    directories.push(entry.path());
                }
            }
            at += 1;
        }
        for directory in directories.iter().rev() {
            check_cancel(cancel)?;
            sync_dir(directory)?;
        }
    }
    let _ = (root, cancel);
    Ok(())
}
fn sync_dir(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        File::open(path).and_then(|f| f.sync_all()).map_err(error)?;
    }
    let _ = path;
    Ok(())
}
pub(crate) fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err("Language-server operation cancelled.".into())
    } else {
        Ok(())
    }
}
struct ChildProcess {
    child: std::process::Child,
    exited: bool,
    #[cfg(windows)]
    job: Option<crate::windows_process::Job>,
}
impl ChildProcess {
    fn spawn(mut command: Command) -> std::io::Result<Self> {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        let job = {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
            command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
            crate::windows_process::Job::kill_on_close()?
        };
        let process = Self {
            child: command.spawn()?,
            exited: false,
            #[cfg(windows)]
            job: Some(job),
        };
        #[cfg(windows)]
        {
            process.job.as_ref().unwrap().assign(&process.child)?;
            crate::windows_process::InitialThread::open(&process.child)?.resume()?;
        }
        Ok(process)
    }

    fn poll_exit(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let status = {
            use rustix::process::{kill_process_group, waitid, Pid, Signal, WaitId, WaitIdOptions};
            let pid = Pid::from_child(&self.child);
            match waitid(
                WaitId::Pid(pid),
                WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
            ) {
                Ok(None) | Err(rustix::io::Errno::INTR) => None,
                Ok(Some(_)) => {
                    // Keep the leader PID reserved until its group has been signaled.
                    let _ = kill_process_group(pid, Signal::KILL);
                    Some(self.child.wait()?)
                }
                Err(error) => return Err(error.into()),
            }
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let status = self.child.try_wait()?;
        self.exited = status.is_some();
        Ok(status)
    }
}
impl Drop for ChildProcess {
    fn drop(&mut self) {
        #[cfg(windows)]
        drop(self.job.take());
        if self.exited {
            return;
        }
        #[cfg(unix)]
        if let Some(pid) = rustix::process::Pid::from_raw(self.child.id() as i32) {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
#[cfg(all(test, unix))]
fn probe_executable(
    executable: &Path,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<(), String> {
    probe_command(Command::new(executable), executable, cancel, timeout)
}

fn probe_command(
    mut command: Command,
    executable: &Path,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<(), String> {
    check_cancel(cancel)?;
    let stdout = tempfile::tempfile().map_err(error)?;
    let mut stderr = tempfile::tempfile().map_err(error)?;
    command
        .arg("--version")
        .current_dir(
            executable
                .parent()
                .ok_or("Invalid server executable path.")?,
        )
        .stdin(Stdio::null())
        .stdout(stdout.try_clone().map_err(error)?)
        .stderr(stderr.try_clone().map_err(error)?);
    let mut child = ChildProcess::spawn(command)
        .map_err(|e| format!("The downloaded server cannot run on this host: {e}"))?;
    let start = Instant::now();
    loop {
        check_cancel(cancel)?;
        let out = stdout.metadata().map_err(error)?.len();
        let err = stderr.metadata().map_err(error)?.len();
        if out > 65536 || err > 65536 || start.elapsed() > timeout {
            return Err("Server version check timed out or exceeded its output limit; the active installation was preserved.".into());
        }
        if let Some(status) = child.poll_exit().map_err(error)? {
            // The child can finish between the earlier size reads and wait.
            let out = stdout.metadata().map_err(error)?.len();
            let err = stderr.metadata().map_err(error)?.len();
            if out > 65536 || err > 65536 {
                return Err("Server version output exceeded its limit.".into());
            }
            if status.success() && out + err > 0 {
                return Ok(());
            }
            stderr.seek(SeekFrom::Start(0)).map_err(error)?;
            let mut detail = String::new();
            stderr
                .take(4096)
                .read_to_string(&mut detail)
                .map_err(error)?;
            return Err(format!("The downloaded server failed its version check ({status}). Check its system requirements. {}",detail.trim()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn download(url: &str, path: &Path, limit: u64, cancel: &AtomicBool) -> Result<(), String> {
    check_cancel(cancel)?;
    let stderr = tempfile::tempfile().map_err(error)?;
    let mut command = Command::new("curl");
    command
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "15",
            "--max-time",
            "180",
            "--max-redirs",
            "5",
            "--max-filesize",
            &limit.to_string(),
            "--user-agent",
            "hedit-language-servers",
            "--output",
        ])
        .arg(path)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr.try_clone().map_err(error)?);
    let mut child = ChildProcess::spawn(command).map_err(|e| format!("Cannot run curl: {e}"))?;
    let start = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed)
            || start.elapsed() > Duration::from_secs(185)
            || fs::metadata(path).is_ok_and(|m| m.len() > limit)
        {
            return Err("Download cancelled, timed out, or exceeded its size limit.".into());
        }
        if let Some(status) = child.poll_exit().map_err(error)? {
            if status.success() {
                return Ok(());
            }
            return Err(format!(
                "Language-server download failed ({status}). Check network access and curl."
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn managed_catalog_entry(id: &str) -> Option<CatalogEntry> {
    catalog()
        .into_iter()
        .find(|entry| entry.id == id && !entry.repository.is_empty())
}

fn release_asset_source(repository: &str, name: &str, source: &str) -> bool {
    source.len() <= 4096
        && !source.contains(['?', '#', '\\'])
        && !source
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b' ')
        && url::Url::parse(source).is_ok_and(|url| url.as_str() == source)
        && source
            .strip_prefix(&format!(
                "https://github.com/{repository}/releases/download/"
            ))
            .and_then(|tail| tail.rsplit_once('/'))
            .is_some_and(|(tag, asset)| !tag.is_empty() && asset == name)
}

#[derive(Debug)]
struct Package {
    version: String,
    url: String,
    digest: String,
    size: Option<u64>,
    executable: PathBuf,
    gzip: bool,
    tar: bool,
    probe: bool,
}
impl Package {
    fn resolve(
        id: &str,
        repository: &str,
        value: &serde_json::Value,
        os: &str,
        arch: &str,
    ) -> Result<Self, String> {
        if value["draft"].as_bool() != Some(false) || value["prerelease"].as_bool() != Some(false) {
            return Err("Only stable published server releases can be installed.".into());
        }
        let version = value["tag_name"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() < 100)
            .ok_or("Missing release version.")?
            .to_owned();
        let (name, executable) = Self::asset(id, &version, os, arch)?;
        let assets = value["assets"]
            .as_array()
            .ok_or("Missing release assets.")?;
        let matching: Vec<_> = assets
            .iter()
            .filter(|a| a["name"].as_str() == Some(&name))
            .collect();
        if matching.len() != 1 {
            return Err(format!("Release does not contain exactly one {name}."));
        }
        let asset = matching[0];
        let digest = asset["digest"]
            .as_str()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("Release asset has no SHA-256 digest; refusing an unverified install.")?
            .to_ascii_lowercase();
        let url = asset["browser_download_url"]
            .as_str()
            .ok_or("Missing download URL.")?
            .to_owned();
        if !release_asset_source(repository, &name, &url) {
            return Err("Unexpected server download URL.".into());
        }
        let size = asset["size"]
            .as_u64()
            .filter(|&n| n > 0 && n <= DOWNLOAD_LIMIT)
            .ok_or("Invalid server archive size.")?;
        Ok(Self {
            version,
            url,
            digest,
            size: Some(size),
            executable,
            gzip: name.ends_with(".gz"),
            tar: name.ends_with(".tar.gz"),
            probe: true,
        })
    }
    fn legacy(id: &str, receipt: &Receipt, os: &str, arch: &str) -> Result<Self, String> {
        let entry = managed_catalog_entry(id).ok_or("Unknown managed installation.")?;
        let (name, executable) = Self::asset(id, &receipt.version, os, arch)?;
        let digest = &receipt.digest;
        if receipt.executable != executable
            || digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            || !release_asset_source(&entry.repository, &name, &receipt.source)
        {
            return Err("The installation receipt has no verified release archive.".into());
        }
        Ok(Self {
            version: receipt.version.clone(),
            url: receipt.source.clone(),
            digest: digest.clone(),
            size: None,
            executable,
            gzip: name.ends_with(".gz"),
            tar: name.ends_with(".tar.gz"),
            probe: false,
        })
    }

    fn asset(id: &str, version: &str, os: &str, arch: &str) -> Result<(String, PathBuf), String> {
        if version.is_empty() || version.len() >= 100 {
            return Err("Missing release version.".into());
        }
        let (name, executable) = match (id, os, arch) {
            ("rust-analyzer", os, "x86_64" | "aarch64") => {
                let target = match os {
                    "linux" => "unknown-linux-gnu",
                    "macos" => "apple-darwin",
                    "windows" => "pc-windows-msvc",
                    _ => return Err("Unsupported server platform.".into()),
                };
                let ext = if os == "windows" { "zip" } else { "gz" };
                (
                    format!("rust-analyzer-{arch}-{target}.{ext}"),
                    if os == "windows" {
                        "rust-analyzer.exe".into()
                    } else {
                        "rust-analyzer".into()
                    },
                )
            }
            ("clangd", "linux" | "macos" | "windows", "x86_64")
            | ("clangd", "macos", "aarch64") => {
                let platform = match os {
                    "linux" => "linux",
                    "macos" => "mac",
                    _ => "windows",
                };
                let exe = if os == "windows" {
                    "clangd.exe"
                } else {
                    "clangd"
                };
                (
                    format!("clangd-{platform}-{version}.zip"),
                    format!("clangd_{version}/bin/{exe}"),
                )
            }
            ("ty" | "ruff" | "tombi", "linux" | "macos" | "windows", "x86_64" | "aarch64") => {
                let target = match os {
                    "linux" if id == "tombi" => "unknown-linux-musl",
                    "linux" => "unknown-linux-gnu",
                    "macos" => "apple-darwin",
                    _ => "pc-windows-msvc",
                };
                let stem = if id == "tombi" {
                    format!(
                        "tombi-cli-{}-{arch}-{target}",
                        version.trim_start_matches('v')
                    )
                } else {
                    format!("{id}-{arch}-{target}")
                };
                let ext = if os == "windows" { "zip" } else { "tar.gz" };
                let exe = if os == "windows" {
                    format!("{id}.exe")
                } else {
                    id.into()
                };
                (
                    format!("{stem}.{ext}"),
                    if os == "windows" {
                        exe
                    } else {
                        format!("{stem}/{exe}")
                    },
                )
            }
            ("lua-language-server", "linux" | "macos" | "windows", "x86_64" | "aarch64")
                if !(os == "windows" && arch == "aarch64") =>
            {
                let platform = match os {
                    "linux" => "linux",
                    "macos" => "darwin",
                    _ => "win32",
                };
                let cpu = if arch == "x86_64" { "x64" } else { "arm64" };
                let ext = if os == "windows" { "zip" } else { "tar.gz" };
                (
                    format!("lua-language-server-{version}-{platform}-{cpu}.{ext}"),
                    if os == "windows" {
                        "bin/lua-language-server.exe".into()
                    } else {
                        "bin/lua-language-server".into()
                    },
                )
            }
            _ => return Err(
                "No managed release supports this OS/architecture. Configure an external server."
                    .into(),
            ),
        };
        if !safe_relative(Path::new(&name))
            || Path::new(&name).components().count() != 1
            || !safe_relative(Path::new(&executable))
        {
            return Err("Unsafe release asset name or executable path.".into());
        }
        Ok((name, executable.into()))
    }
}
fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        && !path.to_string_lossy().contains(['\\', ':'])
}
fn unpack(
    archive: &Path,
    destination: &Path,
    package: &Package,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if package.tar {
        let input = flate2::read::GzDecoder::new(File::open(archive).map_err(error)?);
        let mut archive = tar::Archive::new(input);
        let mut remaining = EXPANDED_LIMIT;
        let mut paths = std::collections::BTreeSet::new();
        for entry in archive.entries().map_err(error)?.raw(true) {
            check_cancel(cancel)?;
            let mut entry = entry.map_err(error)?;
            let path = entry.path().map_err(error)?.into_owned();
            let kind = entry.header().entry_type();
            if !safe_relative(&path)
                || !(kind.is_file() || kind.is_dir())
                || (kind.is_dir() && entry.size() != 0)
                || path.as_os_str().len() > 4096
                || !paths.insert(path.clone())
                || paths.len() > 20_000
            {
                return Err(
                    "Unsafe path, duplicate entry or unsupported type in server archive.".into(),
                );
            }
            let target = destination.join(path);
            if kind.is_dir() {
                create_server_directories(&target)?;
            } else {
                if let Some(parent) = target.parent() {
                    create_server_directories(parent)?;
                }
                remaining -= copy_bounded(&mut entry, &target, remaining, cancel)?;
            }
        }
        // Finish decoding to validate the gzip checksum even after TAR's terminator.
        let mut input = archive.into_inner();
        let mut tail = std::io::Read::by_ref(&mut input).take(EXPANDED_LIMIT + 1);
        if std::io::copy(&mut tail, &mut std::io::sink()).map_err(error)? > remaining {
            return Err("Expanded server archive is too large.".into());
        }
        return Ok(());
    }
    if package.gzip {
        let mut input = flate2::read::GzDecoder::new(File::open(archive).map_err(error)?);
        return copy_bounded(
            &mut input,
            &destination.join(&package.executable),
            EXPANDED_LIMIT,
            cancel,
        )
        .map(|_| ());
    }
    let expected = validate_zip_directory(archive)?;
    let mut zip = zip::ZipArchive::new(File::open(archive).map_err(error)?).map_err(error)?;
    if zip.len() != expected {
        return Err("Duplicate or inconsistent ZIP directory entries.".into());
    }
    if zip.len() > 20_000 {
        return Err("Server archive has too many entries.".into());
    }
    let mut remaining = EXPANDED_LIMIT;
    for i in 0..zip.len() {
        check_cancel(cancel)?;
        let mut entry = zip.by_index(i).map_err(error)?;
        let path = PathBuf::from(entry.name().map_err(error)?.trim_end_matches('/'));
        if !safe_relative(&path) || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err("Unsafe path or symbolic link in server archive.".into());
        }
        let target = destination.join(path);
        if entry.is_dir() {
            create_server_directories(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            create_server_directories(parent)?;
        }
        let bytes = copy_bounded(&mut entry, &target, remaining, cancel)?;
        remaining -= bytes;
    }
    Ok(())
}
// zip's reader indexes entries by name and can hide duplicate central-directory
// records. Validate the raw directory before allowing it to deduplicate anything.
// Managed packages are bounded ordinary ZIPs; split/ZIP64 archives are refused.
fn validate_zip_directory(path: &Path) -> Result<usize, String> {
    let mut file = File::open(path).map_err(error)?;
    let length = file.metadata().map_err(error)?.len();
    let tail_length = length.min(65557) as usize;
    file.seek(SeekFrom::End(-(tail_length as i64)))
        .map_err(error)?;
    let mut tail = vec![0; tail_length];
    file.read_exact(&mut tail).map_err(error)?;
    let end = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&i| {
            tail[i..].starts_with(b"PK\x05\x06")
                && i + 22 + u16::from_le_bytes([tail[i + 20], tail[i + 21]]) as usize == tail.len()
        })
        .ok_or("Missing ZIP directory terminator.")?;
    let u16_at = |n| u16::from_le_bytes([tail[end + n], tail[end + n + 1]]) as usize;
    let u32_at = |n| u32::from_le_bytes(tail[end + n..end + n + 4].try_into().unwrap()) as u64;
    let count = u16_at(10);
    let size = u32_at(12);
    let start = u32_at(16);
    if u16_at(4) != 0
        || u16_at(6) != 0
        || u16_at(8) != count
        || count > 20_000
        || start.checked_add(size) != Some(length - tail_length as u64 + end as u64)
    {
        return Err("Unsupported or inconsistent ZIP directory.".into());
    }
    file.seek(SeekFrom::Start(start)).map_err(error)?;
    let mut consumed = 0u64;
    let mut names = std::collections::BTreeSet::new();
    let mut name_bytes = 0;
    for _ in 0..count {
        let mut header = [0; 46];
        file.read_exact(&mut header).map_err(error)?;
        if &header[..4] != b"PK\x01\x02" {
            return Err("Invalid ZIP directory record.".into());
        }
        let field = |n| u16::from_le_bytes([header[n], header[n + 1]]) as usize;
        let n = field(28);
        let skip = field(30) + field(32);
        name_bytes += n;
        consumed += 46 + n as u64 + skip as u64;
        if n == 0 || n > 4096 || name_bytes > 4 * 1024 * 1024 || consumed > size {
            return Err("ZIP directory exceeds its limits.".into());
        }
        let mut name = vec![0; n];
        file.read_exact(&mut name).map_err(error)?;
        if !names.insert(name) {
            return Err("Duplicate ZIP archive entry.".into());
        }
        file.seek(SeekFrom::Current(skip as i64)).map_err(error)?;
    }
    if consumed != size {
        return Err("Inconsistent ZIP entry count.".into());
    }
    Ok(count)
}
fn copy_bounded(
    input: &mut impl Read,
    path: &Path,
    limit: u64,
    cancel: &AtomicBool,
) -> Result<u64, String> {
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(error)?;
    let mut count = 0;
    let mut bytes = [0; 64 * 1024];
    loop {
        check_cancel(cancel)?;
        let n = input.read(&mut bytes).map_err(error)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > limit {
            return Err("Expanded server archive is too large.".into());
        }
        out.write_all(&bytes[..n]).map_err(error)?;
    }
    out.sync_all().map_err(error)?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn package(path: &Path, executable: &str, gzip: bool) -> Package {
        let bytes = fs::read(path).unwrap();
        let digest = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Package {
            version: "fixture-1".into(),
            url: "https://github.com/rust-lang/rust-analyzer/releases/download/fixture/package.gz"
                .into(),
            digest,
            size: Some(bytes.len() as u64),
            executable: executable.into(),
            gzip,
            tar: false,
            probe: false,
        }
    }
    fn gzip(path: &Path, data: &[u8]) {
        let mut encoder = flate2::write::GzEncoder::new(
            File::create(path).unwrap(),
            flate2::Compression::default(),
        );
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap();
    }
    fn zip(path: &Path, entries: &[(&str, &str)], symlink: bool) {
        let mut writer = zip::ZipWriter::new(File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            writer.start_file(name, options).unwrap();
            writer.write_all(data.as_bytes()).unwrap();
        }
        if symlink {
            writer.add_symlink("link", "/etc/passwd", options).unwrap();
        }
        writer.finish().unwrap();
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn cached_registration_reloads_after_external_atomic_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let manager = Manager::new(temp.path().join("servers"));
        let external = Manager::new(manager.root().to_owned());
        let registration = Registration {
            languages: vec!["rust".into()],
            ..Default::default()
        };
        manager.configure("fixture", registration.clone()).unwrap();
        let mut cache = RegistrationCache::default();
        let first = manager.list_cached(&mut cache).unwrap();
        let unchanged = manager.list_cached(&mut cache).unwrap();
        assert!(Arc::ptr_eq(&first[0].1, &unchanged[0].1));

        external
            .configure(
                "fixture",
                Registration {
                    languages: vec!["python".into()],
                    ..registration
                },
            )
            .unwrap();
        let changed = manager.list_cached(&mut cache).unwrap();
        assert_eq!(changed[0].1.languages, ["python"]);
        assert!(!Arc::ptr_eq(&first[0].1, &changed[0].1));
    }

    #[test]
    #[cfg(all(
        any(target_os = "linux", target_os = "macos", target_os = "windows"),
        any(target_arch = "aarch64", target_arch = "x86_64")
    ))]
    fn legacy_verification_requires_the_original_release_and_preserves_settings() {
        let id = "rust-analyzer";
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path().join("servers"));
        let (asset, relative) = Package::asset(
            id,
            "fixture-1",
            std::env::consts::OS,
            std::env::consts::ARCH,
        )
        .unwrap();
        let archive = dir.path().join(&asset);
        let compressed = asset.ends_with(".gz");
        if compressed {
            gzip(&archive, b"fixture executable");
        } else {
            zip(
                &archive,
                &[(relative.to_str().unwrap(), "fixture executable")],
                false,
            );
        }
        let mut package = package(&archive, relative.to_str().unwrap(), compressed);
        package.url = format!(
            "https://github.com/rust-lang/rust-analyzer/releases/download/fixture-1/{asset}"
        );
        let cancel = AtomicBool::new(false);
        manager
            .activate(id, &package, &archive, &cancel, |_| {})
            .unwrap();
        let mut registration = manager.read(id).unwrap().unwrap();
        let receipt = registration.managed.as_mut().unwrap();
        receipt.executable_digest = None;
        let legacy = receipt.clone();
        let installed = manager
            .root()
            .join(id)
            .join(&legacy.directory)
            .join(relative);
        manager.write(id, &registration).unwrap();

        assert!(manager
            .launch(id)
            .unwrap_err()
            .contains("needs verification"));

        let mut untrusted = legacy.clone();
        untrusted.source = format!(
            "https://github.com/rust-lang/rust-analyzer/releases/download/../fixture-1/{asset}"
        );
        assert!(manager
            .verify_legacy(id, &untrusted, &cancel, |_, _, _, _| panic!(
                "untrusted download"
            ))
            .is_err());
        let corrupted_archive = manager.verify_legacy(id, &legacy, &cancel, |_, target, _, _| {
            fs::write(target, b"not the recorded archive").map_err(error)
        });
        assert!(corrupted_archive.unwrap_err().contains("archive checksum"));

        let fetch = |url: &str, target: &Path, limit, _: &AtomicBool| {
            assert_eq!(url, package.url);
            assert_eq!(limit, DOWNLOAD_LIMIT);
            fs::copy(&archive, target).map(|_| ()).map_err(error)
        };
        fs::write(&installed, b"locally changed executable").unwrap();
        assert!(manager
            .verify_legacy(id, &legacy, &cancel, fetch)
            .unwrap_err()
            .contains("differs from its verified release"));
        assert_eq!(manager.read(id).unwrap().unwrap().managed.unwrap(), legacy);

        fs::write(&installed, b"fixture executable").unwrap();
        registration.arguments = Some(vec!["--user-preference".into()]);
        manager
            .verify_legacy(id, &legacy, &cancel, |url, target, limit, flag| {
                manager.configure(id, registration.clone())?;
                fetch(url, target, limit, flag)
            })
            .unwrap();
        let verified = manager.read(id).unwrap().unwrap().managed.unwrap();
        let mut expected = legacy;
        expected.executable_digest = Some(image_digest(&File::open(&installed).unwrap()).unwrap());
        assert_eq!(verified, expected);
        assert_eq!(fs::read(&installed).unwrap(), b"fixture executable");
        manager
            .verify(id, &cancel, |_| panic!("already verified"))
            .unwrap();
        let (launch, _) = manager.launch(id).unwrap();
        assert_eq!(launch.executable, installed);
        assert_eq!(launch.arguments, ["--user-preference"]);
    }

    #[test]
    fn verified_gzip_install_is_atomic_and_failed_upgrade_keeps_current() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path().join("servers"));
        let archive = dir.path().join("server.gz");
        gzip(&archive, b"fixture executable");
        let p = package(&archive, "rust-analyzer", true);
        manager
            .activate(
                "rust-analyzer",
                &p,
                &archive,
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap();
        let original = manager
            .read("rust-analyzer")
            .unwrap()
            .unwrap()
            .managed
            .unwrap();
        let (launch, lease) = manager.launch("rust-analyzer").unwrap();
        assert_eq!(fs::read(&launch.executable).unwrap(), b"fixture executable");
        drop(lease);
        fs::write(&archive, b"corrupt upgrade").unwrap();
        assert!(manager
            .activate(
                "rust-analyzer",
                &p,
                &archive,
                &AtomicBool::new(false),
                |_| {}
            )
            .is_err());
        let current = manager
            .read("rust-analyzer")
            .unwrap()
            .unwrap()
            .managed
            .unwrap();
        assert_eq!(current.directory, original.directory);
        let (_, lease, image) = manager.launch_checked("rust-analyzer").unwrap();
        let image = image.unwrap();
        #[cfg(windows)]
        assert!(fs::write(&launch.executable, b"changed executable").is_err());
        #[cfg(unix)]
        {
            fs::write(&launch.executable, b"changed executable").unwrap();
            assert!(image.command().is_err());
        }
        drop(image);
        drop(lease);
        fs::write(&launch.executable, b"changed executable").unwrap();
        let error = manager.launch("rust-analyzer").unwrap_err();
        assert!(error.contains("managed server executable changed"));
    }
    #[cfg(unix)]
    #[test]
    fn an_incompatible_update_preserves_the_previous_runnable_installation() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path().join("servers"));
        let archive = dir.path().join("server.gz");
        gzip(&archive, b"#!/bin/sh\nprintf 'fixture version\\n'\n");
        let mut first = package(&archive, "rust-analyzer", true);
        first.probe = true;
        manager
            .activate(
                "rust-analyzer",
                &first,
                &archive,
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap();
        let previous = manager
            .read("rust-analyzer")
            .unwrap()
            .unwrap()
            .managed
            .unwrap()
            .directory;
        gzip(&archive, b"#!/bin/sh\nexit 9\n");
        let mut update = package(&archive, "rust-analyzer", true);
        update.probe = true;
        assert!(manager
            .activate(
                "rust-analyzer",
                &update,
                &archive,
                &AtomicBool::new(false),
                |_| {}
            )
            .is_err());
        assert_eq!(
            manager
                .read("rust-analyzer")
                .unwrap()
                .unwrap()
                .managed
                .unwrap()
                .directory,
            previous
        );
        let (launch, lease) = manager.launch("rust-analyzer").unwrap();
        probe_executable(
            &launch.executable,
            &AtomicBool::new(false),
            Duration::from_secs(1),
        )
        .unwrap();
        drop(lease);
    }
    #[cfg(unix)]
    #[test]
    fn failed_receipt_publication_preserves_existing_and_candidate_files() {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().is_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path().join("servers"));
        let archive = dir.path().join("server.gz");
        gzip(&archive, b"previous");
        let first = package(&archive, "rust-analyzer", true);
        manager
            .activate(
                "rust-analyzer",
                &first,
                &archive,
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap();
        let previous = manager
            .read("rust-analyzer")
            .unwrap()
            .unwrap()
            .managed
            .unwrap()
            .directory;
        gzip(&archive, b"candidate");
        let update = package(&archive, "rust-analyzer", true);
        let server = manager.root().join("rust-analyzer");
        let result = manager.activate(
            "rust-analyzer",
            &update,
            &archive,
            &AtomicBool::new(false),
            |message| {
                if message == "Activating…" {
                    fs::set_permissions(&server, fs::Permissions::from_mode(0o500)).unwrap();
                }
            },
        );
        fs::set_permissions(&server, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err());
        assert_eq!(
            manager
                .read("rust-analyzer")
                .unwrap()
                .unwrap()
                .managed
                .unwrap()
                .directory,
            previous
        );
        assert_eq!(
            fs::read(server.join(&previous).join("rust-analyzer")).unwrap(),
            b"previous"
        );
        let installations = fs::read_dir(&server)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("install-"))
            .count();
        assert_eq!(installations, 2);
    }
    #[cfg(unix)]
    #[test]
    fn version_checks_can_be_cancelled_and_hung_candidates_are_terminated() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hang");
        fs::write(&path, "#!/bin/sh\nexec sleep 30\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(probe_executable(&path, &AtomicBool::new(true), Duration::from_secs(1)).is_err());
        let start = Instant::now();
        assert!(
            probe_executable(&path, &AtomicBool::new(false), Duration::from_millis(50)).is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    #[test]
    fn cancellation_at_activation_keeps_the_previous_receipt_and_cleans_the_candidate() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path().join("servers"));
        let archive = dir.path().join("server.gz");
        gzip(&archive, b"previous");
        let first = package(&archive, "rust-analyzer", true);
        manager
            .activate(
                "rust-analyzer",
                &first,
                &archive,
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap();
        let previous = manager
            .read("rust-analyzer")
            .unwrap()
            .unwrap()
            .managed
            .unwrap()
            .directory;
        gzip(&archive, b"candidate");
        let update = package(&archive, "rust-analyzer", true);
        let cancel = AtomicBool::new(false);
        assert!(manager
            .activate("rust-analyzer", &update, &archive, &cancel, |message| {
                if message == "Activating…" {
                    cancel.store(true, Ordering::Relaxed);
                }
            })
            .is_err());
        assert_eq!(
            manager
                .read("rust-analyzer")
                .unwrap()
                .unwrap()
                .managed
                .unwrap()
                .directory,
            previous
        );
        assert_eq!(
            fs::read_dir(manager.root().join("rust-analyzer"))
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("install-"))
                .count(),
            1
        );
    }
    #[test]
    fn cancelled_install_leaves_no_registration_or_installation() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path().join("servers"));
        let archive = dir.path().join("server.gz");
        gzip(&archive, b"server");
        let p = package(&archive, "rust-analyzer", true);
        assert!(manager
            .activate(
                "rust-analyzer",
                &p,
                &archive,
                &AtomicBool::new(true),
                |_| {}
            )
            .is_err());
        assert!(manager.read("rust-analyzer").unwrap().is_none());
    }
    #[test]
    fn unsafe_zip_paths_symlinks_duplicates_and_missing_executable_are_rejected() {
        for (entries, link) in [
            (vec![("../escape", "x")], false),
            (vec![("/absolute", "x")], false),
            (vec![("a\\b", "x")], false),
            (vec![("C:evil", "x")], false),
            (vec![("ok", "x")], true),
            (vec![("other", "x")], false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let manager = Manager::new(dir.path().join("servers"));
            let archive = dir.path().join("server.zip");
            zip(&archive, &entries, link);
            let p = package(&archive, "rust-analyzer", false);
            assert!(
                manager
                    .activate(
                        "rust-analyzer",
                        &p,
                        &archive,
                        &AtomicBool::new(false),
                        |_| {}
                    )
                    .is_err(),
                "{entries:?} {link}"
            );
            assert!(manager.read("rust-analyzer").unwrap().is_none());
            assert!(!dir.path().join("escape").exists());
        }
    }
    #[test]
    fn zip_install_preserves_supporting_files_and_removes_only_owned_directories() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path().join("servers"));
        let archive = dir.path().join("server.zip");
        zip(
            &archive,
            &[
                ("clangd_1/bin/clangd", "executable"),
                ("clangd_1/lib/clang/resources", "resources"),
            ],
            false,
        );
        let p = package(&archive, "clangd_1/bin/clangd", false);
        manager
            .activate("clangd", &p, &archive, &AtomicBool::new(false), |_| {})
            .unwrap();
        let (launch, lease) = manager.launch("clangd").unwrap();
        assert!(launch
            .executable
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("lib/clang/resources")
            .is_file());
        drop(lease);
        fs::write(manager.root().join("clangd/user-file"), "keep").unwrap();
        manager.remove("clangd").unwrap();
        assert!(manager.root().join("clangd/user-file").exists());
        assert!(!launch.executable.exists());
    }
    #[test]
    fn duplicate_zip_names_are_refused_without_publishing_a_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("server.zip");
        zip(&archive, &[("aa", "x"), ("bb", "y")], false);
        let mut bytes = fs::read(&archive).unwrap();
        for n in 0..bytes.len() - 1 {
            if &bytes[n..n + 2] == b"bb" {
                bytes[n..n + 2].copy_from_slice(b"aa");
            }
        }
        fs::write(&archive, bytes).unwrap();
        let p = package(&archive, "aa", false);
        let manager = Manager::new(dir.path().join("servers"));
        assert!(manager
            .activate(
                "rust-analyzer",
                &p,
                &archive,
                &AtomicBool::new(false),
                |_| {}
            )
            .is_err());
        assert!(manager.read("rust-analyzer").unwrap().is_none());
    }
    #[test]
    fn expanded_data_is_bounded_and_partial_files_stay_in_staging() {
        let dir = tempfile::tempdir().unwrap();
        let mut data = &b"12345"[..];
        assert!(copy_bounded(
            &mut data,
            &dir.path().join("partial"),
            4,
            &AtomicBool::new(false)
        )
        .is_err());
    }
    fn release() -> serde_json::Value {
        serde_json::json!({"tag_name":"fixture","draft":false,"prerelease":false,"assets":[{"name":"rust-analyzer-x86_64-unknown-linux-gnu.gz","browser_download_url":"https://github.com/rust-lang/rust-analyzer/releases/download/fixture/rust-analyzer-x86_64-unknown-linux-gnu.gz","size":123,"digest":format!("sha256:{}","a".repeat(64))}]})
    }
    #[test]
    fn release_metadata_must_have_exact_asset_hash_origin_and_supported_platform() {
        let good = release();
        assert!(Package::resolve(
            "rust-analyzer",
            "rust-lang/rust-analyzer",
            &good,
            "linux",
            "x86_64"
        )
        .is_ok());
        for key in ["digest", "size", "browser_download_url"] {
            let mut bad = good.clone();
            bad["assets"][0].as_object_mut().unwrap().remove(key);
            assert!(Package::resolve(
                "rust-analyzer",
                "rust-lang/rust-analyzer",
                &bad,
                "linux",
                "x86_64"
            )
            .is_err());
        }
        let mut bad = good.clone();
        bad["assets"][0]["browser_download_url"] = serde_json::json!("https://evil.test/server.gz");
        assert!(Package::resolve(
            "rust-analyzer",
            "rust-lang/rust-analyzer",
            &bad,
            "linux",
            "x86_64"
        )
        .is_err());
        let mut bad = good.clone();
        bad["assets"]
            .as_array_mut()
            .unwrap()
            .push(good["assets"][0].clone());
        assert!(Package::resolve(
            "rust-analyzer",
            "rust-lang/rust-analyzer",
            &bad,
            "linux",
            "x86_64"
        )
        .is_err());
        let mut bad = good.clone();
        bad["prerelease"] = serde_json::json!(true);
        assert!(Package::resolve(
            "rust-analyzer",
            "rust-lang/rust-analyzer",
            &bad,
            "linux",
            "x86_64"
        )
        .is_err());
        assert!(Package::resolve("clangd", "clangd/clangd", &good, "linux", "aarch64").is_err());
    }
    #[cfg(unix)]
    #[test]
    fn manager_rejects_symlink_server_directories_and_locks() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("servers");
        fs::create_dir(&root).unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, root.join("fixture")).unwrap();
        let manager = Manager::new(root.clone());
        assert!(manager.remove("fixture").is_err());
        fs::remove_file(root.join("fixture")).unwrap();
        fs::create_dir(root.join("fixture")).unwrap();
        symlink(outside.join("lock"), root.join("fixture/lock")).unwrap();
        assert!(manager.remove("fixture").is_err());
    }
    #[test]
    fn tar_installs_preserve_runtime_files_and_default_launch_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("server.tar.gz");
        tar_fixture(
            &archive,
            &[
                (
                    "bin/lua-language-server",
                    tar::EntryType::Regular,
                    b"executable",
                ),
                ("main.lua", tar::EntryType::Regular, b"runtime"),
            ],
        );
        let mut p = package(&archive, "bin/lua-language-server", true);
        p.tar = true;
        let manager = Manager::new(dir.path().join("servers"));
        manager
            .activate(
                "lua-language-server",
                &p,
                &archive,
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap();
        let (launch, lease) = manager.launch("lua-language-server").unwrap();
        assert_eq!(
            fs::read(
                launch
                    .executable
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .join("main.lua")
            )
            .unwrap(),
            b"runtime"
        );
        drop(lease);
        let mut registration = manager.read("lua-language-server").unwrap().unwrap();
        registration.arguments = Some(vec!["--custom".into()]);
        registration
            .environment
            .insert("EXAMPLE".into(), "value".into());
        manager
            .configure("lua-language-server", registration)
            .unwrap();
        manager
            .activate(
                "lua-language-server",
                &p,
                &archive,
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap();
        let (launch, _) = manager.launch("lua-language-server").unwrap();
        assert_eq!(launch.arguments, ["--custom"]);
        assert_eq!(
            manager
                .read("lua-language-server")
                .unwrap()
                .unwrap()
                .environment["EXAMPLE"],
            "value"
        );
    }
    fn tar_fixture(path: &Path, entries: &[(&str, tar::EntryType, &[u8])]) {
        let output = flate2::write::GzEncoder::new(
            File::create(path).unwrap(),
            flate2::Compression::default(),
        );
        let mut builder = tar::Builder::new(output);
        for (name, kind, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(data.len() as u64);
            header.set_entry_type(*kind);
            header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
            header.set_cksum();
            builder.append(&header, *data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
    }
    #[test]
    fn tar_rejects_traversal_links_duplicate_names_and_metadata_entries() {
        for (name, kind) in [
            ("../escape", tar::EntryType::Regular),
            ("/escape", tar::EntryType::Regular),
            ("a\\b", tar::EntryType::Regular),
            ("C:evil", tar::EntryType::Regular),
            ("server", tar::EntryType::Symlink),
            ("server", tar::EntryType::Link),
            ("server", tar::EntryType::Fifo),
            ("server", tar::EntryType::GNULongName),
            ("server", tar::EntryType::XHeader),
            ("server", tar::EntryType::Directory),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join("server.tar.gz");
            tar_fixture(&archive, &[(name, kind, b"x")]);
            let mut p = package(&archive, "server", true);
            p.tar = true;
            let manager = Manager::new(dir.path().join("servers"));
            assert!(
                manager
                    .activate("ty", &p, &archive, &AtomicBool::new(false), |_| {})
                    .is_err(),
                "{name} {kind:?}"
            );
            assert!(manager.read("ty").unwrap().is_none());
            assert!(!dir.path().join("escape").exists());
        }
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("server.tar.gz");
        tar_fixture(
            &archive,
            &[
                ("server", tar::EntryType::Regular, b"one"),
                ("server", tar::EntryType::Regular, b"two"),
            ],
        );
        let mut p = package(&archive, "server", true);
        p.tar = true;
        assert!(unpack(
            &archive,
            &dir.path().join("out"),
            &p,
            &AtomicBool::new(false)
        )
        .is_err());
    }
    #[test]
    fn all_presets_validate_and_keep_companion_features_separate() {
        let entries = catalog();
        let mut ids = std::collections::BTreeSet::new();
        for entry in &entries {
            assert!(ids.insert(&entry.id));
            validate(&preset(&entry.id)).unwrap();
        }
        assert_eq!(
            entries.iter().filter(|e| !e.repository.is_empty()).count(),
            6
        );
        assert_eq!(default_arguments("ty"), ["server"]);
        assert!(preset("ty").arguments.is_none());
        assert!(preset("ty").features.completion);
        assert!(!preset("ty").features.formatting);
        assert!(!preset("ruff").features.hover);
        assert!(preset("ruff").features.formatting);
        assert!(preset("ruff").features.diagnostics);
        assert!(preset("ty").priority > preset("ruff").priority);
        assert_eq!(
            preset("lua-language-server").configuration,
            serde_json::json!({"Lua":{}})
        );
    }

    #[test]
    fn native_catalog_resolves_published_release_assets_for_supported_platforms() {
        for (id, fixture) in [
            ("ty", include_str!("../../tests/support/releases/ty.json")),
            (
                "ruff",
                include_str!("../../tests/support/releases/ruff.json"),
            ),
            (
                "lua-language-server",
                include_str!("../../tests/support/releases/lua-language-server.json"),
            ),
            (
                "tombi",
                include_str!("../../tests/support/releases/tombi.json"),
            ),
        ] {
            let release = serde_json::from_str(fixture).unwrap();
            let entry = catalog().into_iter().find(|e| e.id == id).unwrap();
            for os in ["linux", "macos", "windows"] {
                for arch in ["x86_64", "aarch64"] {
                    let package = Package::resolve(id, &entry.repository, &release, os, arch);
                    if id == "lua-language-server" && os == "windows" && arch == "aarch64" {
                        assert!(package.is_err());
                        continue;
                    }
                    let package = package.unwrap_or_else(|e| panic!("{id} {os} {arch}: {e}"));
                    assert_eq!(package.tar, os != "windows");
                    assert_eq!(package.gzip, os != "windows");
                    assert!(safe_relative(&package.executable));
                    if os == "windows" && id != "lua-language-server" {
                        assert_eq!(package.executable, PathBuf::from(format!("{id}.exe")));
                    }
                }
            }
        }
    }
    #[test]
    #[ignore = "requires verified upstream archives and release JSON in HEDIT_LSP_ASSET_DIR"]
    fn live_cached_native_installs_start_and_serve_language_requests() {
        use super::super::{
            client::{Client, ClientSettings, Processes},
            text,
        };
        let assets =
            PathBuf::from(std::env::var_os("HEDIT_LSP_ASSET_DIR").expect("HEDIT_LSP_ASSET_DIR"));
        for (id, metadata, filename, language, source, method) in [
            (
                "ty",
                "astral-sh-ty.json",
                "main.py",
                "python",
                "answer: int = 42\nprint(answer)\n",
                "textDocument/hover",
            ),
            (
                "ruff",
                "astral-sh-ruff.json",
                "main.py",
                "python",
                "answer=42\n",
                "textDocument/formatting",
            ),
            (
                "lua-language-server",
                "LuaLS-lua-language-server.json",
                "main.lua",
                "lua",
                "local answer = 42\nprint(answer)\n",
                "textDocument/hover",
            ),
            (
                "tombi",
                "tombi-toml-tombi.json",
                "example.toml",
                "toml",
                "answer=42\n",
                "textDocument/formatting",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let manager = Manager::new(root.join("servers"));
            let entry = catalog().into_iter().find(|e| e.id == id).unwrap();
            let release =
                serde_json::from_slice(&fs::read(assets.join(metadata)).unwrap()).unwrap();
            let package = Package::resolve(
                id,
                &entry.repository,
                &release,
                std::env::consts::OS,
                std::env::consts::ARCH,
            )
            .unwrap();
            let archive = assets.join(package.url.rsplit('/').next().unwrap());
            manager
                .activate(id, &package, &archive, &AtomicBool::new(false), |s| {
                    eprintln!("{id}: {s}")
                })
                .unwrap();
            let r = manager.read(id).unwrap().unwrap();
            let (launch, lease, image) = manager.launch_checked(id).unwrap();
            eprintln!("{id}: {:?} {:?}", launch.executable, launch.arguments);
            let settings = ClientSettings {
                configuration: r.configuration,
                initialization_options: r.initialization_options.unwrap(),
                environment: r.environment,
                section: id.into(),
                workspace: None,
            };
            let mut client = Client::start_owned(
                launch,
                lease,
                image,
                &root,
                settings,
                &AtomicBool::new(false),
                std::sync::Arc::new(Processes::default()),
            )
            .unwrap();
            let file = root.join(filename);
            fs::write(&file, source).unwrap();
            let uri = text::uri(&file).unwrap();
            client.notify("textDocument/didOpen", serde_json::json!({"textDocument":{"uri":uri,"languageId":language,"version":1,"text":source}})).unwrap();
            let position = client
                .encoding
                .position(source, source.find("answer").unwrap() + 2)
                .unwrap();
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                let result = client.request(method, serde_json::json!({"textDocument":{"uri":uri},"position":position,"options":{"tabSize":4,"insertSpaces":true}}), &AtomicBool::new(false), Duration::from_secs(10));
                if result.as_ref().is_ok_and(|v| {
                    !v.is_null()
                        && (id != "lua-language-server"
                            || v["contents"]["value"]
                                .as_str()
                                .is_some_and(|s| s.contains("answer")))
                }) {
                    eprintln!("{id}: {method}: {}", result.unwrap());
                    break;
                }
                assert!(
                    Instant::now() < until,
                    "{id}: {result:?} logs {:?}",
                    client.logs.lock().unwrap()
                );
                std::thread::sleep(Duration::from_millis(100));
            }
            client.stop();
            drop(client);
            manager.remove(id).unwrap();
            assert!(manager.list().unwrap().is_empty());
            assert!(file.is_file());
        }
    }
    #[cfg(unix)]
    #[test]
    fn path_detection_skips_relative_entries_and_nonexecutable_files() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        fs::write(first.join("gopls"), "never run").unwrap();
        fs::set_permissions(first.join("gopls"), fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(second.join("gopls"), "never run").unwrap();
        fs::set_permissions(second.join("gopls"), fs::Permissions::from_mode(0o700)).unwrap();
        let path =
            std::env::join_paths([Path::new("."), Path::new("relative"), &first, &second]).unwrap();
        assert_eq!(detect_in("gopls", &path).unwrap(), second.join("gopls"));
        assert!(detect_in("missing", &path).is_err());
        assert!(detect("custom-id").is_err());
    }
    #[test]
    fn release_versions_cannot_escape_installation_paths() {
        let mut bad = release();
        bad["tag_name"] = serde_json::json!("v1/../../escape");
        for (id, repo) in [
            ("clangd", "clangd/clangd"),
            ("tombi", "tombi-toml/tombi"),
            ("lua-language-server", "LuaLS/lua-language-server"),
        ] {
            assert!(Package::resolve(id, repo, &bad, "linux", "x86_64")
                .unwrap_err()
                .contains("Unsafe release"));
        }
    }
    #[test]
    fn registrations_cannot_exceed_the_pretty_printed_storage_limit() {
        let mut registration = preset("ty");
        registration.environment = (0..128)
            .map(|i| (format!("VARIABLE_{i}"), "x".repeat(7800)))
            .collect();
        registration.arguments = Some((0..128).map(|_| "a".repeat(150)).collect());
        let size = serde_json::to_vec(&registration).unwrap().len();
        registration.configuration =
            serde_json::json!({"padding":"x".repeat(1024 * 1024 - size - 64)});
        assert!(serde_json::to_vec(&registration).unwrap().len() < 1024 * 1024);
        assert!(serde_json::to_vec_pretty(&registration).unwrap().len() > 1024 * 1024);
        assert!(validate(&registration).is_err());
    }
}
