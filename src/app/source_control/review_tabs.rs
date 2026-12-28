use super::*;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct DiffTab {
    #[serde(with = "hedit_core::wire_path")]
    root: PathBuf,
    selection: Selection,
}

impl DiffTab {
    fn label(&self) -> String {
        let path = &self.selection.path;
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        let kind = match self.selection.kind {
            DiffKind::Staged => "Staged",
            DiffKind::Conflict => "Merge",
            DiffKind::Commit(_) => "Commit",
            DiffKind::Compare { .. } => "Comparison",
            _ => "Working Tree",
        };
        format!("{name} ({kind})")
    }
}

#[derive(Default)]
pub(super) struct ReviewTabs {
    preview: Option<DiffTab>,
    kept: Vec<DiffTab>,
    pinned: Vec<DiffTab>,
    active: Option<DiffTab>,
}

impl ReviewTabs {
    pub(super) fn open(&mut self, root: PathBuf, selection: Selection) {
        let tab = DiffTab { root, selection };
        if !self.pinned.contains(&tab) && !self.kept.contains(&tab) {
            self.preview = Some(tab.clone());
        }
        self.active = Some(tab);
    }

    pub(super) fn pin_active(&mut self) {
        if let Some(tab) = self.active.clone() {
            if !self.pinned.contains(&tab) {
                self.toggle_pin(&tab);
            }
        }
    }

    pub(super) fn keep_active(&mut self) {
        if self.preview.is_some() && self.preview == self.active {
            self.kept.extend(self.preview.take());
        }
    }

    fn toggle_pin(&mut self, tab: &DiffTab) {
        if let Some(index) = self.pinned.iter().position(|pinned| pinned == tab) {
            self.kept.push(self.pinned.remove(index));
        } else {
            if self.preview.as_ref() == Some(tab) {
                self.preview = None;
            }
            self.kept.retain(|kept| kept != tab);
            self.pinned.push(tab.clone());
        }
    }

    pub(super) fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        let kept = storage
            .and_then(|storage| eframe::get_value::<Vec<DiffTab>>(storage, "git-open-diffs"))
            .unwrap_or_default();
        let pinned = storage
            .and_then(|storage| eframe::get_value::<Vec<DiffTab>>(storage, "git-pinned-diffs"))
            .unwrap_or_default();
        // A saved tab is a locator only. Activating it still goes through
        // repository discovery and the live Git trust checks.
        Self {
            kept: kept
                .into_iter()
                .filter(|tab| tab.root.is_absolute() || hedit_core::backend::is_remote(&tab.root))
                .take(128)
                .collect(),
            pinned: pinned
                .into_iter()
                .filter(|tab| tab.root.is_absolute() || hedit_core::backend::is_remote(&tab.root))
                .take(128)
                .collect(),
            ..Self::default()
        }
    }

    pub(super) fn save(&self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(
            storage,
            "git-open-diffs",
            &self.kept.iter().take(128).collect::<Vec<_>>(),
        );
        eframe::set_value(
            storage,
            "git-pinned-diffs",
            &self.pinned.iter().take(128).collect::<Vec<_>>(),
        );
    }

    pub(super) fn clear_active(&mut self) {
        self.active = None;
    }

    pub(super) fn is_empty(&self) -> bool {
        self.preview.is_none() && self.kept.is_empty() && self.pinned.is_empty()
    }

    pub(super) fn retain(&mut self, keep: impl Fn(&Path) -> bool) {
        self.pinned.retain(|tab| keep(&tab.root));
        self.kept.retain(|tab| keep(&tab.root));
        if self.preview.as_ref().is_some_and(|tab| !keep(&tab.root)) {
            self.preview = None;
        }
        if self.active.as_ref().is_some_and(|tab| !keep(&tab.root)) {
            self.active = None;
        }
    }

    pub(super) fn keeps_comparison(&self, root: &Path, selection: &Selection) -> bool {
        self.pinned
            .iter()
            .chain(&self.kept)
            .any(|tab| tab.root == root && tab.selection == *selection)
    }

    pub(super) fn follow_preview(&mut self, selection: Option<&Selection>) {
        if let Some(tab) = self
            .preview
            .as_mut()
            .filter(|tab| Some(&**tab) == self.active.as_ref())
        {
            let Some(selection) = selection else {
                self.preview = None;
                self.active = None;
                return;
            };
            tab.selection = selection.clone();
            if self.pinned.contains(tab) || self.kept.contains(tab) {
                self.active = self.preview.take();
            } else {
                self.active = self.preview.clone();
            }
        }
    }

    fn remove(&mut self, tab: &DiffTab) -> bool {
        if self.preview.as_ref() == Some(tab) {
            self.preview = None;
        }
        self.pinned.retain(|pinned| pinned != tab);
        self.kept.retain(|kept| kept != tab);
        if self.active.as_ref() != Some(tab) {
            return false;
        }
        self.active = None;
        true
    }
}

enum Action {
    Open(DiffTab),
    Keep(DiffTab),
    Pin(DiffTab),
    Unpin(DiffTab),
    Close(DiffTab),
    CloseOverview,
    OpenOverview,
    CloseCommitEditor,
}

impl HeditApp {
    pub(in crate::app) fn git_review_tabs_width(&self) -> f32 {
        if !self.source_control.review_tab {
            return 0.0;
        }
        let tabs = &self.source_control.diff_tabs;
        184.0
            * (tabs.pinned.len() + tabs.kept.len() + usize::from(tabs.preview.is_some())).max(1)
                as f32
    }

    pub(in crate::app) fn git_pinned_tabs_width(&self) -> f32 {
        184.0 * self.source_control.diff_tabs.pinned.len() as f32
    }

    pub(in crate::app) fn git_review_tabs(
        &mut self,
        ui: &mut egui::Ui,
        group: usize,
        pinned_only: bool,
    ) -> bool {
        let active_pinned = self.git_diff_pinned().unwrap_or(false);
        let reveal =
            active_pinned == pinned_only && std::mem::take(&mut self.source_control.reveal_review);
        let commit_editor =
            self.source_control.review_selected && self.git_review_shows_commit_editor();
        let state = &self.source_control;
        let tabs = &state.diff_tabs;
        let active = tabs
            .active
            .as_ref()
            .filter(|_| state.view == View::Changes && state.review_selected && !commit_editor);
        let overview = tabs.is_empty() || active.is_none() && state.review_selected;
        let mut action = None;
        if overview && !pinned_only {
            let selected = active.is_none() && self.source_control.review_selected;
            let label = if commit_editor {
                "Commit Message"
            } else {
                "Git review"
            };
            let tab = ui.selectable_label(selected, label);
            if reveal && selected {
                tab.scroll_to_me(Some(egui::Align::Max));
            }
            if tab.clicked() && !commit_editor {
                action = Some(Action::OpenOverview);
            }
            let label = if commit_editor {
                "Close commit message"
            } else {
                "Close Git review"
            };
            if controls::tab_close_button(ui, false, label).clicked() {
                action = Some(if commit_editor {
                    Action::CloseCommitEditor
                } else {
                    Action::CloseOverview
                });
            }
        }
        for (tab, pinned, preview) in tabs
            .pinned
            .iter()
            .map(|tab| (tab, true, false))
            .chain(tabs.kept.iter().map(|tab| (tab, false, false)))
            .chain(tabs.preview.iter().map(|tab| (tab, false, true)))
            .filter(|(_, pinned, _)| *pinned == pinned_only)
        {
            let selected = active == Some(tab);
            let can_open = !self.source_control.pending
                || self.source_control.root.as_ref() == Some(&tab.root);
            let label = tab.label();
            let id = (
                &tab.root,
                &tab.selection.path,
                &tab.selection.original,
                format!("{:?}", tab.selection.kind),
            );
            ui.push_id(id, |ui| {
                let text = RichText::new(&label);
                let text = if preview { text.italics() } else { text };
                let metrics = hedit::ui_style::Metrics::for_ui(ui);
                let response = ui
                    .add_enabled_ui(can_open, |ui| {
                        ui.add_sized(
                            [156.0, metrics.control],
                            egui::Button::selectable(selected, text).truncate(),
                        )
                    })
                    .inner;
                controls::focus_outline(ui, &response);
                if reveal && selected {
                    response.scroll_to_me(Some(egui::Align::Max));
                }
                let location = tab.root.join(&tab.selection.path);
                let hint = if preview {
                    format!("{}\nDouble-click to keep open", location.display())
                } else {
                    location.display().to_string()
                };
                let response = response.on_hover_text(hint);
                egui::Popup::context_menu(&response)
                    .style(ux::menu_style)
                    .show(|ui| {
                        if preview && ui.button("Keep Open").clicked() {
                            action = Some(Action::Keep(tab.clone()));
                            ui.close();
                        }
                        if !pinned && ui.button("Pin Diff").clicked() {
                            action = Some(Action::Pin(tab.clone()));
                            ui.close();
                        }
                        if pinned && ui.button("Unpin Diff").clicked() {
                            action = Some(Action::Unpin(tab.clone()));
                            ui.close();
                        }
                        if ui.button("Close Diff").clicked() {
                            action = Some(Action::Close(tab.clone()));
                            ui.close();
                        }
                    });
                if response.double_clicked() && preview {
                    action = Some(Action::Keep(tab.clone()));
                } else if response.clicked() {
                    action = Some(Action::Open(tab.clone()));
                }
                let close = controls::tab_close_button(ui, false, &format!("Close {label}"));
                if response.middle_clicked() || close.clicked() {
                    action = Some(Action::Close(tab.clone()));
                }
            });
        }
        if self.jobs.is_running() || self.closing {
            return false;
        }
        let ctx = ui.ctx();
        match action {
            Some(Action::Open(tab)) => {
                self.focus_group(group, false);
                self.activate_git_diff(ctx, tab)
            }
            Some(Action::Keep(tab)) => {
                self.focus_group(group, false);
                if self.activate_git_diff(ctx, tab) {
                    self.source_control.diff_tabs.keep_active();
                    true
                } else {
                    false
                }
            }
            Some(Action::Pin(tab)) => {
                self.focus_group(group, false);
                if self.activate_git_diff(ctx, tab) {
                    self.source_control.diff_tabs.pin_active();
                    true
                } else {
                    false
                }
            }
            Some(Action::Unpin(tab)) => {
                self.focus_group(group, false);
                if self.activate_git_diff(ctx, tab.clone()) {
                    self.source_control.diff_tabs.toggle_pin(&tab);
                    true
                } else {
                    false
                }
            }
            Some(Action::Close(tab)) => {
                if self.source_control.review_selected
                    && self.source_control.diff_tabs.active.as_ref() == Some(&tab)
                {
                    self.focus_group(group, false);
                }
                self.close_git_diff(ctx, &tab);
                true
            }
            Some(Action::CloseOverview) => {
                self.leave_git_review();
                true
            }
            Some(Action::CloseCommitEditor) => {
                self.close_git_commit_editor();
                true
            }
            Some(Action::OpenOverview) => {
                self.focus_group(group, false);
                self.source_control.diff_tabs.clear_active();
                self.activate_review();
                true
            }
            None => false,
        }
    }

    pub(in crate::app) fn git_diff_pinned(&self) -> Option<bool> {
        let state = &self.source_control;
        if state.open && state.view == View::Changes && !self.git_commit_editor_visible() {
            return state
                .diff_tabs
                .active
                .as_ref()
                .map(|tab| state.diff_tabs.pinned.contains(tab));
        }
        None
    }

    pub(in crate::app) fn toggle_git_diff_pin(&mut self) -> bool {
        if self.git_diff_pinned().is_none() {
            return false;
        }
        let tabs = &mut self.source_control.diff_tabs;
        if let Some(tab) = tabs.active.clone() {
            tabs.toggle_pin(&tab);
        }
        true
    }

    fn activate_git_diff(&mut self, ctx: &egui::Context, tab: DiffTab) -> bool {
        let state = &mut self.source_control;
        if state.root.as_ref() != Some(&tab.root) {
            if state.pending || !state.repos.contains(&tab.root) {
                return false;
            }
            state.set_root(Some(tab.root));
        }
        state.view = View::Changes;
        state.select(ctx, tab.selection);
        self.activate_review();
        true
    }

    pub(in crate::app) fn close_git_review(&mut self, ctx: &egui::Context) {
        if self.git_commit_editor_visible() {
            self.close_git_commit_editor();
            return;
        }
        let state = &self.source_control;
        if let Some(tab) = state
            .diff_tabs
            .active
            .clone()
            .filter(|_| state.view == View::Changes)
        {
            self.close_git_diff(ctx, &tab);
        } else {
            self.leave_git_review();
        }
    }

    pub(in crate::app) fn close_unpinned_git_diffs(&mut self, keep_current: bool) {
        let state = &mut self.source_control;
        if state.review_group != Some(self.panes.focused_id()) {
            return;
        }
        let keep = (keep_current && state.review_selected)
            .then(|| state.diff_tabs.active.clone())
            .flatten();
        let tabs = &mut state.diff_tabs;
        tabs.kept.retain(|tab| keep.as_ref() == Some(tab));
        if tabs.preview.is_some() && tabs.preview.as_ref() != keep.as_ref() {
            tabs.preview = None;
        }
        if tabs
            .active
            .as_ref()
            .is_some_and(|tab| !tabs.pinned.contains(tab) && Some(tab) != keep.as_ref())
        {
            self.leave_git_review();
        } else if tabs.is_empty() && !state.review_selected {
            state.review_tab = false;
        }
    }

    fn close_git_diff(&mut self, ctx: &egui::Context, tab: &DiffTab) {
        let tabs = &mut self.source_control.diff_tabs;
        let closed_active = tabs.remove(tab);
        if closed_active && self.source_control.review_selected {
            let next = tabs
                .preview
                .as_ref()
                .or_else(|| tabs.kept.last())
                .or_else(|| tabs.pinned.last())
                .cloned();
            if next.is_none_or(|tab| !self.activate_git_diff(ctx, tab)) {
                self.leave_git_review();
            }
        } else if tabs.is_empty() && !self.source_control.review_selected {
            self.source_control.review_tab = false;
        }
    }

    fn leave_git_review(&mut self) {
        self.source_control.review_selected = false;
        self.source_control.diff_tabs.clear_active();
        self.source_control.review_tab = !self.source_control.diff_tabs.is_empty();
        self.leave_review();
        self.focus_editor = true;
    }
}
