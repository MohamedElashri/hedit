//! Native Markdown reading and a live source/preview split.
use super::markdown_media::{Figure, Kind, Media};
use super::*;
use egui_commonmark::pulldown_cmark::{self, Event, Tag};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer, PreparedMarkdown};
use hedit::session::MarkdownView;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicUsize;

mod images;
pub(super) use images::decode_with as decode_image_with;
use images::Images;

// Rendering is deliberately bounded; large and paged files remain editable.
const PREVIEW_LIMIT: usize = hedit::document::SMALL_LIMIT as usize;
const IMAGE_SCHEME: &str = "hedit-markdown://";
const IMAGE_OUTSIDE_DOCUMENT: &str = "Markdown images must be inside the document's folder.";

// Uploaded textures are bounded by the same pixels as their retained rasters.
const RETAINED_PIXELS: usize = 16 * 1024 * 1024;
pub(super) const PIXEL_LIMIT: &str = "The Markdown preview has reached its image memory limit.";

#[derive(Default)]
pub(super) struct PixelBudget(AtomicUsize);

#[derive(Clone, Copy, Debug)]
pub(super) struct PixelLimit(usize);

#[derive(Clone)]
pub(super) enum PreviewImageError {
    Render(String),
    Capacity(PixelLimit),
}

impl PreviewImageError {
    pub(super) fn message(&self) -> &str {
        match self {
            Self::Render(error) => error,
            Self::Capacity(_) => PIXEL_LIMIT,
        }
    }

    pub(super) fn can_retry(&self, budget: &PixelBudget) -> bool {
        matches!(self, Self::Capacity(limit) if budget.can_retry(*limit))
    }
}

pub(super) struct PixelReservation {
    budget: Arc<PixelBudget>,
    pixels: usize,
}

impl PixelBudget {
    pub(super) fn reserve(self: &Arc<Self>, pixels: usize) -> Result<PixelReservation, PixelLimit> {
        self.0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(pixels)
                    .filter(|total| *total <= RETAINED_PIXELS)
            })
            .map_err(|_| PixelLimit(pixels))?;
        Ok(PixelReservation {
            budget: self.clone(),
            pixels,
        })
    }

    fn can_retry(&self, limit: PixelLimit) -> bool {
        limit.0 <= RETAINED_PIXELS - self.0.load(Ordering::Relaxed)
    }
}

impl Drop for PixelReservation {
    fn drop(&mut self) {
        self.budget.0.fetch_sub(self.pixels, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct PreviewViewport {
    prepared: std::sync::Weak<Prepared>,
    atlas: std::sync::Weak<()>,
    layout: egui_commonmark::ViewportLayout,
}

pub(super) struct Markdown {
    cache: Option<CommonMarkCache>,
    images: Arc<Images>,
    installed: bool,
    links: HashMap<u64, Links>,
    viewports: [PreviewViewport; panes::MAX_GROUPS],
    anchor: Option<(u64, String)>,
    pending_link: Option<(PathBuf, String)>,
    pub(super) link_review: Option<LinkReview>,
    pub(super) media: Arc<Media>,
    pub(super) pixels: Arc<PixelBudget>,
    pub(super) scroll: markdown_scroll::Sync,
}

impl Default for Markdown {
    fn default() -> Self {
        let pixels = Arc::new(PixelBudget::default());
        Self {
            cache: None,
            images: Arc::new(Images::with_budget(pixels.clone())),
            installed: false,
            links: HashMap::new(),
            viewports: Default::default(),
            anchor: None,
            pending_link: None,
            link_review: None,
            media: Arc::new(Media::with_budget(pixels.clone())),
            pixels,
            scroll: markdown_scroll::Sync::default(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct LinkOrigin {
    view: u64,
    revision: u64,
    path: Option<String>,
    pane: u64,
    view_mode: MarkdownView,
}

pub(super) struct LinkReview {
    origin: LinkOrigin,
    pub(super) file: FileLink,
    fragment: String,
    outside: bool,
}

pub(super) struct FileLink {
    pub(super) path: PathBuf,
    file: std::fs::File,
}

impl FileLink {
    pub(super) fn verified_open(&self) -> Result<std::fs::File, String> {
        let current = open_link_file(&self.path).map_err(|error| error.to_string())?;
        let identity = |file: &std::fs::File| {
            hedit_broker::workspace::local_file_identity(file).map_err(|error| error.to_string())
        };
        if identity(&current)? != identity(&self.file)? {
            return Err("The Markdown link target changed. Review the link again.".into());
        }
        Ok(current)
    }
}

struct Links {
    revision: u64,
    path: Option<String>,
    prepared: Option<Arc<Prepared>>,
    hooks: HashMap<String, bool>,
    job: Option<PrepareJob>,
    error: Option<String>,
}

struct PrepareJob {
    revision: u64,
    path: Option<String>,
    receiver: Receiver<Result<Prepared, String>>,
}

pub(super) struct Prepared {
    pub(super) targets: Vec<String>,
    pub(super) parsed: PreparedMarkdown,
    pub(super) headings: HashMap<String, usize>,
    pub(super) heading_bytes: Vec<usize>,
    pub(super) topics: Vec<(String, u8)>,
    figures: Vec<Figure>,
    image_targets: HashSet<String>,
    blocks: HashMap<usize, usize>,
    source_len: usize,
}

/// Keep one parsed event stream for the lifetime of a document revision.
/// Source offsets identify real blocks; rendering never inserts marker HTML,
/// blank paragraphs, or synthetic line breaks into the document.
pub(super) fn prepare(text: &str) -> Prepared {
    let parsed = PreparedMarkdown::new(text, true);
    let mut targets = vec![];
    let mut headings = HashMap::new();
    let mut heading_bytes = vec![];
    let mut topics = vec![];
    let mut counts = HashMap::<String, usize>::new();
    let mut heading = None;
    let mut figure: Option<Figure> = None;
    let mut figures = vec![];
    let mut image_targets = HashSet::new();
    let mut blocks = HashMap::new();
    let (mut counted_byte, mut counted_chars) = (0, 0);
    for (event, span) in parsed.events() {
        if matches!(event, Event::Start(_) | Event::Rule) {
            counted_chars += text[counted_byte..span.start].chars().count();
            counted_byte = span.start;
            blocks.insert(span.start, counted_chars);
        }
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                heading_bytes.push(span.start);
                heading = Some((String::new(), *level as u8));
            }
            Event::Start(Tag::Link { dest_url, .. }) => targets.push(dest_url.to_string()),
            Event::Start(Tag::Image { dest_url, .. }) => {
                image_targets.insert(dest_url.to_string());
            }
            Event::Start(Tag::CodeBlock(pulldown_cmark::CodeBlockKind::Fenced(info))) => {
                figure = figure_kind(info).map(|kind| Figure {
                    kind,
                    source: String::new(),
                });
            }
            Event::Text(value) if figure.is_some() => {
                figure.as_mut().unwrap().source.push_str(value);
            }
            Event::InlineMath(value) | Event::DisplayMath(value) => {
                figures.push(Figure {
                    kind: if matches!(event, Event::InlineMath(_)) {
                        Kind::InlineMath
                    } else {
                        Kind::DisplayMath
                    },
                    source: value.to_string(),
                });
                if let Some((label, _)) = &mut heading {
                    label.push_str(value);
                }
            }
            Event::Text(value) | Event::Code(value) if heading.is_some() => {
                heading.as_mut().unwrap().0.push_str(value);
            }
            Event::SoftBreak | Event::HardBreak if heading.is_some() => {
                heading.as_mut().unwrap().0.push(' ');
            }
            Event::End(pulldown_cmark::TagEnd::Heading(_)) => {
                if let Some((label, level)) = heading.take() {
                    let slug: String = label
                        .to_lowercase()
                        .chars()
                        .filter(|c| {
                            c.is_alphanumeric() || c.is_whitespace() || matches!(c, '-' | '_')
                        })
                        .map(|c| if c.is_whitespace() { '-' } else { c })
                        .collect();
                    let count = counts.entry(slug.clone()).or_default();
                    let mut unique = if *count == 0 {
                        slug.clone()
                    } else {
                        format!("{slug}-{count}")
                    };
                    while headings.contains_key(&unique) {
                        *count += 1;
                        unique = format!("{slug}-{count}");
                    }
                    *count += 1;
                    headings.insert(unique, topics.len());
                    topics.push((label, level));
                }
            }
            Event::End(pulldown_cmark::TagEnd::CodeBlock) => {
                if let Some(value) = figure.take() {
                    figures.push(value);
                }
            }
            _ => {}
        }
    }
    Prepared {
        parsed,
        targets,
        headings,
        heading_bytes,
        topics,
        figures,
        image_targets,
        blocks,
        source_len: counted_chars + text[counted_byte..].chars().count(),
    }
}

fn figure_kind(info: &str) -> Option<Kind> {
    match info
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "mermaid" => Some(Kind::Mermaid),
        "math" => Some(Kind::DisplayMath),
        _ => None,
    }
}

fn prepare_checked(text: &str) -> Result<Prepared, String> {
    std::panic::catch_unwind(|| prepare(text))
        .map_err(|_| "The Markdown preview could not be prepared.".into())
}

impl Markdown {
    pub(super) fn retain_documents(&mut self, open: &[Buffer]) {
        self.scroll.retain(open);
        let closed: Vec<_> = self
            .links
            .keys()
            .filter(|id| !open.iter().any(|b| b.view.id == **id))
            .copied()
            .collect();
        self.images
            .retain(|id| open.iter().any(|b| b.view.id == id));
        for id in closed {
            self.links.remove(&id);
            self.media.forget(id);
        }
        if self
            .anchor
            .as_ref()
            .is_some_and(|(id, _)| !open.iter().any(|b| b.view.id == *id))
        {
            self.anchor = None;
        }
    }
}

fn decode_local_target(target: &str) -> Result<std::borrow::Cow<'_, str>, String> {
    let decoded = percent_encoding::percent_decode_str(target)
        .decode_utf8()
        .map_err(|e| e.to_string())?;
    if decoded.chars().any(char::is_control) {
        return Err("File link contains a control character.".into());
    }
    Ok(decoded)
}

fn local_path(root: &std::path::Path, target: &str) -> Result<PathBuf, String> {
    let path = root.join(target);
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        // Opening a UNC path can authenticate to an image author's SMB server.
        // Check before any filesystem access, including metadata/canonicalize.
        // Device namespaces are not image files either. Keep ordinary drive
        // paths, including extended-length local paths, available.
        if matches!(path.components().next(), Some(Component::Prefix(prefix))
            if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return Err("Network shares and device paths are not opened from Markdown.".into());
        }
    }
    Ok(path)
}

fn local_image_path(root: &std::path::Path, target: &str) -> Result<PathBuf, String> {
    use std::path::Component;

    let target = decode_local_target(target)?;
    #[cfg(windows)]
    if std::path::Path::new(target.as_ref())
        .components()
        .any(|part| part == Component::ParentDir)
    {
        return Err(IMAGE_OUTSIDE_DOCUMENT.into());
    }
    let path = local_path(root, &target)?;
    let (path_to_open, relative) = match path.strip_prefix(root) {
        Ok(relative) => (relative, relative),
        #[cfg(target_os = "macos")]
        Err(_) => (
            path.as_path(),
            macos_image_alias(root, &path)
                .ok_or(IMAGE_OUTSIDE_DOCUMENT)?
                .1,
        ),
        #[cfg(windows)]
        Err(_) if std::path::Path::new(target.as_ref()).is_absolute() => (
            path.as_path(),
            windows_image_alias(root, &path)
                .ok_or(IMAGE_OUTSIDE_DOCUMENT)?
                .1,
        ),
        #[cfg(not(target_os = "macos"))]
        Err(_) => return Err(IMAGE_OUTSIDE_DOCUMENT.into()),
    };
    if relative.as_os_str().is_empty()
        || relative.components().any(|part| {
            matches!(
                part,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )
        })
    {
        return Err(IMAGE_OUTSIDE_DOCUMENT.into());
    }
    Ok(path_to_open.to_path_buf())
}

#[cfg(target_os = "macos")]
fn macos_image_alias<'a>(
    root: &std::path::Path,
    path: &'a std::path::Path,
) -> Option<(PathBuf, &'a std::path::Path)> {
    let private = root.strip_prefix("/private").ok()?;
    if !private.starts_with("tmp") && !private.starts_with("var") {
        return None;
    }
    let alias = std::path::Path::new("/").join(private);
    let relative = path.strip_prefix(&alias).ok()?;
    Some((alias, relative))
}

#[cfg(windows)]
fn windows_image_alias<'a>(
    root: &std::path::Path,
    path: &'a std::path::Path,
) -> Option<(&'a std::path::Path, &'a std::path::Path)> {
    use std::path::{Component, Prefix};

    let mut root = root.components();
    let mut relative = path.components();
    let (Some(Component::Prefix(root_prefix)), Some(Component::Prefix(path_prefix))) =
        (root.next(), relative.next())
    else {
        return None;
    };
    match (root_prefix.kind(), path_prefix.kind()) {
        (
            Prefix::Disk(drive) | Prefix::VerbatimDisk(drive),
            Prefix::Disk(other) | Prefix::VerbatimDisk(other),
        ) if drive == other => {}
        _ => return None,
    }
    if root.next() != Some(Component::RootDir)
        || relative.next() != Some(Component::RootDir)
        || !relative
            .clone()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    // A drive, casing or short-name alias has the same directory depth.
    // Split off the folder so the worker can verify only that directory.
    for _ in root {
        relative.next()?;
    }
    let mut directory = path.components();
    for _ in relative.clone() {
        directory.next_back()?;
    }
    Some((directory.as_path(), relative.as_path()))
}

#[cfg(windows)]
use hedit_core::file_io::open_local_regular as open_link_file;
#[cfg(not(windows))]
use hedit_core::file_io::open_regular_nofollow as open_link_file;

fn resolve_file_link(root: &std::path::Path, path: PathBuf) -> std::io::Result<(FileLink, bool)> {
    #[cfg(windows)]
    let (path, file) = {
        let file = open_link_file(&path)?;
        (hedit_core::file_io::local_path_from_handle(&file)?, file)
    };
    #[cfg(not(windows))]
    let (path, file) = {
        let path = path.canonicalize()?;
        let file = open_link_file(&path)?;
        (path, file)
    };
    hedit_broker::workspace::local_file_identity(&file)?;
    let outside = !path.starts_with(root);
    Ok((FileLink { path, file }, outside))
}

pub(super) fn web_link(target: &str) -> bool {
    !target.chars().any(char::is_control)
        && ["https://", "http://", "mailto:"]
            .iter()
            .any(|prefix| target.starts_with(prefix))
}

fn document_root(path: Option<&str>) -> PathBuf {
    path.and_then(|path| {
        std::path::Path::new(path)
            .parent()
            .map(std::path::Path::to_path_buf)
    })
    .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
}

impl HeditApp {
    pub(super) fn reveal_markdown_source(&mut self, ctx: &egui::Context) {
        if self.markdown_preview_only() {
            self.set_markdown_view(ctx, MarkdownView::Split);
        }
    }

    pub(super) fn refresh_markdown(&mut self, ctx: &egui::Context) {
        let id = self.active().view.id;
        self.markdown.images.forget_document(id);
        self.markdown.media.forget(id);
        if let Some(links) = self.markdown.links.get_mut(&id) {
            links.error = None;
        }
        ctx.request_repaint();
    }

    pub(super) fn finish_markdown_link(&mut self, ctx: &egui::Context, opened: bool) {
        let Some((path, fragment)) = self.markdown.pending_link.take() else {
            return;
        };
        if opened
            && !self.closing
            && self.markdown_available()
            && self
                .active()
                .page
                .info
                .path
                .as_deref()
                .map(std::path::Path::new)
                == Some(path.as_path())
        {
            self.set_markdown_view(ctx, MarkdownView::Preview);
            self.markdown.anchor = Some((self.active().view.id, fragment));
            ctx.request_repaint();
        }
    }
    pub(super) fn markdown_preview_only(&self) -> bool {
        self.markdown_available() && self.active().view.markdown_view == MarkdownView::Preview
    }
    pub(super) fn markdown_available(&self) -> bool {
        self.markdown_available_for(self.workspace.active)
    }
    pub(super) fn markdown_available_for(&self, index: usize) -> bool {
        if self.workspace.remote.is_some() {
            return false;
        }
        let b = &self.workspace.open[index];
        b.language() == syntax::Language::Markdown
            && !b.page.info.paged
            && b.page.text.len() <= PREVIEW_LIMIT
    }

    pub(super) fn set_markdown_view(&mut self, ctx: &egui::Context, view: MarkdownView) {
        if self.workspace.remote.is_some() && view != MarkdownView::Source {
            self.error = Some("Markdown preview is unavailable in SSH workspaces.".into());
            return;
        }
        if self.active().view.markdown_view != view && view != MarkdownView::Source {
            self.refresh_markdown(ctx);
        }
        let b = &mut self.workspace.open[self.workspace.active];
        if b.view.markdown_view == view {
            return;
        }
        self.markdown.scroll.reset(b.view.id);
        b.view.markdown_view = view;
        // A hidden TextEdit must not keep handling typing or clipboard events.
        if view == MarkdownView::Preview {
            let base = egui::Id::unique(("editor", b.page.info.id, b.page.start));
            ctx.memory_mut(|memory| {
                memory.surrender_focus(base);
                for pane in 1..panes::MAX_GROUPS {
                    memory.surrender_focus(base.with(("pane", pane)));
                }
            });
        }
        self.focus_editor = view != MarkdownView::Preview;
        self.changed();
    }

    pub(super) fn markdown_pane(&mut self, ui: &mut egui::Ui, pane: usize, index: usize) {
        let buffer = &self.workspace.open[index];
        if self.workspace.remote.is_some() || buffer.language() != syntax::Language::Markdown {
            self.editor_source_for(ui, pane, index);
            return;
        }
        let focused = pane == self.panes.focused;
        let available = self.markdown_available_for(index);
        let mode = buffer.view.markdown_view;
        let id = buffer.view.id;
        let enabled = |action| {
            if focused {
                self.command_enabled(action)
            } else {
                !self.closing
                    && !self.jobs.is_running()
                    && match action {
                        Command::MarkdownSource => true,
                        Command::MarkdownRefresh => available && mode != MarkdownView::Source,
                        _ => available,
                    }
            }
        };
        let mut command = None;
        let contents = self
            .markdown
            .links
            .get(&id)
            .and_then(|links| links.prepared.clone());
        let mut jump = None;
        ui.horizontal_wrapped(|ui| {
            for (label, view, action) in [
                ("Source", MarkdownView::Source, Command::MarkdownSource),
                ("Split", MarkdownView::Split, Command::MarkdownSplit),
                ("Preview", MarkdownView::Preview, Command::MarkdownPreview),
            ] {
                if ui
                    .add_enabled(
                        enabled(action),
                        egui::Button::selectable(mode == view, label),
                    )
                    .clicked()
                {
                    command = Some(action);
                }
            }
            if available && mode != MarkdownView::Source {
                ui.add_enabled_ui(
                    contents.as_ref().is_some_and(|p| !p.topics.is_empty()),
                    |ui| {
                        ui.menu_button("Contents", |ui| {
                            if ui.button("Top of document").clicked() {
                                jump = Some(String::new());
                                ui.close();
                            }
                            ui.separator();
                            if let Some(prepared) = &contents {
                                egui::ScrollArea::vertical()
                                    .max_height(320.0)
                                    .show(ui, |ui| {
                                        for (index, (title, level)) in
                                            prepared.topics.iter().enumerate()
                                        {
                                            ui.horizontal(|ui| {
                                                ui.add_space(
                                                    f32::from(level.saturating_sub(1)) * 12.0,
                                                );
                                                let label = bidi_view::prose_galley(
                                                    ui,
                                                    RichText::new(title),
                                                    egui::TextWrapMode::Truncate,
                                                    ui.available_width(),
                                                );
                                                if ui.selectable_label(false, label).clicked() {
                                                    jump = prepared
                                                        .headings
                                                        .iter()
                                                        .find(|(_, value)| **value == index)
                                                        .map(|(slug, _)| slug.clone());
                                                    ui.close();
                                                }
                                            });
                                        }
                                    });
                            }
                        });
                    },
                );
            }
            if controls::secondary_button(ui, "Refresh", enabled(Command::MarkdownRefresh))
                .on_hover_text("Reload the preview and local images")
                .clicked()
            {
                command = Some(Command::MarkdownRefresh);
            }
        });
        if let Some(command) = command.filter(|_| focused) {
            self.execute(ui.ctx(), command);
        }
        if let Some(fragment) = jump {
            self.markdown.anchor = Some((id, fragment));
            ui.ctx().request_repaint();
        }
        ui.separator();
        if !available {
            ui.weak("Preview is available for fully loaded Markdown documents up to 2 MiB.");
            self.editor_source_for(ui, pane, index);
            return;
        }
        match self.workspace.open[index].view.markdown_view {
            MarkdownView::Source => self.editor_source_for(ui, pane, index),
            MarkdownView::Preview => {
                if focused {
                    self.focus_editor = false;
                }
                self.markdown_preview(ui, pane, index);
            }
            MarkdownView::Split => {
                let area = ui.available_rect_before_wrap();
                let stacked = area.width() < 680.0;
                let divider_id = ui.make_persistent_id(("markdown-divider", id, pane, stacked));
                let mut ratio = ui.data(|data| data.get_temp::<f32>(divider_id).unwrap_or(0.5));
                let length = if stacked { area.height() } else { area.width() };
                let start = if stacked { area.top() } else { area.left() };
                let minimum =
                    ((if stacked { 100.0 } else { 240.0 }) / length.max(1.0)).clamp(0.1, 0.45);
                ratio = ratio.clamp(minimum, 1.0 - minimum);
                let position = start + length * ratio;
                let mut divider = area;
                if stacked {
                    divider.min.y = position - 4.0;
                    divider.max.y = position + 4.0;
                } else {
                    divider.min.x = position - 4.0;
                    divider.max.x = position + 4.0;
                }
                let response = ui
                    .interact(divider, divider_id, egui::Sense::click_and_drag())
                    .on_hover_cursor(if stacked {
                        egui::CursorIcon::ResizeVertical
                    } else {
                        egui::CursorIcon::ResizeHorizontal
                    })
                    .on_hover_text("Drag or use arrow keys to resize; double-click to reset");
                if response.clicked() {
                    response.request_focus();
                }
                if response.has_focus() {
                    let change = ui.input_mut(|input| {
                        let modifiers = input.modifiers;
                        if modifiers != Modifiers::NONE && modifiers != Modifiers::SHIFT {
                            return 0.0;
                        }
                        let (backward, forward) = if stacked {
                            (Key::ArrowUp, Key::ArrowDown)
                        } else {
                            (Key::ArrowLeft, Key::ArrowRight)
                        };
                        let step = if modifiers.shift { 0.05 } else { 0.01 };
                        if input.consume_key(modifiers, backward) {
                            -step
                        } else if input.consume_key(modifiers, forward) {
                            step
                        } else {
                            0.0
                        }
                    });
                    ratio = (ratio + change).clamp(minimum, 1.0 - minimum);
                }
                if response.double_clicked() {
                    ratio = 0.5;
                } else if response.dragged() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        let pointer = if stacked { pointer.y } else { pointer.x };
                        ratio = ((pointer - start) / length.max(1.0)).clamp(minimum, 1.0 - minimum);
                    }
                }
                response.widget_info(|| {
                    egui::WidgetInfo::slider(
                        ui.is_enabled(),
                        f64::from(ratio * 100.0),
                        "Source pane percentage",
                    )
                });
                ui.data_mut(|data| data.insert_temp(divider_id, ratio));
                let position = start + length * ratio;
                let mut source = area;
                let mut preview = area;
                if stacked {
                    source.max.y = position - 4.0;
                    preview.min.y = position + 4.0;
                } else {
                    source.max.x = position - 4.0;
                    preview.min.x = position + 4.0;
                }
                let color = if response.hovered() || response.dragged() || response.has_focus() {
                    self.theme.accent.color()
                } else {
                    self.theme.border.color()
                };
                let line = if stacked {
                    [
                        egui::pos2(area.left(), position),
                        egui::pos2(area.right(), position),
                    ]
                } else {
                    [
                        egui::pos2(position, area.top()),
                        egui::pos2(position, area.bottom()),
                    ]
                };
                ui.painter()
                    .line_segment(line, egui::Stroke::new(1.0_f32, color));
                ui.scope_builder(egui::UiBuilder::new().max_rect(source), |ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(source));
                    self.editor_source_for(ui, pane, index);
                });
                ui.scope_builder(egui::UiBuilder::new().max_rect(preview), |ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(preview));
                    self.markdown_preview(ui, pane, index);
                });
                if let Some(top) = self.markdown.scroll.synchronize(ui.ctx(), id, pane) {
                    if focused {
                        self.workspace.open[index].view.scroll_top = f64::from(top);
                    } else {
                        self.panes.set_background_scroll_top(pane, f64::from(top));
                    }
                    self.generation = self.generation.wrapping_add(1);
                }
                ui.allocate_rect(area, egui::Sense::hover());
            }
        }
    }

    fn markdown_preview(&mut self, ui: &mut egui::Ui, pane: usize, index: usize) {
        // The preview is a full editor surface, even for short documents.
        let viewport = ui.available_rect_before_wrap();
        ui.painter()
            .rect_filled(viewport, 0.0, self.theme.surface.color());
        let b = &self.workspace.open[index];
        let (id, revision, path) = (b.view.id, b.page.info.revision, b.page.info.path.clone());
        self.markdown.media.set_appearance(
            self.settings.font_size,
            ui.visuals().text_color(),
            ui.visuals().dark_mode,
        );
        let root = document_root(path.as_deref());
        for retired in self.markdown.images.visit(ui.ctx(), id, &root) {
            self.markdown.media.forget(retired);
        }
        if !self.markdown.installed {
            ui.ctx().add_image_loader(self.markdown.images.clone());
            ui.ctx().add_texture_loader(self.markdown.images.clone());
            self.markdown.installed = true;
        }
        self.markdown
            .links
            .retain(|id, _| self.workspace.open.iter().any(|b| b.view.id == *id));
        let text = &self.workspace.open[index].page.text;
        let links = self.markdown.links.entry(id).or_insert_with(|| Links {
            revision: u64::MAX,
            path: None,
            prepared: None,
            hooks: HashMap::new(),
            job: None,
            error: None,
        });
        if links.revision != revision || links.path != path {
            links.revision = revision;
            links.path = path.clone();
            links.prepared = None;
            links.error = None;
        }
        let completed = links
            .job
            .as_ref()
            .and_then(|job| match job.receiver.try_recv() {
                Ok(result) => Some((job.revision, job.path.clone(), result)),
                Err(mpsc::TryRecvError::Disconnected) => Some((
                    job.revision,
                    job.path.clone(),
                    Err("Preview preparation stopped.".into()),
                )),
                Err(mpsc::TryRecvError::Empty) => None,
            });
        let mut prepared_changed = false;
        if let Some((completed_revision, completed_path, result)) = completed {
            links.job = None;
            if completed_revision == revision && completed_path == path {
                match result {
                    Ok(prepared) => {
                        links.prepared = Some(Arc::new(prepared));
                        prepared_changed = true;
                    }
                    Err(error) => links.error = Some(error),
                }
            }
        }
        if links.prepared.is_none() && links.job.is_none() && links.error.is_none() {
            if text.len() > 64 * 1024 {
                let text = text.clone();
                let ctx = ui.ctx().clone();
                let (sender, receiver) = mpsc::channel();
                links.job = Some(PrepareJob {
                    revision,
                    path: path.clone(),
                    receiver,
                });
                thread::spawn(move || {
                    let _ = sender.send(prepare_checked(&text));
                    ctx.request_repaint();
                });
            } else {
                match prepare_checked(text) {
                    Ok(prepared) => {
                        links.prepared = Some(Arc::new(prepared));
                        prepared_changed = true;
                    }
                    Err(error) => links.error = Some(error),
                }
            }
        }
        let Some(prepared) = links.prepared.clone() else {
            if let Some(error) = &links.error {
                ui.colored_label(self.theme.error.color(), error);
            } else {
                ui.spinner();
                ui.weak("Preparing preview…");
            }
            return;
        };
        if prepared_changed {
            links.hooks = prepared
                .targets
                .iter()
                .map(|target| (target.clone(), false))
                .collect();
            self.markdown.media.retain(id, &prepared.figures);
            self.markdown
                .images
                .retain_targets(id, &prepared.image_targets);
        }
        let media = self.markdown.media.clone();
        let measure = move |ui: &egui::Ui, source: &str| media.inline_height(ui, id, source);
        let media = self.markdown.media.clone();
        let math = move |ui: &mut egui::Ui, source: &str, inline: bool| {
            media.show(
                ui,
                id,
                source,
                if inline {
                    Kind::InlineMath
                } else {
                    Kind::DisplayMath
                },
            );
        };
        let blocks = prepared.clone();
        let section = self
            .markdown
            .anchor
            .as_ref()
            .filter(|(view, _)| *view == id)
            .map(|(_, fragment)| {
                percent_encoding::percent_decode_str(fragment)
                    .decode_utf8_lossy()
                    .into_owned()
            });
        let top = section.as_ref().is_some_and(String::is_empty);
        let anchor = section
            .as_ref()
            .and_then(|section| prepared.headings.get(section))
            .copied();
        if section.is_some() && !top && anchor.is_none() {
            self.notice = "Section not found in this Markdown document.".into();
            self.markdown.anchor = None;
        }
        let split = self.workspace.open[index].view.markdown_view == MarkdownView::Split;
        let interacting = ui.input(|input| {
            input.pointer.any_down()
                || input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Copy
                            | egui::Event::Cut
                            | egui::Event::Key { .. }
                            | egui::Event::PointerButton { .. }
                    )
                })
        });
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let accessible = ui.ctx().has_accesskit_node(egui::accesskit_root_id());
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let accessible = false;
        // The full label tree is needed for selection, accessibility, and
        // source-position callbacks. Rich blocks always use their native UI.
        let can_cull = !split
            && section.is_none()
            && !interacting
            && !accessible
            && !ui
                .ctx()
                .with_plugin(|labels: &mut egui::text_selection::LabelSelectionState| {
                    labels.has_selection()
                })
                .unwrap_or(false);
        let found = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = found.clone();
        let section_positions =
            split.then(|| std::rc::Rc::new(std::cell::RefCell::new(Vec::new())));
        let positions = section_positions.clone();
        let block = move |ui: &mut egui::Ui, span: std::ops::Range<usize>, heading: Option<u8>| {
            if let Some(positions) = &positions {
                if let Some(&source) = blocks.blocks.get(&span.start) {
                    positions
                        .borrow_mut()
                        .push((source as f32, ui.next_widget_position().y));
                }
            }
            if heading.is_some()
                && anchor.is_some()
                && blocks.heading_bytes.get(anchor.unwrap()) == Some(&span.start)
            {
                ui.scroll_to_rect(
                    egui::Rect::from_min_size(ui.next_widget_position(), egui::vec2(1.0, 1.0)),
                    Some(egui::Align::Min),
                );
                seen.set(true);
            }
        };
        let block: Option<&egui_commonmark::RenderBlockFn> =
            (split || anchor.is_some()).then_some(&block);
        let synchronized_offset = if split {
            self.markdown.scroll.preview_offset(id, pane)
        } else {
            None
        };
        let cache = self
            .markdown
            .cache
            .get_or_insert_with(CommonMarkCache::default);
        std::mem::swap(cache.link_hooks_mut(), &mut links.hooks);
        let font_size = self.settings.font_size;
        let mut content_top = 0.0;
        let output = ui.push_id(("markdown", id, pane), |ui| {
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt("rendered")
                .auto_shrink([false, false]);
            if let Some(offset) = synchronized_offset {
                scroll = scroll.vertical_scroll_offset(offset);
            }
            scroll.show(ui, |ui| {
                if split {
                    content_top = ui.max_rect().top();
                }
                if top {
                    ui.scroll_to_rect(
                        egui::Rect::from_min_size(ui.next_widget_position(), egui::vec2(1.0, 1.0)),
                        Some(egui::Align::Min),
                    );
                    found.set(true);
                }
                markdown_style::reader(ui, &self.theme, font_size, |ui| {
                    let code_theme = self.theme.clone();
                    let media = self.markdown.media.clone();
                    let code = move |ui: &mut egui::Ui, text: &str, language: Option<&str>| {
                        if let Some(kind) = language.and_then(figure_kind) {
                            media.show(ui, id, text, kind);
                        } else {
                            markdown_style::code_block(ui, &code_theme, text, language);
                        }
                    };
                    let viewer = CommonMarkViewer::new()
                        .default_implicit_uri_scheme(format!("{IMAGE_SCHEME}{id}/"))
                        .max_image_width(Some(ui.available_width().max(0.0) as usize))
                        .render_block_fn(block)
                        .render_math_fn(Some(&math))
                        .measure_math_fn(Some(&measure))
                        .render_code_block_fn(Some(&code));
                    if can_cull {
                        let viewport = &mut self.markdown.viewports[pane];
                        let identity = Arc::downgrade(&prepared);
                        let atlas = ui.fonts(|fonts| Arc::downgrade(fonts.atlas_identity()));
                        if !viewport.prepared.ptr_eq(&identity) || !viewport.atlas.ptr_eq(&atlas) {
                            *viewport = PreviewViewport {
                                prepared: identity,
                                atlas,
                                layout: Default::default(),
                            };
                        }
                        viewer.show_prepared_in_viewport(
                            ui,
                            cache,
                            &prepared.parsed,
                            &mut viewport.layout,
                        );
                    } else {
                        viewer.show_prepared(ui, cache, &prepared.parsed);
                    }
                });
            })
        });
        if let Some(section_positions) = section_positions {
            let output = output.inner;
            let mut sections = vec![(0.0, 0.0)];
            for (source, y) in section_positions.take() {
                let y = (y - content_top).max(0.0);
                if source > sections.last().unwrap().0 && y > sections.last().unwrap().1 {
                    sections.push((source, y));
                }
            }
            sections.push((prepared.source_len as f32, output.content_size.y));
            self.markdown.scroll.preview(
                id,
                pane,
                markdown_scroll::Preview {
                    viewport: markdown_scroll::Viewport::new(&output, viewport),
                    sections,
                    revision,
                    navigation: found.get(),
                },
            );
        }
        let clicked = prepared
            .targets
            .iter()
            .find(|target| cache.get_link_hook(target) == Some(true))
            .cloned();
        std::mem::swap(cache.link_hooks_mut(), &mut links.hooks);
        if found.get() {
            self.markdown.anchor = None;
        }
        if let Some(target) = clicked.filter(|_| pane == self.panes.focused) {
            self.markdown_link(ui.ctx(), &root, &target);
        }
    }

    fn markdown_link(&mut self, ctx: &egui::Context, root: &std::path::Path, target: &str) {
        if self.jobs.is_running() || self.opens.pending() || self.closing {
            return;
        }
        if web_link(target) {
            ctx.open_url(egui::OpenUrl::new_tab(target));
        } else if let Some(fragment) = target.strip_prefix('#') {
            self.markdown.anchor = Some((self.active().view.id, fragment.to_owned()));
            ctx.request_repaint();
        } else if target.contains(':') && !std::path::Path::new(target).is_absolute() {
            self.notice = "This link type is not supported.".into();
        } else {
            let (path, fragment) = target
                .split_once('#')
                .map_or((target, None), |(path, fragment)| (path, Some(fragment)));
            let path = path.split('?').next().unwrap_or(path);
            match decode_local_target(path).and_then(|path| local_path(root, &path)) {
                Ok(path) => {
                    let root = root.to_owned();
                    let origin = self.markdown_link_origin();
                    let fragment = fragment.unwrap_or("").to_owned();
                    self.job(ctx, move || {
                        let result = resolve_file_link(&root, path)
                            .map(|(file, outside)| LinkReview {
                                origin: origin.clone(),
                                file,
                                fragment,
                                outside,
                            })
                            .map_err(|error| format!("Could not open Markdown link: {error}"));
                        Ok(Action::MarkdownLinkResolved(origin, result))
                    });
                }
                Err(error) => self.error = Some(error),
            }
        }
    }

    fn markdown_link_origin(&self) -> LinkOrigin {
        let document = self.active();
        LinkOrigin {
            view: document.view.id,
            revision: document.page.info.revision,
            path: document.page.info.path.clone(),
            pane: self.panes.focused_id(),
            view_mode: document.view.markdown_view,
        }
    }

    fn can_open_markdown_link(&self, review: &LinkReview) -> bool {
        !self.closing && self.markdown_available() && review.origin == self.markdown_link_origin()
    }

    pub(super) fn receive_markdown_link(
        &mut self,
        ctx: &egui::Context,
        origin: LinkOrigin,
        result: Result<LinkReview, String>,
    ) {
        if self.closing || !self.markdown_available() || origin != self.markdown_link_origin() {
            return;
        }
        let review = match result {
            Ok(review) => review,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        if review.outside {
            self.close_transient(ctx);
            self.markdown.link_review = Some(review);
        } else {
            self.open_markdown_link(ctx, review);
        }
    }

    fn open_markdown_link(&mut self, ctx: &egui::Context, review: LinkReview) {
        self.markdown.pending_link = Some((review.file.path.clone(), review.fragment));
        self.open_markdown_file(ctx, review.file);
    }

    pub(super) fn review_markdown_link(&mut self, ctx: &egui::Context) {
        let Some(review) = self.markdown.link_review.take() else {
            return;
        };
        if !self.can_open_markdown_link(&review) {
            return;
        }
        let modal = egui::Modal::new(egui::Id::unique("markdown-link-review")).show(ctx, |ui| {
            ui.set_width((ctx.viewport_rect().width() - 40.0).clamp(0.0, 480.0));
            controls::dialog_heading(ui, "Open a file outside this folder?");
            egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.45)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(format!("{:?}", review.file.path))
                            .wrap()
                            .selectable(true),
                    );
                });
            ui.horizontal_wrapped(|ui| {
                let open =
                    controls::primary_button(ui, &self.theme, "Open file", !self.jobs.is_running())
                        .clicked();
                (
                    open,
                    controls::secondary_button(ui, "Cancel", true).clicked(),
                )
            })
            .inner
        });
        let (open, cancel) = modal.inner;
        if open {
            self.open_markdown_link(ctx, review);
        } else if cancel || modal.should_close() {
            self.restore_transient_focus(ctx, super::overlays::Overlay::MarkdownLink);
        } else {
            self.markdown.link_review = Some(review);
        }
    }
}

#[cfg(test)]
#[test]
fn pixel_reservations_release_budget_on_eviction() {
    let budget = Arc::new(PixelBudget::default());
    let cached = budget.reserve(RETAINED_PIXELS - 1).unwrap();
    assert!(budget.reserve(2).is_err());
    drop(cached);
    assert!(budget.reserve(RETAINED_PIXELS).is_ok());
}
