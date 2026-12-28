use super::*;

const FILES_PER_PAGE: usize = 12;
const PATCH_BYTES: usize = 160 * 1024;

type Patch = Result<(String, bool), String>;

pub(super) struct Page {
    oid: String,
    index: usize,
    patches: Vec<(PathBuf, Patch)>,
}

impl Page {
    pub(super) fn read(
        git: &Git,
        root: &Path,
        oid: &str,
        files: &[FileStatus],
        index: usize,
    ) -> Self {
        let patches = files
            .iter()
            .skip(index.saturating_mul(FILES_PER_PAGE))
            .take(FILES_PER_PAGE)
            .map(|file| {
                let selection = file.selection(DiffKind::Commit(oid.to_owned()));
                let patch = git.diff(root, &selection).map(|mut diff| {
                    let shortened = diff.patch.len() > PATCH_BYTES;
                    diff.patch
                        .truncate(diff.patch.floor_char_boundary(PATCH_BYTES));
                    (diff.patch, shortened)
                });
                (file.path.clone(), patch)
            })
            .collect();
        Self {
            oid: oid.to_owned(),
            index,
            patches,
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    showing: Option<(String, usize)>,
    page: Option<Page>,
}

impl State {
    pub(super) fn request(&self, oid: Option<&str>) -> Option<usize> {
        let (commit, index) = self.showing.as_ref()?;
        (oid == Some(commit.as_str())
            && self
                .page
                .as_ref()
                .is_none_or(|page| page.oid != *commit || page.index != *index))
        .then_some(*index)
    }

    pub(super) fn receive(&mut self, page: Page) {
        if self
            .showing
            .as_ref()
            .is_some_and(|(oid, index)| *oid == page.oid && *index == page.index)
        {
            self.page = Some(page);
        }
    }
}

impl HeditApp {
    pub(super) fn git_commit_patches(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        oid: &str,
    ) -> bool {
        let state = &mut self.source_control;
        let current = state
            .commit_patches
            .showing
            .as_ref()
            .filter(|(commit, _)| commit == oid)
            .map(|(_, index)| *index);
        let Some(index) = current else {
            if controls::compact_button_enabled(
                ui,
                "View all changed files",
                !state.pending && !state.files.is_empty(),
            )
            .clicked()
            {
                state.commit_patches.showing = Some((oid.to_owned(), 0));
                state.request(ctx, None);
            }
            return false;
        };
        let pages = state.files.len().div_ceil(FILES_PER_PAGE);
        let mut next = None;
        ui.horizontal_wrapped(|ui| {
            if controls::compact_button(ui, "Back to file list").clicked() {
                state.commit_patches.showing = None;
            }
            if pages > 1 {
                if controls::compact_button_enabled(ui, "Previous", index > 0 && !state.pending)
                    .clicked()
                {
                    next = Some(index - 1);
                }
                if controls::compact_button_enabled(ui, "Next", index + 1 < pages && !state.pending)
                    .clicked()
                {
                    next = Some(index + 1);
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Page {} of {pages}", index + 1)).weak(),
                    )
                    .extend(),
                );
            }
        });
        if let Some(next) = next {
            state.commit_patches.showing = Some((oid.to_owned(), next));
            state.request(ctx, None);
        }
        if state.commit_patches.showing.is_none() {
            return false;
        }
        let Some(page) = state
            .commit_patches
            .page
            .as_ref()
            .filter(|page| page.oid == oid && page.index == next.unwrap_or(index))
        else {
            ui.label(if state.pending {
                "Loading commit diffs..."
            } else {
                "Commit diffs unavailable."
            });
            return true;
        };
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt(("all-commit-diffs", oid, index))
            .show(ui, |ui| {
                for (file_index, (path, patch)) in page.patches.iter().enumerate() {
                    let label = path.display().to_string();
                    let header = egui::CollapsingHeader::new(label.as_str())
                        .id_salt(path)
                        .default_open(file_index == 0)
                        .wrap_mode(egui::TextWrapMode::Truncate)
                        .show(ui, |ui| {
                            if controls::compact_button(ui, "Open full diff").clicked() {
                                open = Some(path.clone());
                            }
                            match patch {
                                Ok((patch, shortened)) => {
                                    if *shortened {
                                        ui.weak("Preview shortened. Open the full diff for more.");
                                    }
                                    egui::ScrollArea::both()
                                        .id_salt(path)
                                        .max_height(280.0)
                                        .show(ui, |ui| {
                                            ui.add(
                                                egui::Label::new(RichText::new(patch).monospace())
                                                    .selectable(true)
                                                    .wrap_mode(egui::TextWrapMode::Extend),
                                            );
                                        });
                                }
                                Err(error) => {
                                    ui.add(egui::Label::new(error).wrap());
                                }
                            }
                        });
                    controls::focus_outline(ui, &header.header_response);
                    header.header_response.on_hover_text(label);
                }
            });
        if let Some(file) = open.and_then(|path| state.files.iter().find(|file| file.path == path))
        {
            let selection = file.selection(DiffKind::Commit(oid.to_owned()));
            state.commit_patches.showing = None;
            state.select(ctx, selection);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_commit_patch_review_truncates_file_paths() {
        let directory = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let oid = "a".repeat(40);
        let path: PathBuf = format!("{}long-file-name.rs", "directory/".repeat(20)).into();
        let title = path.display().to_string();
        app.source_control.commit_patches = State {
            showing: Some((oid.clone(), 0)),
            page: Some(Page {
                oid: oid.clone(),
                index: 0,
                patches: vec![(path, Ok(("diff fixture".into(), false)))],
            }),
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(180.0, 340.0));
        let output = crate::app::tests::run_pass(
            &ctx,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                ctx.root_ui(|ui| assert!(app.git_commit_patches(ui, ctx, &oid)));
            },
        );
        assert!(output.shapes.iter().any(|shape| matches!(
            &shape.shape,
            egui::Shape::Text(text) if text.galley.job.text == title && text.galley.elided
        )));
    }
}
