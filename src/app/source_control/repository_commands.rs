use super::*;
use hedit::git::{Branch, RemoteBranch, RepositoryOperation, Stash, StashMode};

pub(in crate::app) enum RepositoryPrompt {
    BranchFrom {
        source: String,
        reference: String,
        name: String,
    },
    Stash {
        mode: StashMode,
        message: String,
    },
    Worktree {
        branch: String,
        destination: String,
        create: bool,
    },
}

impl RepositoryPrompt {
    pub(super) fn title(&self) -> &'static str {
        match self {
            Self::BranchFrom { .. } => "Create Branch from",
            Self::Stash {
                mode: StashMode::Tracked,
                ..
            } => "Stash Changes",
            Self::Stash {
                mode: StashMode::IncludeUntracked,
                ..
            } => "Stash Changes (Include Untracked)",
            Self::Stash {
                mode: StashMode::Staged,
                ..
            } => "Stash Staged Changes",
            Self::Worktree { .. } => "Create Worktree",
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        first: bool,
        submit: bool,
        keep: &mut bool,
    ) -> bool {
        let (entered, ready, button) = match self {
            Self::BranchFrom {
                reference, name, ..
            } => {
                ui.label(format!("Starting point: {reference}"));
                let entered =
                    git_prompt_input(ui, ctx, name, "git-branch-from-name", "Branch name", first);
                (entered, !name.trim().is_empty(), "Create Branch")
            }
            Self::Stash { message, .. } => {
                let entered = git_prompt_input(
                    ui,
                    ctx,
                    message,
                    "git-stash-message",
                    "Message (optional)",
                    first,
                );
                (entered, true, "Stash Changes")
            }
            Self::Worktree {
                branch,
                destination,
                create,
            } => {
                let focus_destination = if *create {
                    git_prompt_input(
                        ui,
                        ctx,
                        branch,
                        "git-worktree-branch",
                        "New branch name",
                        first,
                    )
                } else {
                    ui.label(format!("Branch: {branch}"));
                    first
                };
                ui.label("Full path to a new folder");
                let entered = git_prompt_input(
                    ui,
                    ctx,
                    destination,
                    "git-worktree-folder",
                    "New worktree folder",
                    focus_destination,
                );
                (
                    entered,
                    !branch.trim().is_empty() && !destination.trim().is_empty(),
                    "Create Worktree",
                )
            }
        };
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("Cancel").clicked() {
                *keep = false;
                return false;
            }
            let accepted = ui.add_enabled(ready, egui::Button::new(button)).clicked()
                || (ready && (entered || submit));
            if accepted {
                *keep = false;
            }
            accepted
        })
        .inner
    }

    pub(super) fn operation(&self) -> Operation {
        Operation::Repository(match self {
            Self::BranchFrom { source, name, .. } => RepositoryOperation::CreateBranchFrom {
                source: source.clone(),
                name: name.trim().into(),
            },
            Self::Stash { mode, message } => RepositoryOperation::Stash {
                mode: *mode,
                message: message.trim().into(),
            },
            Self::Worktree {
                branch,
                destination,
                create,
            } => RepositoryOperation::AddWorktree {
                path: PathBuf::from(destination.trim()),
                branch: branch.trim().into(),
                create: *create,
            },
        })
    }
}

impl HeditApp {
    pub(super) fn git_remote_commands(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        snapshot: &Snapshot,
    ) {
        ui.add_enabled_ui(!snapshot.remotes.is_empty(), |ui| {
            if ui.button("Fetch").clicked() {
                self.git_action(
                    ctx,
                    Operation::Repository(RepositoryOperation::Fetch {
                        remote: None,
                        prune: false,
                    }),
                );
                ui.close();
            }
            if ui.button("Fetch (Prune)").clicked() {
                self.git_action(
                    ctx,
                    Operation::Repository(RepositoryOperation::Fetch {
                        remote: None,
                        prune: true,
                    }),
                );
                ui.close();
            }
            ui.menu_button("Fetch from", |ui| {
                for remote in &snapshot.remotes {
                    ui.menu_button(remote, |ui| {
                        for (label, prune) in [("Fetch", false), ("Fetch (Prune)", true)] {
                            if ui.button(label).clicked() {
                                self.git_action(
                                    ctx,
                                    Operation::Repository(RepositoryOperation::Fetch {
                                        remote: Some(remote.clone()),
                                        prune,
                                    }),
                                );
                                ui.close();
                            }
                        }
                    });
                }
            });
        });
        let available = !snapshot.unborn
            && snapshot.branch != "(detached)"
            && snapshot.operation.is_none()
            && !snapshot.remote_branches.is_empty();
        ui.add_enabled_ui(available, |ui| {
            for (label, rebase) in [("Pull from", false), ("Pull (Rebase) from", true)] {
                ui.menu_button(label, |ui| {
                    egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                        for branch in &snapshot.remote_branches {
                            let name = format!("{}/{}", branch.remote, branch.name);
                            if ui.button(&name).clicked() {
                                let operation = Operation::Repository(RepositoryOperation::Pull {
                                    remote: branch.remote.clone(),
                                    branch: branch.name.clone(),
                                    rebase,
                                    expected_head: snapshot.oid.clone(),
                                    expected_branch: snapshot.branch.clone(),
                                });
                                if rebase {
                                    self.git_confirm("Pull (Rebase)",
                                        format!("Fetch {name} and replay local commits from {} on top of it. Local commit IDs can change.", snapshot.branch),
                                        operation,
                                    );
                                } else {
                                    self.git_action(ctx, operation);
                                }
                                ui.close();
                            }
                        }
                    });
                });
            }
        });
    }

    pub(super) fn git_branch_from_menu(&mut self, ui: &mut egui::Ui, snapshot: &Snapshot) {
        ui.add_enabled_ui(!snapshot.unborn && snapshot.operation.is_none(), |ui| {
            ui.menu_button("Create Branch from", |ui| {
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for branch in &snapshot.branches {
                            if ui
                                .button(&branch.name)
                                .on_hover_text(&branch.reference)
                                .clicked()
                            {
                                self.git_branch_from(branch);
                                ui.close();
                            }
                        }
                    });
            });
        });
    }

    fn git_branch_from(&mut self, branch: &Branch) {
        self.source_control.prompt = Some(Prompt::Repository(RepositoryPrompt::BranchFrom {
            source: branch.oid.clone(),
            reference: branch.reference.clone(),
            name: String::new(),
        }));
    }

    pub(super) fn git_branch_extra_actions(
        &mut self,
        ui: &mut egui::Ui,
        _ctx: &egui::Context,
        snapshot: &Snapshot,
        branch: &Branch,
    ) {
        if ui
            .add_enabled(
                snapshot.operation.is_none(),
                egui::Button::new("Create Branch from This..."),
            )
            .clicked()
        {
            self.git_branch_from(branch);
            ui.close();
        }
        for remote in snapshot
            .remote_branches
            .iter()
            .filter(|remote| remote.tracking_ref == branch.reference)
        {
            let name = format!("{}/{}", remote.remote, remote.name);
            if ui
                .button(format!("Delete Remote Branch {name}..."))
                .clicked()
            {
                self.git_confirm_remote_branch_delete(remote);
                ui.close();
            }
        }
    }

    fn git_confirm_remote_branch_delete(&mut self, branch: &RemoteBranch) {
        self.git_confirm(
            "Delete Remote Branch",
            format!("Delete branch {} on remote {}? This changes the remote repository. Git checks the branch still points to {}.",
                branch.name, branch.remote, branch.oid),
            Operation::Repository(RepositoryOperation::DeleteRemoteBranch {
                remote: branch.remote.clone(),
                branch: branch.name.clone(),
                expected: branch.oid.clone(),
            }),
        );
    }

    pub(super) fn git_stash_modes(&mut self, ui: &mut egui::Ui, snapshot: &Snapshot) {
        let available = !snapshot.unborn
            && snapshot.operation.is_none()
            && !snapshot.files.iter().any(|file| file.conflict);
        let tracked = snapshot.files.iter().any(|file| !file.untracked());
        let staged = snapshot.files.iter().any(FileStatus::staged);
        for (label, mode, enabled) in [
            ("Stash Changes...", StashMode::Tracked, tracked),
            (
                "Stash Changes (Include Untracked)...",
                StashMode::IncludeUntracked,
                !snapshot.files.is_empty(),
            ),
            ("Stash Staged Changes...", StashMode::Staged, staged),
        ] {
            let response = ui.add_enabled(available && enabled, egui::Button::new(label));
            let response = if mode == StashMode::Staged {
                response.on_hover_text("Requires Git 2.35 or later")
            } else {
                response
            };
            if response.clicked() {
                self.source_control.prompt = Some(Prompt::Repository(RepositoryPrompt::Stash {
                    mode,
                    message: String::new(),
                }));
                ui.close();
            }
        }
    }

    pub(super) fn git_pop_stash(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context, stash: &Stash) {
        if ui.button("Pop...").clicked() {
            self.git_confirm(
                "Pop Stash",
                format!("Restore {} and its staging state, then drop the stash if restoration succeeds?", stash.subject),
                Operation::Repository(RepositoryOperation::PopStash {
                    name: stash.name.clone(),
                    oid: stash.oid.clone(),
                    subject: stash.subject.clone(),
                }),
            );
            ui.close();
        }
    }

    pub(super) fn git_worktree_commands(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        snapshot: &Snapshot,
    ) {
        if self.workspace.remote.is_some() {
            return;
        }
        if snapshot.worktrees.is_empty() {
            ui.add_enabled(false, egui::Button::new("Worktrees"))
                .on_disabled_hover_text("Worktree actions require Git 2.36 or later");
            return;
        }
        ui.menu_button("Worktrees", |ui| {
            if ui.add_enabled(!snapshot.unborn, egui::Button::new("Create Worktree...")).clicked() {
                self.source_control.prompt = Some(Prompt::Repository(RepositoryPrompt::Worktree {
                    branch: String::new(),
                    destination: String::new(),
                    create: true,
                }));
                ui.close();
            }
            ui.add_enabled_ui(!snapshot.unborn, |ui| {
                ui.menu_button("Create Worktree from Existing Branch", |ui| {
                    egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                        for branch in snapshot.branches.iter().filter(|branch| !branch.remote && !branch.current) {
                            if snapshot.worktrees.iter().any(|tree| tree.branch.as_ref() == Some(&branch.name)) {
                                continue;
                            }
                            if ui.button(&branch.name).clicked() {
                                self.source_control.prompt = Some(Prompt::Repository(RepositoryPrompt::Worktree {
                                    branch: branch.name.clone(),
                                    destination: String::new(),
                                    create: false,
                                }));
                                ui.close();
                            }
                        }
                    });
                });
            });
            if !snapshot.worktrees.is_empty() {
                ui.separator();
            }
            egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                for tree in &snapshot.worktrees {
                    let path = tree.path.display().to_string();
                    let branch = tree.branch.as_deref().unwrap_or(if tree.bare { "Bare" } else { "Detached HEAD" });
                    ui.push_id(&tree.path, |ui| {
                        ui.menu_button(format!("{branch} ({path})"), |ui| {
                            let available = !tree.bare && !tree.prunable && tree.path != snapshot.root;
                            if ui.add_enabled(available, egui::Button::new("Open Worktree")).clicked() {
                                let path = tree.path.clone();
                                self.job(ctx, move || hedit::folder::read_directory(path).map(Action::Folder));
                                ui.close();
                            }
                            if ui.add_enabled(available && !tree.main && !tree.locked, egui::Button::new("Remove Worktree...")).clicked() {
                                self.git_confirm(
                                    "Remove Worktree",
                                    format!("Remove the folder {path}? Git checks that the linked worktree is clean. The branch is kept."),
                                    Operation::Repository(RepositoryOperation::RemoveWorktree(tree.clone())),
                                );
                                ui.close();
                            }
                        });
                    });
                }
            });
        });
    }

    pub(super) fn git_worktree_action_blocked(&mut self, operation: &Operation) -> bool {
        let Operation::Repository(RepositoryOperation::RemoveWorktree(tree)) = operation else {
            return false;
        };
        let unsaved = self
            .workspace
            .open
            .iter()
            .filter(|buffer| {
                (buffer.page.info.dirty || self.notebooks.dirty(buffer.view.id))
                    && buffer.page.info.path.as_ref().is_some_and(|path| {
                        hedit::remote::relative_path(&tree.path, Path::new(path)).is_some()
                    })
            })
            .map(|buffer| buffer.view.name.as_str())
            .collect::<Vec<_>>();
        if unsaved.is_empty() {
            return false;
        }
        self.source_control.report_error(
            &mut self.notifications,
            format!(
                "Save or close these edited files in the worktree before removing it: {}",
                unsaved.join(", "),
            ),
        );
        true
    }
}
