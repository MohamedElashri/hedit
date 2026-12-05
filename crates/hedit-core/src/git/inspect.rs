//! Read-only queries resolve revisions to immutable objects before diffing.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistoryScope {
    /// None includes all branches, tags, and HEAD.
    pub reference: Option<String>,
    #[serde(with = "crate::wire_path::option")]
    pub path: Option<PathBuf>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Comparison {
    pub base: String,
    pub head: String,
    pub files: Vec<FileStatus>,
    pub ahead: usize,
    pub behind: usize,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Reconciliation {
    pub head: String,
    pub target: String,
    pub incoming: Vec<BranchCommit>,
    pub outgoing: Vec<BranchCommit>,
    pub truncated: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BranchCommit {
    pub oid: String,
    pub subject: String,
    pub equivalent: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct StashPreview {
    pub sections: Vec<StashSection>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct StashSection {
    pub title: String,
    pub kind: DiffKind,
    pub files: Vec<FileStatus>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Tag {
    pub name: String,
    pub object: String,
    pub commit: Option<String>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ReflogEntry {
    pub oid: String,
    pub selector: String,
    pub subject: String,
    pub date: String,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BlameLine {
    pub oid: String,
    pub number: usize,
    pub author: String,
    pub summary: String,
    pub text: String,
}

impl Git {
    pub fn resolve_commit(&self, root: &Path, reference: &str) -> Result<String> {
        if let Some(result) = self.remote(root, crate::backend::GitQuery::Resolve(reference.into()))
        {
            return result;
        }

        valid_ref(reference)?;
        let oid = self.command(
            root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{reference}^{{commit}}"),
            ],
        )?;
        let oid = oid.trim().to_owned();
        check_oid(&oid)?;
        Ok(oid)
    }
    pub fn scoped_history(
        &self,
        root: &Path,
        limit: usize,
        scope: &HistoryScope,
    ) -> Result<Vec<Commit>> {
        if let Some(result) = self.remote(
            root,
            crate::backend::GitQuery::ScopedHistory {
                limit,
                scope: scope.clone(),
            },
        ) {
            return result;
        }

        let mut arguments = args(&[
            "log",
            &format!("-{}", limit.clamp(1, 2000)),
            "--date-order",
            "--format=%H%x00%P%x00%an%x00%ar%x00%D%x00%s%x00",
        ]);
        if let Some(reference) = &scope.reference {
            let commit = self.resolve_commit(root, reference)?;
            if let Some(path) = &scope.path {
                validate_relative(path)?;
                let mut object = OsString::from(format!("{commit}:"));
                object.push(path.as_os_str());
                let kind =
                    self.run(root, &["cat-file".into(), "-t".into(), object], None, false)?;
                if kind.stdout == b"blob\n" || (!kind.success && !root.join(path).is_dir()) {
                    arguments.push("--follow".into());
                }
            }
            arguments.push(commit.into());
        } else {
            arguments.extend(args(&["--branches", "--remotes", "--tags", "HEAD"]));
        }
        arguments.push("--".into());
        if let Some(path) = &scope.path {
            validate_relative(path)?;
            arguments.push(path.as_os_str().into());
        }
        let bytes = match self.checked(root, &arguments, None, false) {
            Ok(bytes) => bytes,
            Err(error) if scope.reference.is_none() => {
                // In an unborn worktree there may still be branches or tags.
                // Retry without HEAD only when Git confirms it is missing.
                let head = self.run(
                    root,
                    &args(&["rev-parse", "--verify", "--quiet", "HEAD"]),
                    None,
                    false,
                )?;
                if head.success {
                    return Err(error);
                }
                arguments.retain(|argument| argument != "HEAD");
                self.checked(root, &arguments, None, false)?
            }
            Err(error) => return Err(error),
        };
        Ok(Self::parse_history(&String::from_utf8_lossy(&bytes)))
    }
    /// Merge-base mode reviews only the head branch's contribution since its fork.
    /// Counts always describe the tips, even when the diff starts at a merge base.
    pub fn compare(
        &self,
        root: &Path,
        base: &str,
        head: &str,
        merge_base: bool,
    ) -> Result<Comparison> {
        if let Some(result) = self.remote(
            root,
            crate::backend::GitQuery::Compare {
                base: base.into(),
                head: head.into(),
                merge_base,
            },
        ) {
            return result;
        }

        self.require_root(root)?;
        let tip = self.resolve_commit(root, base)?;
        let head = self.resolve_commit(root, head)?;
        let counts = self.command(
            root,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("{tip}...{head}"),
            ],
        )?;
        let mut counts = counts.split_whitespace();
        let behind = counts
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or("Invalid comparison counts.")?;
        let ahead = counts
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or("Invalid comparison counts.")?;
        let base = if merge_base {
            self.command(root, &["merge-base", &tip, &head])
                .map_err(|error| format!("Cannot find a common ancestor. Turn off ‘Changes since common ancestor’ to compare the tips directly.\n{error}"))?
                .trim()
                .to_owned()
        } else {
            tip
        };
        check_oid(&base)?;
        let files = self.changed_files(root, &base, &head)?;
        Ok(Comparison {
            base,
            head,
            files,
            ahead,
            behind,
        })
    }
    pub fn reconcile(&self, root: &Path, upstream: &str, limit: usize) -> Result<Reconciliation> {
        if let Some(result) = self.remote(
            root,
            crate::backend::GitQuery::Reconcile {
                upstream: upstream.into(),
                limit,
            },
        ) {
            return result;
        }
        self.require_root(root)?;
        let head = self.resolve_commit(root, "HEAD")?;
        let target = self.resolve_commit(root, upstream)?;
        let range = format!("{target}...{head}");
        let limit = limit.clamp(1, 2000);
        let read = |side: &str| -> Result<Vec<BranchCommit>> {
            let output = self.command(
                root,
                &[
                    "log",
                    side,
                    "--cherry-mark",
                    "--topo-order",
                    "--no-show-signature",
                    "--format=%m%x00%H%x00%s",
                    &format!("-{}", limit + 1),
                    &range,
                    "--",
                ],
            )?;
            Ok(output
                .lines()
                .filter_map(|line| {
                    let mut parts = line.splitn(3, '\0');
                    Some(BranchCommit {
                        equivalent: parts.next()? == "=",
                        oid: parts.next()?.into(),
                        subject: parts.next()?.into(),
                    })
                })
                .collect())
        };
        let mut incoming = read("--left-only")?;
        let mut outgoing = read("--right-only")?;
        let truncated = incoming.len() > limit || outgoing.len() > limit;
        incoming.truncate(limit);
        outgoing.truncate(limit);
        Ok(Reconciliation {
            head,
            target,
            incoming,
            outgoing,
            truncated,
        })
    }

    pub fn stash_preview(&self, root: &Path, oid: &str) -> Result<StashPreview> {
        if let Some(result) = self.remote(root, crate::backend::GitQuery::StashPreview(oid.into()))
        {
            return result;
        }
        self.require_root(root)?;
        check_oid(oid)?;
        let parents = self.command(root, &["rev-list", "--parents", "-n", "1", oid])?;
        let parents: Vec<_> = parents.split_whitespace().collect();
        let [_, base, index, remaining @ ..] = parents.as_slice() else {
            return Err("The saved stash has no base or index to compare.".into());
        };
        let section = |title: &str, base: &str, head: &str| -> Result<StashSection> {
            Ok(StashSection {
                title: title.into(),
                files: self.changed_files(root, base, head)?,
                kind: DiffKind::Compare {
                    base: base.into(),
                    head: head.into(),
                },
            })
        };
        let mut sections = vec![
            section("Staged changes", base, index)?,
            section("Unstaged changes", index, oid)?,
        ];
        if let [untracked] = remaining {
            sections.push(StashSection {
                title: "Untracked files".into(),
                files: self.commit_files(root, untracked)?,
                kind: DiffKind::Commit((*untracked).into()),
            });
        }
        Ok(StashPreview { sections })
    }

    pub fn tags(&self, root: &Path) -> Result<Vec<Tag>> {
        if let Some(result) = self.remote(root, crate::backend::GitQuery::Tags) {
            return result;
        }

        let text = self.command(root, &["for-each-ref", "--sort=-creatordate", "--format=%(refname:strip=2)%00%(objectname)%00%(objecttype)%00%(*objectname)%00%(*objecttype)", "refs/tags"])?;
        let mut nested = Vec::new();
        let mut tags: Vec<_> = text
            .lines()
            .filter_map(|line| {
                let fields: Vec<_> = line.split('\0').collect();
                if fields.len() != 5 {
                    return None;
                }
                let commit = match (fields[2], fields[4]) {
                    ("commit", _) => Some(fields[1].into()),
                    (_, "commit") => Some(fields[3].into()),
                    _ => None,
                };
                if fields[4] == "tag" {
                    nested.push(fields[1]);
                }
                Some(Tag {
                    name: fields[0].into(),
                    object: fields[1].into(),
                    commit,
                })
            })
            .collect();
        if !nested.is_empty() {
            let input: String = nested.iter().map(|oid| format!("{oid}^{{}}\n")).collect();
            let output = self.checked(
                root,
                &args(&["cat-file", "--batch-check=%(objectname) %(objecttype)"]),
                Some(input.as_bytes()),
                false,
            )?;
            let peeled = String::from_utf8_lossy(&output);
            let commits: std::collections::HashMap<_, _> =
                nested.into_iter().zip(peeled.lines()).collect();
            for tag in &mut tags {
                if let Some(oid) = commits
                    .get(tag.object.as_str())
                    .and_then(|result| result.strip_suffix(" commit"))
                {
                    tag.commit = Some(oid.to_owned());
                }
            }
        }
        Ok(tags)
    }
    pub fn reflog(&self, root: &Path, limit: usize) -> Result<Vec<ReflogEntry>> {
        if let Some(result) = self.remote(root, crate::backend::GitQuery::Reflog(limit)) {
            return result;
        }

        self.require_root(root)?;
        // An unborn HEAD has no log. Propagate cancellation and process errors.
        if !self
            .run(root, &args(&["rev-parse", "--verify", "HEAD"]), None, false)?
            .success
        {
            return Ok(vec![]);
        }
        let text = self.command(
            root,
            &[
                "reflog",
                "show",
                &format!("-{}", limit.clamp(1, 2000)),
                "--format=%H%x00%gd%x00%gs%x00%ar%x00",
                "HEAD",
                "--",
            ],
        )?;
        let fields: Vec<_> = text.split('\0').collect();
        Ok(fields
            .as_chunks::<4>()
            .0
            .iter()
            .map(|v| ReflogEntry {
                oid: v[0].trim_start_matches('\n').into(),
                selector: v[1].into(),
                subject: v[2].into(),
                date: v[3].into(),
            })
            .collect())
    }
    /// Blame committed text only: unsaved and unstaged edits never masquerade as history.
    pub fn blame(&self, root: &Path, reference: &str, path: &Path) -> Result<Vec<BlameLine>> {
        if let Some(result) = self.remote(
            root,
            crate::backend::GitQuery::Blame {
                reference: reference.into(),
                path: path.to_owned(),
            },
        ) {
            return result;
        }

        validate_relative(path)?;
        let oid = self.resolve_commit(root, reference)?;
        let mut arguments = args(&["blame", "--line-porcelain", &oid, "--"]);
        arguments.push(path.as_os_str().into());
        let bytes = self.checked(root, &arguments, None, false)?;
        if bytes.contains(&0) {
            return Err("Line history is available for text files only.".into());
        }
        let mut result = Vec::new();
        let (mut commit, mut number, mut author, mut summary) =
            (String::new(), 0, String::new(), String::new());
        for raw in bytes.split(|byte| *byte == b'\n') {
            let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
            if let Some(text) = raw.strip_prefix(b"\t") {
                // Metadata can include raw filename bytes when core.quotePath is
                // false. Only the source itself must be UTF-8.
                let text =
                    std::str::from_utf8(text).map_err(|_| "Line history requires UTF-8 text.")?;
                result.push(BlameLine {
                    oid: commit.clone(),
                    number,
                    author: author.clone(),
                    summary: summary.clone(),
                    text: text.into(),
                });
            } else {
                let line = String::from_utf8_lossy(raw);
                if let Some(value) = line.strip_prefix("author ") {
                    author = value.into();
                } else if let Some(value) = line.strip_prefix("summary ") {
                    summary = value.into();
                } else {
                    let parts: Vec<_> = line.split_whitespace().collect();
                    if parts.len() >= 3 && check_oid(parts[0]).is_ok() {
                        commit = parts[0].into();
                        number = parts[2].parse().map_err(|_| "Invalid blame line number.")?;
                        author.clear();
                        summary.clear();
                    }
                }
            }
        }
        Ok(result)
    }
}
