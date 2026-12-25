//! Bounded, read-only host discovery. OpenSSH remains responsible for resolving
//! Host/Match options at connection time. Discovery never executes Match exec.
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Component, Path, PathBuf},
};

#[derive(Default)]
pub struct Hosts {
    pub aliases: Vec<String>,
    pub warnings: Vec<String>,
}

/// Observe a config entry or the children of an Include glob directory.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WatchScope {
    Entry,
    Children,
}

/// Read a selected config, or the normal user and system configurations.
pub fn discover(config: Option<&Path>, home: &Path) -> Hosts {
    discover_with(config, home, |_, _| {})
}

/// Observe paths before they are read, including absent files and empty globs.
pub fn discover_with(
    config: Option<&Path>,
    home: &Path,
    observe: impl FnMut(&Path, WatchScope),
) -> Hosts {
    let mut scan = Scan::new(home, observe);
    let user_directory = home.join(".ssh");
    let user = IncludeScope::User(&user_directory);
    if let Some(path) = config {
        scan.file(path, 0, false, user);
    } else {
        scan.file(&user_directory.join("config"), 0, true, user);
        #[cfg(unix)]
        {
            let system = Path::new("/etc/ssh");
            scan.file(
                &system.join("ssh_config"),
                0,
                true,
                IncludeScope::System(system),
            );
        }
        #[cfg(windows)]
        if let Some(program_data) = std::env::var_os("PROGRAMDATA") {
            let system = PathBuf::from(program_data).join("ssh");
            scan.file(
                &system.join("ssh_config"),
                0,
                true,
                IncludeScope::System(&system),
            );
        }
    }
    scan.finish()
}

#[derive(Clone, Copy)]
enum IncludeScope<'a> {
    User(&'a Path),
    System(&'a Path),
}

struct Scan<'a, F> {
    home: &'a Path,
    observe: F,
    files: usize,
    bytes: usize,
    seen: BTreeSet<(PathBuf, bool)>,
    aliases: BTreeMap<String, String>,
    warnings: Vec<String>,
    limited: bool,
}
impl<'a, F: FnMut(&Path, WatchScope)> Scan<'a, F> {
    fn new(home: &'a Path, observe: F) -> Self {
        Self {
            home,
            observe,
            files: 0,
            bytes: 0,
            seen: BTreeSet::new(),
            aliases: BTreeMap::new(),
            warnings: vec![],
            limited: false,
        }
    }

    fn finish(mut self) -> Hosts {
        if self.limited {
            self.warnings
                .push("SSH config discovery limit reached. Some aliases may be missing.".into());
        }
        let mut aliases: Vec<_> = self.aliases.into_values().collect();
        aliases.sort_unstable();
        Hosts {
            aliases,
            warnings: self.warnings,
        }
    }

    fn file(&mut self, path: &Path, depth: usize, optional: bool, scope: IncludeScope<'_>) {
        if self.files >= 128 || depth > 8 || self.bytes >= 1024 * 1024 {
            self.limited = true;
            return;
        }
        (self.observe)(path, WatchScope::Entry);
        let path = match std::fs::canonicalize(path) {
            Ok(canonical) => {
                if canonical != path {
                    (self.observe)(&canonical, WatchScope::Entry);
                }
                canonical
            }
            Err(e) if optional && e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                self.warnings.push(format!("{}: {e}", path.display()));
                return;
            }
        };
        if !self
            .seen
            .insert((path.clone(), matches!(scope, IncludeScope::User(_))))
        {
            return;
        }
        self.files += 1;
        let result = (|| -> std::io::Result<String> {
            let file = hedit_core::file_io::open_regular(&path)?;
            if !file.metadata()?.is_file() {
                return Err(std::io::Error::other("Not a regular SSH config"));
            }
            let mut bytes = vec![];
            file.take((1024 * 1024 - self.bytes + 1) as u64)
                .read_to_end(&mut bytes)?;
            self.bytes += bytes.len();
            if self.bytes > 1024 * 1024 {
                return Err(std::io::Error::other("SSH config exceeds discovery limit"));
            }
            String::from_utf8(bytes).map_err(std::io::Error::other)
        })();
        let text = match result {
            Ok(text) => text,
            Err(e) => {
                self.warnings.push(format!("{}: {e}", path.display()));
                return;
            }
        };
        let text = if let Some(text) = text.strip_prefix('\u{feff}') {
            self.warnings.push(format!(
                "{}: Save as UTF-8 without a byte order mark so OpenSSH can read this config.",
                path.display()
            ));
            text
        } else {
            &text
        };
        let mut warned_system_tilde = false;
        for line in text.lines() {
            let fields = tokens(line);
            let Some(key) = fields.first() else {
                continue;
            };
            if key.eq_ignore_ascii_case("host") {
                for alias in &fields[1..] {
                    // Pattern and negated entries are selectors, not destinations.
                    if valid_alias(alias) {
                        let key = alias.to_ascii_lowercase();
                        if self.aliases.len() == 512 && !self.aliases.contains_key(&key) {
                            self.limited = true;
                        } else {
                            self.aliases.entry(key).or_insert_with(|| alias.clone());
                        }
                    }
                }
            } else if key.eq_ignore_ascii_case("include") {
                for pattern in &fields[1..] {
                    // OpenSSH keeps the top-level configuration's scope when
                    // resolving includes, even across absolute paths and symlinks.
                    let expanded = match scope {
                        IncludeScope::User(base) => pattern
                            .strip_prefix("~/")
                            .map_or_else(|| base.join(pattern), |tail| self.home.join(tail)),
                        IncludeScope::System(_) if pattern.starts_with('~') => {
                            if !warned_system_tilde {
                                self.warnings.push(format!(
                                    "{}: Use an absolute or system-relative SSH Include path.",
                                    path.display()
                                ));
                                warned_system_tilde = true;
                            }
                            continue;
                        }
                        IncludeScope::System(base) => base.join(pattern),
                    };
                    for included in expand(&expanded, &mut self.observe) {
                        self.file(&included, depth + 1, true, scope);
                    }
                }
            }
        }
    }
}
pub fn valid_alias(alias: &str) -> bool {
    !alias.is_empty()
        && !alias.starts_with('-')
        && alias.len() <= 253
        && alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))
        && !alias.contains(['*', '?', '!'])
        && (!alias.contains('[') || alias.contains(':'))
}
/// Tokenize the discovery directives, accepting quotes, escapes, comments and =.
fn tokens(line: &str) -> Vec<String> {
    let mut result = vec![];
    let mut word = String::new();
    let mut quote = None;
    let mut escape = false;
    for c in line.chars() {
        if escape {
            word.push(c);
            escape = false;
            continue;
        }
        if c == '\\' {
            escape = true;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c == '#' {
            break;
        } else if c.is_whitespace()
            || (c == '=' && (result.is_empty() || (result.len() == 1 && word.is_empty())))
        {
            if !word.is_empty() {
                result.push(std::mem::take(&mut word));
            }
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        result.push(word);
    }
    result
}
fn expand(pattern: &Path, observe: &mut impl FnMut(&Path, WatchScope)) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::new()];
    for component in pattern.components() {
        if let Component::Normal(name) = component {
            let name = name.to_string_lossy();
            if name.contains(['*', '?', '[']) {
                let mut regex = String::from("^");
                let mut class = false;
                for c in name.chars() {
                    match c {
                        '*' if !class => regex.push_str(".*"),
                        '?' if !class => regex.push('.'),
                        '[' => {
                            class = true;
                            regex.push('[');
                        }
                        ']' if class => {
                            class = false;
                            regex.push(']');
                        }
                        _ if class => regex.push(c),
                        _ => regex.push_str(&regex::escape(&c.to_string())),
                    }
                }
                regex.push('$');
                let Ok(regex) = regex::Regex::new(&regex) else {
                    return vec![];
                };
                paths = paths
                    .iter()
                    .flat_map(|p| {
                        observe(p, WatchScope::Children);
                        std::fs::read_dir(p).into_iter().flatten().take(4096)
                    })
                    .filter_map(Result::ok)
                    .filter(|e| regex.is_match(&e.file_name().to_string_lossy()))
                    .take(128)
                    .map(|e| e.path())
                    .collect();
            } else {
                for p in &mut paths {
                    p.push(component.as_os_str());
                }
            }
        } else {
            for p in &mut paths {
                p.push(component.as_os_str());
            }
        }
    }
    paths.sort();
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovers_aliases_and_includes_without_evaluating_match_commands() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = dir.path().join(".ssh");
        std::fs::create_dir_all(ssh.join("config.d")).unwrap();
        std::fs::write(ssh.join("config"), "Host=dev lab * !excluded wild?\n  Port 2222\nInclude config.d/*.conf\nMatch exec \"touch should-never-run\"\nHost 'quoted-host' # comment\nInclude config\n").unwrap();
        std::fs::write(
            ssh.join("config.d/a.conf"),
            "hOsT cluster\nInclude ~/extra\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("extra"), "Host extra\n").unwrap();
        let hosts = discover(Some(&ssh.join("config")), dir.path());
        assert_eq!(
            hosts.aliases,
            ["cluster", "dev", "extra", "lab", "quoted-host"]
        );
        assert!(hosts.warnings.is_empty(), "{:?}", hosts.warnings);
        assert!(!dir.path().join("should-never-run").exists());
    }

    #[test]
    fn nested_includes_keep_the_top_level_config_scope() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let user = home.join(".ssh");
        let system = directory.path().join("system");
        let external = directory.path().join("shared-config");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        std::fs::write(&external, "Include nested.conf\n").unwrap();
        let external_path = external.to_string_lossy().replace('\\', "/");
        let config = format!("Include \"{external_path}\"\n");
        std::fs::write(user.join("config"), &config).unwrap();
        std::fs::write(system.join("ssh_config"), &config).unwrap();
        std::fs::write(user.join("nested.conf"), "Host user-nested\n").unwrap();
        std::fs::write(system.join("nested.conf"), "Host system-nested\n").unwrap();

        let mut scan = Scan::new(&home, |_, _| {});
        scan.file(&user.join("config"), 0, false, IncludeScope::User(&user));
        scan.file(
            &system.join("ssh_config"),
            0,
            false,
            IncludeScope::System(&system),
        );
        let hosts = scan.finish();
        assert_eq!(hosts.aliases, ["system-nested", "user-nested"]);
        assert!(hosts.warnings.is_empty(), "{:?}", hosts.warnings);

        // Selecting another file with ssh -F still uses per-user resolution.
        let selected = discover(Some(&system.join("ssh_config")), &home);
        assert_eq!(selected.aliases, ["user-nested"]);
    }

    #[test]
    fn reports_an_encoding_problem_and_deduplicates_aliases_by_case() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config");
        std::fs::write(&config, "\u{feff}Host DevBox\nHost devbox OTHER\n").unwrap();
        let hosts = discover(Some(&config), directory.path());
        assert_eq!(hosts.aliases, ["DevBox", "OTHER"]);
        assert!(hosts.warnings[0].contains("without a byte order mark"));
    }

    #[test]
    fn reports_when_the_alias_budget_omits_hosts() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config");
        let text: String = (0..513)
            .map(|index| format!("Host box-{index}\n"))
            .collect();
        std::fs::write(&config, text).unwrap();
        let hosts = discover(Some(&config), directory.path());
        assert_eq!(hosts.aliases.len(), 512);
        assert!(hosts.warnings[0].contains("discovery limit reached"));
    }

    #[test]
    fn selected_missing_or_oversized_config_reports_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        assert!(!discover(Some(&config), dir.path()).warnings.is_empty());
        std::fs::write(&config, "x".repeat(1024 * 1024 + 1)).unwrap();
        assert!(!discover(Some(&config), dir.path()).warnings.is_empty());
    }

    #[test]
    fn discovery_observes_empty_globs_and_missing_explicit_includes() {
        let directory = tempfile::tempdir().unwrap();
        let ssh = directory.path().join(".ssh");
        let config = directory.path().join("config");
        std::fs::write(&config, "Include config.d/*.conf missing.conf\nHost test\n").unwrap();
        let mut observed = BTreeSet::new();
        let hosts = discover_with(Some(&config), directory.path(), |path, scope| {
            observed.insert((path.to_owned(), scope));
        });
        assert_eq!(hosts.aliases, ["test"]);
        assert!(observed.contains(&(config, WatchScope::Entry)));
        assert!(observed.contains(&(ssh.join("config.d"), WatchScope::Children)));
        assert!(observed.contains(&(ssh.join("missing.conf"), WatchScope::Entry)));
    }
}
