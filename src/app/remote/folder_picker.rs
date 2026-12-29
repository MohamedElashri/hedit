//! Browse directories in the active SSH workspace with read-only requests.
use super::*;
use hedit::{folder::FolderListing, remote::Connection};
use hedit_core::backend;

#[derive(Default)]
pub(super) struct FolderPicker {
    path: String,
    folder: Option<Folder>,
    pending: Option<Pending>,
    selected: Option<usize>,
    focus: bool,
    error: Option<String>,
}

struct Folder {
    listing: FolderListing,
    location: String,
    parent: Option<PathBuf>,
    directories: Vec<usize>,
}

impl Folder {
    fn new(listing: FolderListing, location: String, parent: Option<PathBuf>) -> Self {
        let directories = listing
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.is_directory && !entry.is_symlink)
            .map(|(index, _)| index)
            .collect();
        Self {
            listing,
            location,
            parent,
            directories,
        }
    }
}

struct Pending {
    result: mpsc::Receiver<Result<Folder, String>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

enum Action {
    Navigate(PathBuf),
    BrowsePath,
    AddFolder,
    Close,
}

pub(super) enum Outcome {
    Browsing,
    Closed,
    Opened(FolderListing),
}

impl FolderPicker {
    pub(super) fn open(ctx: &egui::Context, remote: &Connection) -> Self {
        let mut picker = Self::default();
        picker.navigate(ctx, remote, remote.root());
        picker
    }

    fn navigate(&mut self, ctx: &egui::Context, remote: &Connection, path: PathBuf) {
        self.error = match Self::read(ctx, remote, path) {
            Ok(pending) => {
                self.pending = Some(pending);
                None
            }
            Err(error) => {
                self.focus = true;
                ctx.request_repaint();
                Some(error)
            }
        };
    }

    fn read(ctx: &egui::Context, remote: &Connection, path: PathBuf) -> Result<Pending, String> {
        let mut relative = remote.relative(&path)?;
        if relative.contains(&0) {
            return Err("Choose a directory within this SSH workspace.".into());
        }
        while relative.last() == Some(&b'/') {
            relative.pop();
        }
        let path = remote.uri(&relative);
        let parent = parent_path(&relative).map(|parent| remote.uri(parent));
        let location = if relative.is_empty() {
            remote.config.root.clone()
        } else {
            format!(
                "{}/{}",
                remote.config.root.trim_end_matches('/'),
                String::from_utf8_lossy(&relative)
            )
        };
        let (tx, result) = mpsc::channel();
        let ctx = ctx.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        thread::Builder::new()
            .name("ssh-folder-picker".into())
            .spawn(move || {
                if flag.load(Ordering::Relaxed) {
                    return;
                }
                let response = backend::route(backend::task::file::list(&path), &flag)
                    .unwrap_or_else(|| Err("Choose a directory within this SSH workspace.".into()))
                    .map(|listing| Folder::new(listing, location, parent));
                if tx.send(response).is_ok() {
                    ctx.request_repaint();
                }
            })
            .map_err(|error| format!("Cannot start the remote folder request. {error}"))?;
        Ok(Pending { result, cancel })
    }

    fn poll(&mut self) {
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("The remote folder request stopped. Try browsing again.".into())
            }
        };
        self.pending = None;
        self.focus = true;
        match result {
            Ok(folder) => {
                self.folder = Some(folder);
                self.path.clear();
                self.selected = None;
                self.error = None;
            }
            Err(error) => self.error = Some(format!("Cannot browse this remote folder. {error}")),
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        remote: &Connection,
        theme: &Theme,
    ) -> Outcome {
        self.poll();
        match self.controls(ctx, theme) {
            Some(Action::Navigate(path)) => self.navigate(ctx, remote, path),
            Some(Action::BrowsePath) => {
                let path = if self.path.trim_end_matches('/')
                    == remote.config.root.trim_end_matches('/')
                {
                    Ok(remote.root())
                } else {
                    remote.path(&self.path)
                };
                match path {
                    Ok(path) => self.navigate(ctx, remote, path),
                    Err(error) => {
                        self.error = Some(error);
                        self.focus = true;
                        ctx.request_repaint();
                    }
                }
            }
            Some(Action::AddFolder) => {
                if let Some(folder) = self.folder.take() {
                    return Outcome::Opened(folder.listing);
                }
            }
            Some(Action::Close) => return Outcome::Closed,
            None => (),
        }
        Outcome::Browsing
    }

    fn controls(&mut self, ctx: &egui::Context, theme: &Theme) -> Option<Action> {
        let ready = self.pending.is_none();
        let input_id = egui::Id::unique("ssh-folder-picker-path");
        let focused = ctx.memory(|memory| memory.has_focus(input_id));
        let take = |key| {
            ready && focused && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key))
        };
        let down = take(Key::ArrowDown);
        let up = take(Key::ArrowUp);
        let enter = take(Key::Enter);
        let shown = egui::Modal::new(egui::Id::unique("ssh-folder-picker")).show(ctx, |ui| {
            ui.set_width((ctx.viewport_rect().width() - 40.0).clamp(0.0, 500.0));
            controls::dialog_heading(ui, "Open remote folder");
            let mut action = None;
            if let Some(folder) = &self.folder {
                ui.horizontal(|ui| {
                    if let Some(parent) = &folder.parent {
                        if controls::secondary_button(ui, "Up", ready).clicked() {
                            action = Some(Action::Navigate(parent.clone()));
                        }
                    }
                    ui.add(egui::Label::new(&folder.location).truncate())
                        .on_hover_text(&folder.location);
                });
            }
            ui.horizontal(|ui| {
                let width = path_width(ui);
                let input = ui
                    .add_enabled_ui(ready, |ui| {
                        crate::app::bidi_view::field(ui, &mut self.path, |edit| {
                            edit.id(input_id)
                                .hint_text("Path relative to the SSH workspace")
                                .desired_width(width)
                        })
                    })
                    .inner;
                if self.focus && ready {
                    if !input.has_focus() {
                        input.request_focus();
                        ctx.request_repaint();
                    }
                    self.focus = ui.is_sizing_pass();
                }
                if input.changed() {
                    self.selected = None;
                    self.error = None;
                }
                if controls::secondary_button(ui, "Browse", ready && !self.path.is_empty())
                    .clicked()
                {
                    action = Some(Action::BrowsePath);
                }
            });
            if !ready {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading remote folder…");
                });
            }
            if let Some(folder) = &self.folder {
                let count = folder.directories.len();
                if count == 0 && ready {
                    ui.label("No subfolders.");
                } else if count > 0 {
                    if down {
                        self.selected = Some(self.selected.map_or(0, |i| (i + 1).min(count - 1)));
                    } else if up {
                        self.selected = self.selected.and_then(|i| i.checked_sub(1));
                    }
                    let (height, list_height) = directory_rows(ui);
                    let mut scroll = egui::ScrollArea::vertical().max_height(list_height);
                    if up || down {
                        let stride = height + ui.spacing().item_spacing.y;
                        scroll =
                            scroll.vertical_scroll_offset(self.selected.map_or(0.0, |index| {
                                (index as f32 * stride - 2.0 * stride).max(0.0)
                            }));
                    }
                    scroll.show_rows(ui, height, count, |ui, rows| {
                        for row in rows {
                            let entry = &folder.listing.entries[folder.directories[row]];
                            let response = ui.add_enabled(
                                ready,
                                egui::Button::new(hedit::bidi::display(&entry.name))
                                    .selected(self.selected == Some(row))
                                    .min_size(egui::vec2(ui.available_width(), height))
                                    .truncate(),
                            );
                            controls::focus_outline(ui, &response);
                            if response.clicked() {
                                action = Some(Action::Navigate(PathBuf::from(&entry.path)));
                            }
                        }
                    });
                    if enter {
                        if let Some(row) = self.selected {
                            let entry = &folder.listing.entries[folder.directories[row]];
                            action = Some(Action::Navigate(PathBuf::from(&entry.path)));
                        }
                    }
                }
                if folder.listing.truncated || folder.listing.unsupported_names {
                    ui.weak("Some entries could not be listed.");
                }
            }
            let can_add =
                ready && self.folder.is_some() && self.path.is_empty() && self.error.is_none();
            if enter && action.is_none() {
                if !self.path.is_empty() {
                    action = Some(Action::BrowsePath);
                } else if can_add {
                    action = Some(Action::AddFolder);
                }
            }
            if let Some(error) = &self.error {
                ui.label(error);
            }
            ui.horizontal_wrapped(|ui| {
                if controls::primary_button(ui, theme, "Add Folder", can_add).clicked() {
                    action = Some(Action::AddFolder);
                }
                if controls::cancel_button(ui).clicked() {
                    action = Some(Action::Close);
                }
            });
            action
        });
        if shown.should_close() {
            Some(Action::Close)
        } else {
            shown.inner
        }
    }
}

fn parent_path(relative: &[u8]) -> Option<&[u8]> {
    (!relative.is_empty()).then(|| {
        let end = relative.iter().rposition(|&byte| byte == b'/').unwrap_or(0);
        &relative[..end]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hedit::folder::FolderEntry;

    fn root_listing() -> Folder {
        let prefix = "hedit-ssh:test/";
        let entries = [
            ("notes.txt", false, false),
            ("alias", true, true),
            ("project", true, false),
        ]
        .map(|(name, is_directory, is_symlink)| FolderEntry {
            name: name.into(),
            path: format!("{prefix}{name}"),
            is_directory,
            is_symlink,
        });
        Folder::new(
            FolderListing {
                name: "work".into(),
                path: prefix.into(),
                entries: entries.into(),
                truncated: false,
                unsupported_names: false,
            },
            "/home/editor/work".into(),
            None,
        )
    }

    fn frame(
        ctx: &egui::Context,
        picker: &mut FolderPicker,
        events: Vec<egui::Event>,
    ) -> Option<Action> {
        render(ctx, picker, events).1
    }

    fn render(
        ctx: &egui::Context,
        picker: &mut FolderPicker,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Option<Action>) {
        let mut result = None;
        let output = crate::app::tests::run_pass(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(720.0, 480.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                if let Some(action) = picker.controls(ctx, &Theme::default()) {
                    result = Some(action);
                }
            },
        );
        (output, result)
    }

    #[test]
    fn add_folder_requires_a_preview_for_the_current_input() {
        let ctx = egui::Context::default();
        let mut picker = FolderPicker {
            folder: Some(root_listing()),
            focus: true,
            ..Default::default()
        };
        let click_add = |picker: &mut FolderPicker| {
            render(&ctx, picker, vec![]);
            let (output, _) = render(&ctx, picker, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| crate::app::tests::text_rect(&shape.shape, "Add Folder"))
                .unwrap()
                .center();
            frame(
                &ctx,
                picker,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
            frame(
                &ctx,
                picker,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                }],
            )
        };
        picker.path = "project/src".into();
        assert!(click_add(&mut picker).is_none());

        // A failed directory-row request has no typed path to distinguish it
        // from the previous successful preview.
        picker.path.clear();
        let (reply, result) = mpsc::channel();
        reply.send(Err("Directory was removed".into())).unwrap();
        picker.pending = Some(Pending {
            result,
            cancel: Arc::default(),
        });
        picker.poll();
        assert!(click_add(&mut picker).is_none());

        let (reply, result) = mpsc::channel();
        reply.send(Ok(root_listing())).unwrap();
        picker.pending = Some(Pending {
            result,
            cancel: Arc::default(),
        });
        picker.poll();
        assert!(matches!(click_add(&mut picker), Some(Action::AddFolder)));
    }

    #[test]
    fn large_ssh_folder_rows_keep_browse_and_cancel_reachable() {
        use crate::app::tests::{run_pass, text_rect};
        let ctx = egui::Context::default();
        hedit::ui_style::apply(&ctx, 20.0, hedit::ui_style::Density::Comfortable);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(440.0, 360.0));
        let mut folder = root_listing();
        folder.location = "/long-directory".repeat(20);
        for i in 0..300 {
            folder.directories.push(folder.listing.entries.len());
            folder.listing.entries.push(FolderEntry {
                name: format!("folder-{i}"),
                path: format!("hedit-ssh:test/folder-{i}"),
                is_directory: true,
                is_symlink: false,
            });
        }
        let mut picker = FolderPicker {
            folder: Some(folder),
            focus: true,
            ..Default::default()
        };
        let mut draw = || {
            run_pass(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| assert!(picker.controls(ctx, &Theme::default()).is_none()),
            )
        };
        for _ in 0..3 {
            draw();
        }
        let out = draw();
        let bounds = |label| {
            out.shapes
                .iter()
                .find_map(|s| {
                    text_rect(&s.shape, label)
                        .filter(|r| screen.contains_rect(*r) && s.clip_rect.contains_rect(*r))
                })
                .unwrap_or_else(|| panic!("{label} is clipped"))
        };
        assert!(!bounds("Browse").intersects(bounds("project")));
        assert!(bounds("folder-0").center().y - bounds("project").center().y >= 35.0);
        assert!(!bounds("Add Folder").intersects(bounds("Cancel")));
    }

    #[test]
    fn folder_picker_keyboard_skips_files_and_symlinks() {
        let ctx = egui::Context::default();
        let mut picker = FolderPicker {
            folder: Some(root_listing()),
            focus: true,
            ..Default::default()
        };
        let key = |key| crate::app::tests::key(key, Modifiers::NONE);
        frame(&ctx, &mut picker, vec![]);
        frame(&ctx, &mut picker, vec![]);
        frame(&ctx, &mut picker, vec![key(Key::ArrowDown)]);
        assert!(matches!(
            frame(&ctx, &mut picker, vec![key(Key::Enter)]),
            Some(Action::Navigate(path)) if path == std::path::Path::new("hedit-ssh:test/project")
        ));
        frame(&ctx, &mut picker, vec![key(Key::ArrowUp)]);
        assert!(picker.selected.is_none());
        assert!(matches!(
            frame(&ctx, &mut picker, vec![key(Key::Enter)]),
            Some(Action::AddFolder)
        ));
        frame(
            &ctx,
            &mut picker,
            vec![egui::Event::Text("project/src".into())],
        );
        assert!(matches!(
            frame(&ctx, &mut picker, vec![key(Key::Enter)]),
            Some(Action::BrowsePath)
        ));
        assert_eq!(picker.path, "project/src");
    }

    #[test]
    fn closing_a_pending_folder_request_cancels_it() {
        let ctx = egui::Context::default();
        let (tx, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut picker = FolderPicker {
            pending: Some(Pending {
                result,
                cancel: cancel.clone(),
            }),
            ..Default::default()
        };
        picker.poll();
        assert!(picker.pending.is_some());
        frame(&ctx, &mut picker, vec![]);
        assert!(matches!(
            frame(
                &ctx,
                &mut picker,
                vec![crate::app::tests::key(Key::Escape, Modifiers::NONE)]
            ),
            Some(Action::Close)
        ));
        drop(picker);
        assert!(cancel.load(Ordering::Relaxed));
        assert!(tx.send(Ok(root_listing())).is_err());
    }

    #[test]
    fn parent_browsing_stops_at_the_authorized_root() {
        assert_eq!(parent_path(b"project/src"), Some(b"project".as_slice()));
        assert_eq!(parent_path(b"project"), Some(b"".as_slice()));
        assert_eq!(parent_path(b""), None);
    }
}
