use super::*;
use hedit::git::{Branch, RemoteBranch, RepositoryOperation, Stash, StashMode};

pub(super) fn git_menu_width(ui: &egui::Ui) -> f32 {
    let metrics = hedit::ui_style::Metrics::for_ui(ui);
    (20.0 * metrics.font).min((ui.ctx().content_rect().width() - metrics.control).max(0.0))
}

fn git_menu_control<'a>(ui: &egui::Ui, button: egui::Button<'a>) -> egui::Button<'a> {
    let height = hedit::ui_style::Metrics::for_ui(ui).control;
    button.min_size(egui::Vec2::splat(height)).truncate()
}

pub(super) fn git_menu_item(
    ui: &mut egui::Ui,
    button: egui::Button<'_>,
    enabled: bool,
) -> egui::Response {
    let button = git_menu_control(ui, button);
    let response = ui.add_enabled(enabled, button);
    controls::focus_outline(ui, &response);
    response
}

pub(super) fn git_menu_button<R>(
    ui: &mut egui::Ui,
    button: egui::Button<'_>,
    enabled: bool,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    use egui::containers::menu::{self, MenuButton, MenuConfig, SubMenuButton};

    let button = git_menu_control(ui, button);
    let enabled = enabled && ui.is_enabled();
    let content = |ui: &mut egui::Ui| {
        if enabled {
            Some(content(ui))
        } else {
            ui.close();
            None
        }
    };
    let (response, inner) = ui
        .add_enabled_ui(enabled, |ui| {
            let config = MenuConfig::find(ui)
                .style(ux::menu_style)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            if menu::is_in_menu(ui) {
                SubMenuButton::from_button(button.right_text(SubMenuButton::arrow_atom(None)))
                    .config(config)
                    .ui(ui, content)
            } else {
                MenuButton::from_button(button)
                    .config(config)
                    .ui(ui, content)
            }
        })
        .inner;
    controls::focus_outline(ui, &response);
    egui::InnerResponse::new(inner.and_then(|menu| menu.inner), response)
}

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
        theme: &Theme,
        first: bool,
        submit: bool,
    ) -> controls::Choice {
        let (entered, ready, button) = match self {
            Self::BranchFrom {
                reference, name, ..
            } => {
                ui.add(egui::Label::new(format!("Starting point: {reference}")).truncate())
                    .on_hover_text(reference.as_str());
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
                    ui.add(egui::Label::new(format!("Branch: {branch}")).truncate())
                        .on_hover_text(branch.as_str());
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
        controls::dialog_buttons(ui, theme, button, ready, entered || submit)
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
        let can_fetch = !snapshot.remotes.is_empty();
        let fetch_actions = [("Fetch", false), ("Fetch (Prune)", true)];
        for (label, prune) in fetch_actions {
            if git_menu_item(ui, egui::Button::new(label), can_fetch).clicked() {
                self.git_action(
                    ctx,
                    Operation::Repository(RepositoryOperation::Fetch {
                        remote: None,
                        prune,
                    }),
                );
                ui.close();
            }
        }
        git_menu_button(ui, egui::Button::new("Fetch from"), can_fetch, |ui| {
            ui.set_width(git_menu_width(ui));
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    for remote in &snapshot.remotes {
                        git_menu_button(ui, egui::Button::new(remote), true, |ui| {
                            for (label, prune) in fetch_actions {
                                if git_menu_item(ui, egui::Button::new(label), true).clicked() {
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
                        })
                        .response
                        .on_hover_text(remote);
                    }
                });
        });
        let can_pull = !snapshot.unborn
            && snapshot.branch != "(detached)"
            && snapshot.operation.is_none()
            && !snapshot.remote_branches.is_empty();
        for (label, rebase) in [("Pull from", false), ("Pull (Rebase) from", true)] {
            git_menu_button(ui, egui::Button::new(label), can_pull, |ui| {
                ui.set_width(git_menu_width(ui));
                egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                        for branch in &snapshot.remote_branches {
                            let name = format!("{}/{}", branch.remote, branch.name);
                            if git_menu_item(ui, egui::Button::new(&name), true)
                                .on_hover_text(&name)
                                .clicked()
                            {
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
    }

    pub(super) fn git_branch_from_menu(&mut self, ui: &mut egui::Ui, snapshot: &Snapshot) {
        controls::wrap_action(ui, "Create Branch from");
        git_menu_button(
            ui,
            egui::Button::new("Create Branch from"),
            !snapshot.unborn && snapshot.operation.is_none(),
            |ui| {
                ui.set_width(git_menu_width(ui));
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for branch in &snapshot.branches {
                            if git_menu_item(ui, egui::Button::new(&branch.name), true)
                                .on_hover_text(&branch.reference)
                                .clicked()
                            {
                                self.git_branch_from(branch);
                                ui.close();
                            }
                        }
                    });
            },
        );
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
        if git_menu_item(
            ui,
            egui::Button::new("Create Branch from This..."),
            snapshot.operation.is_none(),
        )
        .clicked()
        {
            self.git_branch_from(branch);
            ui.close();
        }
        let mut remotes = snapshot
            .remote_branches
            .iter()
            .filter(|remote| remote.tracking_ref == branch.reference)
            .peekable();
        if remotes.peek().is_some() {
            git_menu_button(ui, egui::Button::new("Delete Remote Branch"), true, |ui| {
                ui.set_width(git_menu_width(ui));
                for remote in remotes {
                    let name = format!("{}/{}", remote.remote, remote.name);
                    if controls::destructive_menu_item(ui, &self.theme, &name, true)
                        .on_hover_text(&name)
                        .clicked()
                    {
                        self.git_confirm_remote_branch_delete(remote);
                        ui.close();
                    }
                }
            });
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
            let response = git_menu_item(ui, egui::Button::new(label), available && enabled);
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
        if controls::secondary_button(ui, "Pop...", true).clicked() {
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
        controls::wrap_action(ui, "Worktrees");
        if snapshot.worktrees.is_empty() {
            git_menu_item(ui, egui::Button::new("Worktrees"), false)
                .on_disabled_hover_text("Worktree actions require Git 2.36 or later");
            return;
        }
        git_menu_button(ui, egui::Button::new("Worktrees"), true, |ui| {
            ui.set_width(git_menu_width(ui));
            if git_menu_item(
                ui,
                egui::Button::new("Create Worktree..."),
                !snapshot.unborn,
            )
            .clicked()
            {
                self.source_control.prompt = Some(Prompt::Repository(RepositoryPrompt::Worktree {
                    branch: String::new(),
                    destination: String::new(),
                    create: true,
                }));
                ui.close();
            }
            git_menu_button(
                ui,
                egui::Button::new("Create from Existing Branch"),
                !snapshot.unborn,
                |ui| {
                    ui.set_width(git_menu_width(ui));
                    egui::ScrollArea::vertical()
                        .max_height(280.0)
                        .show(ui, |ui| {
                            for branch in snapshot
                                .branches
                                .iter()
                                .filter(|branch| !branch.remote && !branch.current)
                            {
                                if snapshot
                                    .worktrees
                                    .iter()
                                    .any(|tree| tree.branch.as_ref() == Some(&branch.name))
                                {
                                    continue;
                                }
                                if git_menu_item(ui, egui::Button::new(&branch.name), true)
                                    .on_hover_text(&branch.reference)
                                    .clicked()
                                {
                                    self.source_control.prompt =
                                        Some(Prompt::Repository(RepositoryPrompt::Worktree {
                                            branch: branch.name.clone(),
                                            destination: String::new(),
                                            create: false,
                                        }));
                                    ui.close();
                                }
                            }
                        });
                },
            );
            ui.separator();
            egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                for tree in &snapshot.worktrees {
                    let path = tree.path.display().to_string();
                    let branch = tree.branch.as_deref().unwrap_or(if tree.bare { "Bare" } else { "Detached HEAD" });
                    let folder = tree.path.file_name().unwrap_or(tree.path.as_os_str()).to_string_lossy();
                    ui.push_id(&tree.path, |ui| {
                        git_menu_button(ui, egui::Button::new(format!("{branch} - {folder}")), true, |ui| {
                            let available = !tree.bare && !tree.prunable && tree.checkout_path() != snapshot.root;
                            if git_menu_item(ui, egui::Button::new("Open Worktree"), available).clicked() {
                                self.git_open_worktree(ctx, tree.checkout_path());
                                ui.close();
                            }
                            if git_menu_item(ui, egui::Button::new("Remove Worktree..."), available && !tree.main && !tree.locked).clicked() {
                                self.git_confirm(
                                    "Remove Worktree",
                                    format!("Remove the folder {path}? Git checks that the linked worktree is clean. The branch is kept."),
                                    Operation::Repository(RepositoryOperation::RemoveWorktree(tree.clone())),
                                );
                                ui.close();
                            }
                        })
                        .response
                        .on_hover_text(format!("{branch}\n{path}"));
                    });
                }
            });
        });
    }

    pub(super) fn git_open_worktree(&mut self, ctx: &egui::Context, path: &Path) {
        let path = path.to_owned();
        if self.source_control.repos.contains(&path) {
            self.source_control.change_root(ctx, path);
        } else {
            self.job(ctx, move || {
                hedit::folder::read_directory(path).map(Action::Folder)
            });
        }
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
                        hedit::remote::relative_path(tree.checkout_path(), Path::new(path))
                            .is_some()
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
