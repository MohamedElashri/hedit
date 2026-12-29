use super::*;
use serde::{Deserialize, Serialize};
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct CursorView {
    pub(super) anchor: usize,
    pub(super) head: usize,
    pub(super) scroll_top: f64,
    pub(super) scroll_left: f64,
    pub(super) selections: Vec<hedit::advanced::Selection>,
    pub(super) folds: Vec<hedit::advanced::Fold>,
    notebook_cell: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    notebook_cell_id: Option<String>,
}
impl CursorView {
    /// Move the potentially large vectors for one editor pass without copying them.
    pub(super) fn take_source(b: &mut Buffer) -> Self {
        Self {
            anchor: b.view.anchor,
            head: b.view.head,
            scroll_top: b.view.scroll_top,
            scroll_left: b.view.scroll_left,
            selections: std::mem::take(&mut b.view.selections),
            folds: std::mem::take(&mut b.view.folds),
            ..Default::default()
        }
    }

    pub(super) fn apply_source(self, b: &mut Buffer) {
        b.view.anchor = self.anchor;
        b.view.head = self.head;
        b.view.scroll_top = self.scroll_top;
        b.view.scroll_left = self.scroll_left;
        b.view.selections = self.selections;
        b.view.folds = self.folds;
    }

    pub(super) fn get(b: &Buffer) -> Self {
        Self {
            anchor: b.view.anchor,
            head: b.view.head,
            scroll_top: b.view.scroll_top,
            scroll_left: b.view.scroll_left,
            selections: b.view.selections.clone(),
            folds: b.view.folds.clone(),
            notebook_cell: b.view.notebook_cell,
            notebook_cell_id: b.view.notebook_cell_id.clone(),
        }
    }
    fn matches(&self, b: &Buffer) -> bool {
        self.anchor == b.view.anchor
            && self.head == b.view.head
            && self.scroll_top == b.view.scroll_top
            && self.scroll_left == b.view.scroll_left
            && self.selections == b.view.selections
            && self.folds == b.view.folds
            && self.notebook_cell == b.view.notebook_cell
            && self.notebook_cell_id == b.view.notebook_cell_id
    }

    pub(super) fn put(&self, b: &mut Buffer) {
        // Clamp the restored cursor without scanning beyond the furthest offset.
        let farthest = self.anchor.max(self.head);
        let characters = if b.source_pending() {
            farthest
        } else {
            b.page.text.chars().take(farthest).count()
        };
        b.view.anchor = self.anchor.min(characters);
        b.view.head = self.head.min(characters);
        b.view.scroll_top = self.scroll_top;
        b.view.scroll_left = self.scroll_left;
        b.view.selections.clone_from(&self.selections);
        b.view.folds.clone_from(&self.folds);
        b.view.notebook_cell = self.notebook_cell;
        b.view.notebook_cell_id.clone_from(&self.notebook_cell_id);
        b.restore_cursor = true;
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Pane {
    group_id: u64,
    id: u64,
    tabs: Vec<TabView>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct TabView {
    id: u64,
    // A missing cursor inherits the document view at restore time. Older
    // JSON and RON layouts stored a bare CursorView for every tab.
    #[serde(
        default,
        deserialize_with = "read_cursor",
        skip_serializing_if = "Option::is_none"
    )]
    cursor: Option<CursorView>,
    #[serde(skip)]
    revision: u64,
}
fn read_cursor<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<CursorView>, D::Error> {
    CursorView::deserialize(d).map(Some)
}
impl TabView {
    fn matches(&self, b: &Buffer) -> bool {
        self.revision == b.page.info.revision && self.cursor.as_ref().is_some_and(|c| c.matches(b))
    }
    fn get(b: &Buffer) -> Self {
        Self {
            id: b.view.id,
            cursor: Some(CursorView::get(b)),
            revision: b.page.info.revision,
        }
    }
}
impl Pane {
    fn from_tab(tab: TabView) -> Self {
        Self {
            group_id: 0,
            id: tab.id,
            tabs: vec![tab],
        }
    }
    fn active_tab(&self) -> Option<&TabView> {
        self.tabs.iter().find(|t| t.id == self.id)
    }
    fn active_cursor(&self) -> Option<&CursorView> {
        self.active_tab()?.cursor.as_ref()
    }
    fn save(&mut self, b: &Buffer) {
        self.id = b.view.id;
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == self.id) {
            if !tab.matches(b) {
                *tab = TabView::get(b);
            }
        } else {
            self.tabs.push(TabView::get(b));
        }
    }
    fn restore(&mut self, b: &mut Buffer) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == b.view.id) {
            tab.refresh(b);
            if let Some(cursor) = &tab.cursor {
                cursor.put(b);
            }
        }
        self.save(b);
    }
}
/// The most groups a layout has.
pub(super) const MAX_GROUPS: usize = 4;

/// Layouts, as in Sublime: 0 single, 1 two columns, 2 two rows, 3 three
/// columns, 4 four columns, 5 three rows, 6 a 2×2 grid.
pub(super) const LAYOUTS: u8 = 7;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Panes {
    pub mode: u8,
    pub focused: usize,
    views: Vec<Pane>,
    initialized: bool,
    next_group: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    column_split: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    row_split: Option<f32>,
    #[serde(skip)]
    known_ids: Vec<u64>,
}
impl Panes {
    /// Background editors own their cursor even when another group shows the same document.
    pub(super) fn take_background_cursor(&mut self, group: usize, buffer: &Buffer) -> CursorView {
        let pane = &mut self.views[group];
        let Some(tab) = pane.tabs.iter_mut().find(|t| t.id == buffer.view.id) else {
            return CursorView::get(buffer);
        };
        tab.refresh(buffer);
        tab.cursor.take().unwrap_or_else(|| CursorView::get(buffer))
    }

    pub(super) fn save_background_cursor(&mut self, group: usize, cursor: CursorView) {
        let pane = &mut self.views[group];
        let Some(tab) = pane.tabs.iter_mut().find(|t| t.id == pane.id) else {
            return;
        };
        tab.cursor = Some(cursor);
    }

    pub(super) fn background_notebook_selection(&self, group: usize) -> (usize, Option<&str>) {
        let Some(cursor) = self.views[group].active_cursor() else {
            return (0, None);
        };
        (cursor.notebook_cell, cursor.notebook_cell_id.as_deref())
    }

    pub(super) fn set_background_scroll_top(&mut self, group: usize, top: f64) {
        let pane = &mut self.views[group];
        if let Some(cursor) = pane
            .tabs
            .iter_mut()
            .find(|t| t.id == pane.id)
            .and_then(|tab| tab.cursor.as_mut())
        {
            cursor.scroll_top = top;
        }
    }

    /// How many editor groups a layout shows.
    pub(super) fn count(mode: u8) -> usize {
        let (columns, rows) = Self::grid(mode);
        columns * rows
    }

    fn grid(mode: u8) -> (usize, usize) {
        match mode {
            1 => (2, 1),
            2 => (1, 2),
            3 => (3, 1),
            4 => (4, 1),
            5 => (1, 3),
            6 => (2, 2),
            _ => (1, 1),
        }
    }
    pub(super) fn groups(&self) -> usize {
        Self::count(self.mode)
    }
    /// Keep the layout, focus, and per-group views consistent after loading.
    pub(super) fn normalize(&mut self) {
        if self.mode >= LAYOUTS {
            self.mode = 0;
        }
        let count = self.groups();
        while self.views.len() < count {
            let tab = self
                .views
                .first()
                .and_then(Pane::active_tab)
                .cloned()
                .unwrap_or_default();
            self.views.push(Pane::from_tab(tab));
        }
        if self.views.len() > count {
            let removed = self.views.split_off(count);
            for pane in removed {
                for tab in pane.tabs {
                    if !self.views[0].tabs.iter().any(|t| t.id == tab.id) {
                        self.views[0].tabs.push(tab);
                    }
                }
            }
        }
        self.focused = self.focused.min(count - 1);
        let mut seen = std::collections::HashSet::new();
        for pane in &mut self.views {
            if pane.group_id == 0 || !seen.insert(pane.group_id) {
                loop {
                    self.next_group = self.next_group.wrapping_add(1).max(1);
                    if seen.insert(self.next_group) {
                        pane.group_id = self.next_group;
                        break;
                    }
                }
            }
        }
    }
    pub(super) fn focused_id(&self) -> u64 {
        self.views.get(self.focused).map_or(0, |p| p.group_id)
    }
    pub(super) fn has_group(&self, id: u64) -> bool {
        self.views.iter().any(|pane| pane.group_id == id)
    }

    pub(super) fn group_id(&self, index: usize) -> u64 {
        self.views.get(index).map_or(0, |pane| pane.group_id)
    }
    /// The document already carries its most recent view. Only independent
    /// positions in other groups need another copy in the checkpoint.
    pub(super) fn snapshot(
        &self,
        workspace: &Workspace,
        omit: Option<u64>,
    ) -> Option<serde_json::Value> {
        if self.mode == 0 {
            return Some(serde_json::json!({"mode": 0}));
        }
        let buffers: std::collections::HashMap<_, _> = workspace
            .open
            .iter()
            .filter(|b| Some(b.view.id) != omit)
            .map(|b| (b.view.id, b))
            .collect();
        let active = workspace.open.get(workspace.active).map(|b| b.view.id);
        let views = self
            .views
            .iter()
            .enumerate()
            .map(|(index, pane)| {
                let tabs = pane
                    .tabs
                    .iter()
                    .filter_map(|tab| {
                        let b = *buffers.get(&tab.id)?;
                        let focused = index == self.focused && Some(tab.id) == active;
                        if focused || tab.matches(b) {
                            return Some(TabView {
                                id: tab.id,
                                ..Default::default()
                            });
                        }
                        let mut saved = tab.clone();
                        saved.refresh(b);
                        saved.cursor = saved.cursor.filter(|c| !c.matches(b));
                        Some(saved)
                    })
                    .collect::<Vec<_>>();
                let id = if buffers.contains_key(&pane.id) {
                    pane.id
                } else {
                    tabs.first().map_or(0, |tab| tab.id)
                };
                Pane {
                    group_id: pane.group_id,
                    id,
                    tabs,
                }
            })
            .collect();
        serde_json::to_value(Self {
            mode: self.mode,
            focused: self.focused,
            initialized: self.initialized,
            next_group: self.next_group,
            views,
            column_split: self.column_split,
            row_split: self.row_split,
            ..Default::default()
        })
        .ok()
    }

    pub(super) fn remap(
        &mut self,
        ids: &std::collections::HashMap<u64, (u64, u64)>,
        open: &[Buffer],
    ) {
        self.normalize();
        self.known_ids.clear();
        let buffers: std::collections::HashMap<_, _> =
            open.iter().map(|b| (b.view.id, b)).collect();
        for pane in &mut self.views {
            pane.id = ids.get(&pane.id).map_or(0, |&(id, _)| id);
            pane.tabs.retain_mut(|tab| {
                let Some(&(id, revision)) = ids.get(&tab.id) else {
                    return false;
                };
                let Some(b) = buffers.get(&id) else {
                    return false;
                };
                tab.id = id;
                tab.revision = revision;
                tab.cursor.get_or_insert_with(|| CursorView::get(b));
                true
            });
        }
    }
    pub(super) fn secondary_id(&self) -> Option<u64> {
        (self.mode != 0)
            .then(|| self.views.get(1).map(|v| v.id))
            .flatten()
    }
    pub(super) fn set_secondary(&mut self, id: u64) {
        if let Some(view) = self.views.get_mut(1) {
            view.id = id;
        }
    }
}

const GROUP_GAP: f32 = 8.0;
const MIN_PANE_SIZE: f32 = 120.0;

fn split_offset(extent: f32, fraction: f32) -> f32 {
    let usable = (extent - GROUP_GAP).max(0.0);
    let limit = MIN_PANE_SIZE.min(usable / 2.0);
    let fraction = if fraction.is_finite() { fraction } else { 0.5 };
    (usable * fraction).clamp(limit, usable - limit)
}

fn two_pane_rects(area: egui::Rect, columns: bool, offset: f32) -> Vec<egui::Rect> {
    let mut first = area;
    let mut second = area;
    if columns {
        first.max.x = area.min.x + offset;
        second.min.x = (first.max.x + GROUP_GAP).min(area.max.x);
    } else {
        first.max.y = area.min.y + offset;
        second.min.y = (first.max.y + GROUP_GAP).min(area.max.y);
    }
    vec![first, second]
}

/// Group rectangles in row-major order, with room for dividers between them.
fn group_rects(area: egui::Rect, columns: usize, rows: usize) -> Vec<egui::Rect> {
    let size = egui::vec2(
        (area.width() - GROUP_GAP * (columns - 1) as f32) / columns as f32,
        (area.height() - GROUP_GAP * (rows - 1) as f32) / rows as f32,
    );
    (0..columns * rows)
        .map(|index| {
            let offset = egui::vec2(
                (index % columns) as f32 * (size.x + GROUP_GAP),
                (index / columns) as f32 * (size.y + GROUP_GAP),
            );
            egui::Rect::from_min_size(area.min + offset, size)
        })
        .collect()
}
impl TabView {
    fn refresh(&mut self, b: &Buffer) {
        if self.revision == b.page.info.revision {
            return;
        }
        let Some(cursor) = &mut self.cursor else {
            return;
        };
        for change in b
            .changes
            .iter()
            .filter(|c| c.revision >= self.revision && c.revision < b.page.info.revision)
        {
            let map = |n: usize| {
                if n >= change.end {
                    n.saturating_sub(change.end - change.start) + change.added
                } else if n > change.start {
                    change.start + change.added
                } else {
                    n
                }
            };
            cursor.anchor = map(cursor.anchor);
            cursor.head = map(cursor.head);
        }
        cursor.folds.clear();
        cursor.selections.clear();
        self.revision = b.page.info.revision;
    }
}
impl HeditApp {
    fn save_group_cursor(&mut self) {
        let group = self.panes.focused;
        if let Some(pane) = self.panes.views.get_mut(group) {
            if pane.id == self.workspace.open[self.workspace.active].view.id {
                pane.save(&self.workspace.open[self.workspace.active]);
            }
        }
    }

    /// Register document IDs, never documents, in groups. Old saved layouts
    /// migrate all existing tabs into the first group without losing a file.
    pub(super) fn sync_groups(&mut self) {
        self.panes.normalize();
        if self.panes.initialized
            && self.panes.known_ids.len() == self.workspace.open.len()
            && self
                .panes
                .known_ids
                .iter()
                .zip(&self.workspace.open)
                .all(|(id, b)| *id == b.view.id)
            && self.panes.views[self.panes.focused].id == self.active().view.id
        {
            return;
        }
        if !self.panes.initialized {
            self.panes.views[0].tabs = self.workspace.open.iter().map(TabView::get).collect();
            for pane in self.panes.views.iter_mut().skip(1) {
                if let Some(b) = self.workspace.open.iter().find(|b| b.view.id == pane.id) {
                    pane.tabs.push(TabView::get(b));
                }
            }
            self.panes.initialized = true;
        }
        let live: std::collections::HashSet<_> =
            self.workspace.open.iter().map(|b| b.view.id).collect();
        self.quality.retain_paged_find(|id| live.contains(&id));
        self.tab_cycle.sync_open(&self.workspace.open, &live);
        self.fold_cache.retain(|id| live.contains(&id));
        self.sticky_scopes.retain(|id| live.contains(&id));
        self.spell.forget_closed(&live);
        self.editor_layout.retain_documents(&live);
        for layout in &mut self.extra_layouts {
            layout.retain_documents(&live);
        }
        self.quality.git_base.retain(|id, _| live.contains(id));
        self.quality.git_cache.retain(|id, _| live.contains(id));
        self.quality.git_lines.retain(|id, _| live.contains(id));
        for pane in &mut self.panes.views {
            pane.tabs.retain(|tab| live.contains(&tab.id));
        }
        // A document installed by a background read still has a home. Foreground
        // navigation additionally attaches it to the focused group below.
        let owned: std::collections::HashSet<_> = self
            .panes
            .views
            .iter()
            .flat_map(|p| p.tabs.iter().map(|t| t.id))
            .collect();
        let group = self.panes.focused;
        for b in &self.workspace.open {
            if !owned.contains(&b.view.id) {
                self.panes.views[group].tabs.push(TabView::get(b));
            }
        }
        let mut removed = false;
        for number in (0..self.panes.views.len()).rev() {
            if self.panes.views.len() > 1 && self.panes.views[number].tabs.is_empty() {
                self.remove_editor_group(number);
                removed = true;
            }
        }
        if removed {
            self.restore_focused_group();
        }
        let group = self.panes.focused;
        let previous = self.panes.views[group].id;
        if previous != 0 && !live.contains(&previous) {
            if let Some(tab) = self.panes.views[group].tabs.last().cloned() {
                if let Some(index) = self.workspace.open.iter().position(|b| b.view.id == tab.id) {
                    self.workspace.active = index;
                    self.panes.views[group].restore(&mut self.workspace.open[index]);
                }
            }
        }
        let b = &self.workspace.open[self.workspace.active];
        self.panes.views[group].save(b);
        self.panes.known_ids = self.workspace.open.iter().map(|b| b.view.id).collect();
        if self.panes.mode == 0
            && (self.panes.views[0].tabs.len() != self.workspace.open.len()
                || self.panes.views[0]
                    .tabs
                    .iter()
                    .zip(&self.workspace.open)
                    .any(|(t, b)| t.id != b.view.id))
        {
            // Retain the established single-group ordering and open-file sidebar.
            let mut saved: std::collections::HashMap<_, _> = self.panes.views[0]
                .tabs
                .drain(..)
                .map(|t| (t.id, t))
                .collect();
            self.panes.views[0].tabs = self
                .workspace
                .open
                .iter()
                .map(|b| saved.remove(&b.view.id).unwrap_or_else(|| TabView::get(b)))
                .collect();
        }
    }

    pub(super) fn review_in_group(&self, group: usize) -> bool {
        self.source_control.review_tab
            && self.source_control.review_selected
            && self
                .panes
                .views
                .get(group)
                .is_some_and(|p| Some(p.group_id) == self.source_control.review_group)
    }
    pub(super) fn sync_review_group(&mut self) {
        if !self.source_control.review_tab {
            self.source_control.review_selected = false;
            self.source_control.review_group = None;
            return;
        }
        if self.source_control.open && !self.source_control.review_selected {
            self.source_control.review_selected = true;
        }
        if self
            .source_control
            .review_group
            .is_none_or(|id| !self.panes.views.iter().any(|p| p.group_id == id))
        {
            self.source_control.review_group = Some(self.panes.focused_id());
        }
        if let Some(group) = self
            .source_control
            .review_group
            .filter(|_| self.source_control.review_selected)
        {
            self.pdf_tabs.select_text(group);
        }
        self.source_control.open = self.review_in_group(self.panes.focused);
    }
    pub(super) fn leave_review(&mut self) {
        self.leave_pinned_search();
        if self.source_control.review_group.is_none()
            || self.source_control.review_group == Some(self.panes.focused_id())
        {
            self.source_control.review_selected = false;
        }
        self.source_control.open = false;
    }
    pub(super) fn activate_review(&mut self) {
        self.leave_pinned_search();
        self.pdf_tabs.select_text(self.panes.focused_id());
        self.source_control.review_selected = true;
        self.source_control.review_group = Some(self.panes.focused_id());
        self.source_control.open = true;
        self.focus_editor = false;
    }
    pub(super) fn save_view_in_group(&mut self, group: u64, index: usize) {
        let b = &self.workspace.open[index];
        if let Some(pane) = self.panes.views.iter_mut().find(|p| p.group_id == group) {
            if let Some(saved) = pane.tabs.iter_mut().find(|t| t.id == b.view.id) {
                *saved = TabView::get(b);
            }
        }
    }
    pub(super) fn group_contains(&self, group: u64, id: u64) -> bool {
        self.panes
            .views
            .iter()
            .any(|p| p.group_id == group && p.tabs.iter().any(|t| t.id == id))
    }
    pub(super) fn detach_shared_preview(&mut self, group: u64, id: u64) -> bool {
        let shared = self
            .panes
            .views
            .iter()
            .any(|p| p.group_id != group && p.tabs.iter().any(|t| t.id == id));
        if shared {
            if let Some(pane) = self.panes.views.iter_mut().find(|p| p.group_id == group) {
                pane.tabs.retain(|t| t.id != id);
                if pane.id == id {
                    pane.id = pane.tabs.last().map_or(0, |t| t.id);
                }
            }
        }
        shared
    }
    pub(super) fn can_close_group_tab(&self, index: usize) -> bool {
        self.workspace.can_close(index)
            || (self.panes.groups() > 1
                && self.workspace.open.get(index).is_some_and(|b| {
                    self.panes
                        .views
                        .iter()
                        .filter(|p| p.tabs.iter().any(|t| t.id == b.view.id))
                        .count()
                        > 1
                }))
    }
    pub(super) fn group_tab_count(&self) -> usize {
        self.panes
            .views
            .get(self.panes.focused)
            .map_or(self.workspace.open.len(), |p| p.tabs.len())
    }
    pub(super) fn group_tab_ids(&self, group: usize) -> Vec<u64> {
        self.panes
            .views
            .get(group)
            .map_or_else(Vec::new, |p| p.tabs.iter().map(|t| t.id).collect())
    }

    pub(super) fn attach_open_tab(&mut self, group: Option<u64>, id: u64) {
        let index = group
            .and_then(|id| self.panes.views.iter().position(|p| p.group_id == id))
            .unwrap_or(self.panes.focused);
        self.attach_group_tab(index, id);
    }
    pub(super) fn attach_group_tab(&mut self, group: usize, id: u64) {
        let Some(b) = self.workspace.open.iter().find(|b| b.view.id == id) else {
            return;
        };
        let group = group.min(self.panes.views.len().saturating_sub(1));
        if let Some(pane) = self.panes.views.get_mut(group) {
            if !pane.tabs.iter().any(|t| t.id == id) {
                pane.tabs.push(TabView::get(b));
            }
        }
    }

    pub(super) fn select_group_tab(&mut self, index: usize) {
        self.sync_groups();
        self.save_group_cursor();
        let group = self.panes.focused;
        let b = &mut self.workspace.open[index];
        self.panes.views[group].restore(b);
    }

    /// Removing the last reference in this group leaves a shared document and
    /// its undo journal alive elsewhere. Only its last tab may ask to discard.
    pub(super) fn detach_shared_tabs(&mut self, ids: Vec<u64>) -> Vec<u64> {
        self.sync_groups();
        let group = self.panes.focused;
        let requested = ids.len();
        let mut last = Vec::new();
        for id in ids {
            let shared = self
                .panes
                .views
                .iter()
                .enumerate()
                .any(|(n, p)| n != group && p.tabs.iter().any(|t| t.id == id));
            if shared {
                self.panes.views[group].tabs.retain(|t| t.id != id);
            } else {
                last.push(id);
            }
        }
        if self.panes.views[group].tabs.is_empty() && self.panes.views.len() > 1 {
            self.remove_editor_group(group);
        }
        self.restore_focused_group();
        if last.len() < requested {
            self.changed();
        }
        last
    }

    fn remove_editor_group(&mut self, group: usize) {
        if self.panes.views.len() <= 1 || group >= self.panes.views.len() {
            return;
        }
        let old_group = self.panes.focused_id();
        self.panes.views.remove(group);
        self.release_unused_pane_caches();
        self.panes.focused = self
            .panes
            .focused
            .saturating_sub(usize::from(group <= self.panes.focused))
            .min(self.panes.views.len() - 1);
        self.panes.mode = match self.panes.views.len() {
            1 => 0,
            2 if matches!(self.panes.mode, 2 | 5) => 2,
            2 => 1,
            3 if self.panes.mode == 5 => 5,
            3 => 3,
            _ => 4,
        };
        let groups: Vec<_> = self.panes.views.iter().map(|pane| pane.group_id).collect();
        self.pdf_tabs
            .regroup(&groups, &[], old_group, self.panes.focused_id());
    }

    fn release_unused_pane_caches(&mut self) {
        let count = self.panes.views.len();
        self.extra_layouts[count - 1..].fill_with(Default::default);
        self.projections[count..].fill_with(Default::default);
        self.row_indexes[count..].fill_with(Default::default);
        self.minimaps[count..].fill_with(Default::default);
    }

    fn restore_focused_group(&mut self) {
        let group = self.panes.focused;
        let pane = &mut self.panes.views[group];
        if !pane.tabs.iter().any(|t| t.id == pane.id) {
            pane.id = pane.tabs.last().map_or(0, |t| t.id);
        }
        if let Some(index) = self
            .workspace
            .open
            .iter()
            .position(|b| b.view.id == pane.id)
        {
            self.workspace.active = index;
            pane.restore(&mut self.workspace.open[index]);
        }
        self.sync_review_group();
        self.focus_editor = !self.source_control.open;
    }

    /// Fewer groups merge their remaining tabs into the first group.
    pub(super) fn split(&mut self, mode: u8) {
        self.sync_groups();
        let old_group = self.panes.focused_id();
        let prior_groups: Vec<_> = self.panes.views.iter().map(|pane| pane.group_id).collect();
        self.save_group_cursor();
        let mode = mode.min(LAYOUTS - 1);
        let count = Panes::count(mode);
        let current = TabView::get(self.active());
        if count < self.panes.views.len() {
            let removed = self.panes.views.split_off(count);
            self.release_unused_pane_caches();
            for pane in removed {
                for tab in pane.tabs {
                    if !self.panes.views[0].tabs.iter().any(|t| t.id == tab.id) {
                        self.panes.views[0].tabs.push(tab);
                    }
                }
            }
        }
        while self.panes.views.len() < count {
            self.panes.views.push(Pane::from_tab(current.clone()));
        }
        self.panes.focused = self.panes.focused.min(count - 1);
        self.panes.mode = mode;
        self.panes.normalize();
        let groups: Vec<_> = self.panes.views.iter().map(|pane| pane.group_id).collect();
        let new_groups: Vec<_> = groups
            .iter()
            .copied()
            .filter(|id| !prior_groups.contains(id))
            .collect();
        self.pdf_tabs
            .regroup(&groups, &new_groups, old_group, self.panes.focused_id());
        self.attach_group_tab(self.panes.focused, current.id);
        self.panes.views[self.panes.focused].save(&self.workspace.open[self.workspace.active]);
        if mode == 0 {
            let order: std::collections::HashMap<_, _> = self.panes.views[0]
                .tabs
                .iter()
                .enumerate()
                .map(|(i, t)| (t.id, i))
                .collect();
            self.workspace
                .open
                .sort_by_key(|b| order.get(&b.view.id).copied().unwrap_or(usize::MAX));
            self.workspace.active = self
                .workspace
                .open
                .iter()
                .position(|b| b.view.id == current.id)
                .unwrap_or(0);
        }
        self.changed();
        self.focus_editor = true;
    }

    pub(super) fn focus_pane(&mut self, other: bool) {
        let next = (self.panes.focused + 1) % self.panes.groups().max(1);
        self.focus_group(next, !other);
    }
    pub(super) fn focus_group(&mut self, next: usize, carry: bool) {
        self.sync_groups();
        if next < self.panes.groups() {
            self.terminal.release_input();
            self.focus_editor = true;
        }
        if next >= self.panes.groups() || next == self.panes.focused {
            return;
        }
        if carry {
            if self
                .pdf_tabs
                .move_active(self.panes.focused_id(), self.panes.group_id(next))
            {
                self.save_group_cursor();
                self.panes.focused = next;
                self.restore_focused_group();
                return;
            }
            let id = self.active().view.id;
            self.move_group_tab(self.panes.focused, next, id, usize::MAX);
            return;
        }
        self.save_group_cursor();
        self.panes.focused = next;
        self.restore_focused_group();
        self.changed();
    }

    pub(super) fn move_group_tab(
        &mut self,
        source: usize,
        target: usize,
        id: u64,
        position: usize,
    ) {
        self.sync_groups();
        if source >= self.panes.views.len() || target >= self.panes.views.len() {
            return;
        }
        self.save_group_cursor();
        let Some(index) = self.panes.views[source]
            .tabs
            .iter()
            .position(|t| t.id == id)
        else {
            return;
        };
        let tab = self.panes.views[source].tabs.remove(index);
        self.panes.views[target].tabs.retain(|t| t.id != id);
        let position = position.min(self.panes.views[target].tabs.len());
        self.panes.views[target].tabs.insert(position, tab);
        self.panes.views[target].id = id;
        self.panes.focused = target;
        if source != target && self.panes.views[source].tabs.is_empty() {
            self.remove_editor_group(source);
        } else if source != target && self.panes.views[source].id == id {
            self.panes.views[source].id = self.panes.views[source].tabs.last().map_or(0, |t| t.id);
        }
        self.restore_focused_group();
        self.changed();
    }

    pub(super) fn pane_layout(&mut self, ui: &mut egui::Ui) {
        self.sync_groups();
        self.pinned_search
            .retain_groups(|id| self.panes.views.iter().any(|pane| pane.group_id == id));
        if self.panes.mode == 0 {
            self.editor_pane(ui, 0, self.workspace.active);
            self.save_group_cursor();
            return;
        }
        self.save_group_cursor();
        let current = self.panes.focused;
        let area = ui.available_rect_before_wrap();
        let (columns, rows) = Panes::grid(self.panes.mode);
        let rects = if matches!(self.panes.mode, 1 | 2) {
            let vertical = columns == 2;
            let (origin, extent, split, cursor) = if vertical {
                (
                    area.left(),
                    area.width(),
                    &mut self.panes.column_split,
                    egui::CursorIcon::ResizeHorizontal,
                )
            } else {
                (
                    area.top(),
                    area.height(),
                    &mut self.panes.row_split,
                    egui::CursorIcon::ResizeVertical,
                )
            };
            let mut offset = split_offset(extent, split.unwrap_or(0.5));
            let mut hit = area;
            if vertical {
                hit.min.x = origin + offset;
                hit.max.x = (hit.min.x + GROUP_GAP).min(area.max.x);
            } else {
                hit.min.y = origin + offset;
                hit.max.y = (hit.min.y + GROUP_GAP).min(area.max.y);
            }
            let response = ui
                .interact(
                    hit,
                    ui.scope_id().with(("pane-divider", vertical)),
                    egui::Sense::drag(),
                )
                .on_hover_and_drag_cursor(cursor);
            let mut changed = false;
            if let Some(position) = response
                .interact_pointer_pos()
                .filter(|_| response.dragged())
            {
                let position = if vertical { position.x } else { position.y };
                let usable = (extent - GROUP_GAP).max(1.0);
                offset = split_offset(extent, (position - origin - GROUP_GAP / 2.0) / usable);
                let fraction = offset / usable;
                changed = *split != Some(fraction);
                *split = Some(fraction);
            }
            if changed {
                self.changed();
            }
            two_pane_rects(area, vertical, offset)
        } else {
            group_rects(area, columns, rows)
        };
        let divider = egui::Stroke::new(
            1.0,
            self.theme
                .border
                .color()
                .lerp_to_gamma(self.theme.muted.color(), 0.45),
        );
        for rect in rects.iter().take(columns).skip(1) {
            ui.painter()
                .vline(rect.left() - GROUP_GAP / 2.0, area.y_range(), divider);
        }
        for rect in rects.iter().step_by(columns).skip(1) {
            ui.painter()
                .hline(area.x_range(), rect.top() - GROUP_GAP / 2.0, divider);
        }
        for (number, &rect) in rects.iter().enumerate() {
            if number >= self.panes.views.len() {
                break;
            }
            let id = self.panes.views[number].id;
            let index = self
                .workspace
                .open
                .iter()
                .position(|b| b.view.id == id)
                .unwrap_or(self.workspace.active);
            let before_groups = self.panes.views.len();
            ui.scope_builder(
                egui::UiBuilder::new()
                    .id_salt(("pane", number))
                    .max_rect(rect),
                |ui| {
                    ui.set_clip_rect(rect);
                    let mut activate = self.group_tabs(ui, number, current, index);
                    if self.panes.views.len() != before_groups {
                        return;
                    }
                    let before = ui.available_rect_before_wrap();
                    activate |= ui.input(|i| i.pointer.any_pressed())
                        && ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| {
                            before.contains(p) && ui.ctx().layer_id_at(p) == Some(ui.layer_id())
                        });
                    if activate && self.panes.focused != number {
                        self.focus_group(number, false);
                    }
                    if self.review_in_group(number) {
                        self.source_control_contents(ui);
                    } else {
                        // A tab action can change the group's document during this pass.
                        let index = if self.panes.focused == number {
                            self.workspace.active
                        } else {
                            index
                        };
                        self.editor_pane(ui, number, index);
                    }
                    if ui.input(|i| i.pointer.any_released()) && ui.rect_contains_pointer(before) {
                        if let Some(id) = self.quality.tab_drag.take() {
                            let source = self.quality.tab_drag_group.take().unwrap_or(number);
                            self.move_group_tab(source, number, id, usize::MAX);
                        }
                    }
                },
            );
            if self.panes.views.len() != before_groups {
                break;
            }
            self.save_group_cursor();
        }
        self.sync_review_group();
        self.focus_editor = !self.source_control.open && self.panes.focused != current;
        ui.allocate_rect(area, egui::Sense::hover());
    }
}

#[cfg(test)]
mod group_tests {
    use super::*;
    use crate::app::tests::{finish_app_job, frame};

    #[test]
    fn two_pane_resize_reserves_both_editors_at_narrow_widths() {
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(440.0, 340.0));
        let columns = two_pane_rects(area, true, split_offset(area.width(), 1.0));
        assert_eq!(columns[1].width(), MIN_PANE_SIZE);
        assert_eq!(columns[1].left() - columns[0].right(), GROUP_GAP);
        let rows = two_pane_rects(area, false, split_offset(area.height(), 0.0));
        assert_eq!(rows[0].height(), MIN_PANE_SIZE);
        assert_eq!(rows[1].top() - rows[0].bottom(), GROUP_GAP);
        let narrow = 160.0;
        assert_eq!(split_offset(narrow, 0.0), (narrow - GROUP_GAP) / 2.0);
    }
    fn app() -> (tempfile::TempDir, egui::Context, HeditApp) {
        let dir = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        workspace.open[0].page.text = "abcdef".into();
        workspace.edit(0, "").unwrap();
        workspace.new_buffer().unwrap();
        workspace.name_scratchpad(1, "second").unwrap();
        workspace.active = 0;
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.settings.auto_complete = false;
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![]);
        }
        (dir, ctx, app)
    }
    #[test]
    fn painting_a_background_source_keeps_the_focused_document_and_reveal_request() {
        let (_dir, ctx, mut app) = app();
        app.split(1);
        app.select_tab(1);
        app.workspace.open[0].view.anchor = 4;
        app.workspace.open[0].view.head = 4;
        app.workspace.open[0].reveal_cursor = true;
        app.workspace.open[0].restore_cursor = false;
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.panes.focused, 0);
        assert_eq!(app.workspace.active, 1);
        assert_eq!(app.workspace.open[0].view.head, 4);
        assert!(app.workspace.open[0].reveal_cursor);
        assert!(!app.workspace.open[0].restore_cursor);
        assert_eq!(app.panes.views[1].active_cursor().unwrap().head, 0);
    }

    #[test]
    fn background_markdown_split_keeps_its_cursor_and_routes_preview_to_its_group() {
        use hedit::session::MarkdownView;
        let (_dir, ctx, mut app) = app();
        app.workspace.open[0].set_language(Some(syntax::Language::Markdown));
        app.set_markdown_view(&ctx, MarkdownView::Split);
        app.split(1);
        app.select_tab(1);
        app.workspace.open[0].view.head = 4;
        app.workspace.open[0].reveal_cursor = true;
        app.workspace.open[0].restore_cursor = false;
        frame(&ctx, &mut app, vec![]);
        assert_eq!((app.panes.focused, app.workspace.active), (0, 1));
        assert_eq!(app.workspace.open[0].view.head, 4);
        assert!(app.workspace.open[0].reveal_cursor);
        assert!(!app.workspace.open[0].restore_cursor);
        assert_eq!(app.panes.views[1].active_cursor().unwrap().head, 0);

        crate::app::tests::click_label(&ctx, &mut app, "Preview");
        assert_eq!((app.panes.focused, app.workspace.active), (1, 0));
        assert_eq!(app.active().view.markdown_view, MarkdownView::Preview);
        assert_eq!(
            app.workspace.open[1].view.markdown_view,
            MarkdownView::Source
        );
    }

    #[test]
    fn background_table_and_external_banner_do_not_consume_a_reveal_request() {
        let (_dir, ctx, mut app) = app();
        app.workspace.open[0].page.info.path = Some("sheet.csv".into());
        app.workspace.open[0].external = true;
        app.toggle_table_preview();
        app.split(1);
        app.select_tab(1);
        app.workspace.open[0].reveal_cursor = true;
        app.workspace.open[0].restore_cursor = false;
        let output = frame(&ctx, &mut app, vec![]);
        for label in ["Table Preview", "Reload file"] {
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| { crate::app::tests::text_rect(&shape.shape, label).is_some() }),
                "missing {label}"
            );
        }
        assert_eq!((app.panes.focused, app.workspace.active), (0, 1));
        assert!(app.workspace.open[0].reveal_cursor);
        assert!(!app.workspace.open[0].restore_cursor);
    }

    #[test]
    fn first_click_in_a_shared_split_places_the_caret_and_edits_only_once() {
        let (_dir, ctx, mut app) = app();
        app.split(1);
        frame(&ctx, &mut app, vec![]);
        let output = frame(&ctx, &mut app, vec![]);
        // The scratchpad's title is also "abcdef". Click the text inside the
        // second editor, not its tab.
        let editor = ctx
            .read_response(app.editor_id().with(("pane", 1_usize)))
            .unwrap();
        let right = output
            .shapes
            .iter()
            .filter_map(|s| crate::app::tests::text_rect(&s.shape, "abcdef"))
            .find(|rect| editor.interact_rect.contains(rect.center()))
            .unwrap();
        let pos = right.center();
        for pressed in [true, false] {
            frame(
                &ctx,
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(app.panes.focused, 1);
        assert_eq!(app.active().view.head, 3);
        frame(&ctx, &mut app, vec![egui::Event::Text("x".into())]);
        assert_eq!(app.active().page.text, "abcxdef");
        assert_eq!(app.active().view.head, 4);
        app.focus_group(0, false);
        assert_eq!(app.active().view.head, 0);
    }

    #[test]
    fn groups_own_tab_order_and_navigation_without_cloning_documents() {
        let (_dir, ctx, mut app) = app();
        let first = app.workspace.open[0].view.id;
        let second = app.workspace.open[1].view.id;
        app.split(1);
        assert_eq!(app.group_tab_ids(0), vec![first, second]);
        assert_eq!(app.group_tab_ids(1), vec![first]);
        app.focus_group(1, false);
        app.execute(&ctx, Command::New);
        let third = app.active().view.id;
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.group_tab_ids(1), vec![first, third]);
        assert_eq!(app.group_tab_ids(0), vec![first, second]);
        app.execute(&ctx, Command::Tab1);
        assert_eq!(app.active().view.id, first);
        app.execute(&ctx, Command::NextTab);
        assert_eq!(app.active().view.id, third);
        app.execute(&ctx, Command::NextTab);
        assert_eq!(app.active().view.id, first);
        assert_eq!(app.workspace.open.len(), 3);
    }
    #[test]
    fn closing_a_shared_dirty_tab_only_detaches_its_group() {
        let (_dir, ctx, mut app) = app();
        let first = app.active().view.id;
        app.split(1);
        app.focus_group(1, false);
        app.execute(&ctx, Command::Close);
        assert_eq!(app.panes.groups(), 1);
        assert!(!app.closing && app.close_flow.is_none());
        assert_eq!(app.workspace.open.len(), 2);
        assert_eq!(app.active().view.id, first);
        assert_eq!(app.active().page.text, "abcdef");
        assert!(app.workspace.closed.is_empty());
        app.execute(&ctx, Command::Close);
        assert!(
            app.close_flow.is_some(),
            "The final dirty reference asks before discarding"
        );
        app.choose_close(&ctx, close::Choice::Cancel);
        assert_eq!(app.active().page.text, "abcdef");
    }
    #[test]
    fn empty_shared_groups_can_close_without_creating_recovery_notes() {
        let dir = tempfile::tempdir().unwrap();
        let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.split(1);
        app.focus_group(1, false);
        assert!(app.command_enabled(Command::Close));
        app.execute(&ctx, Command::Close);
        assert_eq!(app.panes.groups(), 1);
        assert_eq!(app.workspace.open.len(), 1);
        assert!(app.workspace.closed.is_empty());
    }
    #[test]
    fn moves_and_layout_reductions_keep_every_tab_and_dirty_buffer() {
        let (_dir, _ctx, mut app) = app();
        let first = app.workspace.open[0].view.id;
        let second = app.workspace.open[1].view.id;
        app.split(1);
        app.move_group_tab(0, 1, second, 0);
        assert_eq!(app.group_tab_ids(0), vec![first]);
        assert_eq!(app.group_tab_ids(1), vec![second, first]);
        assert_eq!(app.active().view.id, second);
        app.split(0);
        let ids = app.group_tab_ids(0);
        assert!(ids.contains(&first) && ids.contains(&second));
        assert_eq!(ids.len(), 2);
        assert_eq!(app.workspace.open.len(), 2);
        assert_eq!(
            app.workspace
                .open
                .iter()
                .find(|b| b.view.id == first)
                .unwrap()
                .page
                .text,
            "abcdef"
        );
        assert!(app.workspace.closed.is_empty());
    }
    #[test]
    fn shared_edits_and_undo_transform_independent_group_cursors() {
        let (_dir, ctx, mut app) = app();
        app.workspace.open[0].page.text = "café / 東京 / 😀".into();
        app.workspace.edit(0, "abcdef").unwrap();
        app.split(1);
        app.focus_group(1, false);
        app.set_selections(vec![hedit::advanced::Selection::caret(13)]);
        frame(&ctx, &mut app, vec![]);
        app.focus_group(0, false);
        app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
        frame(&ctx, &mut app, vec![egui::Event::Text("x".into())]);
        assert_eq!(app.active().page.text, "xcafé / 東京 / 😀");
        app.focus_group(1, false);
        assert_eq!(app.active().view.head, 14);
        app.execute(&ctx, Command::Undo);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "café / 東京 / 😀");
        assert_eq!(app.workspace.open.len(), 2);
    }
    #[test]
    fn cancelling_a_preview_restores_its_group_without_moving_another_cursor() {
        let (_dir, ctx, mut app) = app();
        app.split(1);
        app.preview_line(
            &ctx,
            crate::app::goto_anything::PickerLine::File(1, Some(4)),
        );
        frame(&ctx, &mut app, vec![]);
        app.focus_group(1, false);
        app.set_selections(vec![hedit::advanced::Selection::caret(5)]);
        frame(&ctx, &mut app, vec![]);
        app.cancel_goto_preview();
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.active().view.head, 5);
        app.focus_group(0, false);
        assert_eq!(app.active().view.head, 0);
    }
    #[test]
    fn replacing_preview_tabs_keeps_documents_open_in_other_groups() {
        let (dir, ctx, mut app) = app();
        let mut ids = Vec::new();
        for name in ["one.txt", "two.txt", "three.txt"] {
            let path = dir.path().join(name);
            std::fs::write(&path, name).unwrap();
            app.open(&ctx, Some(path));
            finish_app_job(&mut app, &ctx);
            frame(&ctx, &mut app, vec![]);
            ids.push(app.active().view.id);
        }
        let index = app
            .workspace
            .open
            .iter()
            .position(|b| b.view.id == ids[0])
            .unwrap();
        app.select_tab(index);
        app.split(1);
        app.focus_group(1, false);
        for name in ["two.txt", "three.txt"] {
            app.quality.preview_request = true;
            app.open(&ctx, Some(dir.path().join(name)));
            finish_app_job(&mut app, &ctx);
            frame(&ctx, &mut app, vec![]);
        }
        assert!(app.group_tab_ids(0).contains(&ids[1]));
        assert!(!app.group_tab_ids(1).contains(&ids[1]));
        assert!(app
            .workspace
            .open
            .iter()
            .any(|b| b.view.id == ids[1] && b.page.text == "two.txt"));
    }
    #[test]
    fn split_checkpoints_only_store_distinct_positions_and_restore_both_views() {
        let (dir, ctx, mut app) = app();
        let id = app.active().view.id;
        app.split(1);
        let initial = app.session_view().pane_views.unwrap();
        for pane in initial["views"].as_array().unwrap() {
            assert!(pane.get("cursor").is_none() && pane.get("revision").is_none());
            assert_eq!(pane["tabs"][0], serde_json::json!({"id": id}));
        }
        let left = CursorView {
            anchor: 1,
            head: 3,
            scroll_top: 40.0,
            scroll_left: 6.0,
            selections: vec![hedit::advanced::Selection::caret(4)],
            folds: vec![hedit::advanced::Fold { start: 1, end: 2 }],
            notebook_cell: 2,
            notebook_cell_id: Some("left".into()),
        };
        left.put(&mut app.workspace.open[0]);
        app.focus_group(1, false);
        let right = CursorView {
            anchor: 5,
            head: 5,
            ..Default::default()
        };
        right.put(&mut app.workspace.open[0]);
        let saved = app.session_view();
        let layout = saved.pane_views.as_ref().unwrap();
        assert_eq!(
            layout["views"][0]["tabs"][0],
            serde_json::json!({"id":id,"cursor":left})
        );
        assert_eq!(layout["views"][1]["tabs"][0], serde_json::json!({"id":id}));
        let project = app.project_snapshot().unwrap().read().unwrap();
        assert_eq!(project.pane_views.as_ref(), Some(layout));
        let removed = app.session_view_except(Some(id)).pane_views.unwrap();
        for pane in removed["views"].as_array().unwrap() {
            assert_ne!(pane["id"], id);
            assert!(pane["tabs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["id"] != id));
        }
        for _ in 0..2 {
            app.workspace
                .store
                .save(&app.workspace.editor, app.session_view())
                .unwrap();
            drop(app);
            let (workspace, errors) = Workspace::restore(dir.path().join("session")).unwrap();
            assert!(errors.is_empty(), "{errors:?}");
            app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
            assert_eq!(app.panes.focused, 1);
            assert!(right.matches(app.active()));
            app.focus_group(0, false);
            assert!(left.matches(app.active()));
            app.focus_group(1, false);
            assert!(right.matches(app.active()));
        }
    }

    #[test]
    fn legacy_split_tabs_keep_their_own_position_when_compacted() {
        let (dir, ctx, app) = app();
        let id = app.active().view.id;
        let mut saved = app.session_view();
        saved.pane_views = Some(serde_json::json!({
            "mode": 1, "initialized": true,
            "views": ([0, 4].map(|head| serde_json::json!({
                "id": id, "cursor": {"head": head}, "revision": 12,
                "tabs": [{"id": id, "revision": 12, "cursor": {"head": head}}]
            })))
        }));
        app.workspace
            .store
            .save(&app.workspace.editor, saved)
            .unwrap();
        drop(app);
        let (workspace, errors) = Workspace::restore(dir.path().join("session")).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let compact = app.session_view().pane_views.unwrap();
        assert!(compact["views"][1].get("cursor").is_none());
        assert_eq!(compact["views"][1]["tabs"][0]["cursor"]["head"], 4);
        app.focus_group(1, false);
        assert_eq!(app.active().view.head, 4);
    }

    #[test]
    fn stdin_checkpoint_before_display_startup_keeps_the_restored_split() {
        let (dir, ctx, mut app) = app();
        app.workspace.forget(0).unwrap();
        app.workspace.open[0].page.text = "existing".into();
        app.workspace.edit(0, "").unwrap();
        let old = app.active().view.id;
        app.split(1);
        app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
        app.focus_group(1, false);
        app.set_selections(vec![hedit::advanced::Selection::caret(3)]);
        assert_eq!(app.panes.views[0].active_cursor().unwrap().head, 0);
        assert_eq!(app.active().view.head, 3);
        app.workspace
            .store
            .save(&app.workspace.editor, app.session_view())
            .unwrap();
        drop(app);
        let session = dir.path().join("session");
        let (mut workspace, errors) = Workspace::restore(session.clone()).unwrap();
        assert!(errors.is_empty());
        assert_ne!(workspace.open[0].view.id, old);
        workspace.new_buffer().unwrap();
        workspace.open[1].page.text = "piped".into();
        workspace.edit(1, "").unwrap();
        crate::app::checkpoint_stdin(&workspace).unwrap();
        drop(workspace);
        let (workspace, errors) = Workspace::restore(session).unwrap();
        assert!(errors.is_empty());
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.sync_groups();
        assert_eq!(app.active().page.text, "piped");
        assert_eq!(app.panes.mode, 1);
        app.focus_group(0, false);
        assert_eq!(app.active().page.text, "existing");
        assert_eq!(app.active().view.head, 0);
        app.focus_group(1, false);
        app.select_tab(0);
        assert_eq!(app.active().view.head, 3);
    }

    #[test]
    fn restored_layout_remaps_ids_after_an_earlier_tab_is_closed() {
        let (dir, ctx, mut app) = app();
        app.workspace.forget(0).unwrap();
        app.workspace.open[0].page.text = "second text".into();
        app.workspace.edit(0, "").unwrap();
        let original = app.active().view.id;
        app.split(1);
        app.set_selections(vec![hedit::advanced::Selection::caret(0)]);
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.active().view.head, 0);
        app.focus_group(1, false);
        app.set_selections(vec![hedit::advanced::Selection::caret(2)]);
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.panes.views[0].active_cursor().unwrap().head, 0);
        assert_eq!(app.panes.views[1].active_cursor().unwrap().head, 2);
        app.request_quit();
        crate::app::close_tests::finish_quit(&mut app, &ctx);
        drop(app);
        let (workspace, errors) = Workspace::restore(dir.path().join("session")).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        let restored = app.active().view.id;
        assert_ne!(original, restored);
        assert_eq!(app.panes.focused, 1);
        assert_eq!(app.active().view.head, 2);
        for i in [0, 1] {
            assert_eq!(app.group_tab_ids(i), [restored]);
        }
        app.focus_group(0, false);
        assert_eq!(app.active().view.head, 0);
    }

    #[test]
    fn group_membership_and_cursor_metadata_survive_checkpoint_restore() {
        let (dir, ctx, mut app) = app();
        app.split(1);
        app.focus_group(1, false);
        app.set_selections(vec![hedit::advanced::Selection::caret(4)]);
        frame(&ctx, &mut app, vec![]);
        app.request_quit();
        crate::app::close_tests::finish_quit(&mut app, &ctx);
        let expected = app.group_tab_ids(1);
        drop(app);
        let (workspace, errors) = Workspace::restore(dir.path().join("session")).unwrap();
        assert!(errors.is_empty());
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        assert_eq!(app.panes.focused, 1);
        assert_eq!(app.panes.mode, 1);
        app.restore_focused_group();
        assert_eq!(app.group_tab_ids(1), expected);
        assert_eq!(app.active().page.text, "abcdef");
        assert_eq!(app.active().view.head, 4);
    }
}

#[cfg(test)]
mod drag_tests {
    use super::*;
    use crate::app::tests::{frame, text_rect};
    #[test]
    fn pointer_moves_between_groups_and_cancels_cleanly_outside_the_editor() {
        let dir = tempfile::tempdir().unwrap();
        let (mut workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
        workspace.new_buffer().unwrap();
        workspace.name_scratchpad(1, "moving.txt").unwrap();
        workspace.active = 0;
        let id = workspace.open[1].view.id;
        let ctx = egui::Context::default();
        let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
        app.split(1);
        for _ in 0..4 {
            frame(&ctx, &mut app, vec![]);
        }
        let out = frame(&ctx, &mut app, vec![]);
        let source = out
            .shapes
            .iter()
            .find_map(|s| text_rect(&s.shape, "moving.txt"))
            .unwrap()
            .center();
        let group = out
            .shapes
            .iter()
            .find_map(|s| text_rect(&s.shape, "Group 2"))
            .unwrap();
        let target = group.center() + egui::vec2(60.0, 100.0);
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(source),
                egui::Event::PointerButton {
                    pos: source,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(source + egui::vec2(35.0, 0.0))],
        );
        frame(&ctx, &mut app, vec![egui::Event::PointerMoved(target)]);
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerButton {
                pos: target,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(!app.group_tab_ids(0).contains(&id));
        assert!(app.group_tab_ids(1).contains(&id));
        assert!(app.quality.tab_drag.is_none() && app.quality.tab_drag_group.is_none());
        app.quality.tab_drag = Some(id);
        app.quality.tab_drag_group = Some(1);
        let outside = egui::pos2(-20.0, -20.0);
        frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(outside),
                egui::Event::PointerButton {
                    pos: outside,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        assert!(app.quality.tab_drag.is_none() && app.quality.tab_drag_group.is_none());
        assert!(app.group_tab_ids(1).contains(&id));
        assert_eq!(app.workspace.open.len(), 2);
    }
}
