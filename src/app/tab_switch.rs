//! Switching tabs from the keyboard: in recently used order (Ctrl+Tab), in
//! tab order (Ctrl+PageUp/PageDown), or by position (Alt+1–9, Cmd+1–9 on macOS).
use super::*;

#[derive(Default)]
pub(super) struct TabCycle {
    /// Open views, most recently used first.
    recent: Vec<u64>,
    /// How far Ctrl+Tab has stepped through `recent` while Ctrl is held.
    step: Option<usize>,
}

/// Take one key press whose modifiers match exactly, so Ctrl+Shift+Tab is not
/// taken for Ctrl+Tab. Some keyboard layouts also type the key's character
/// with Alt, as in Alt+1 or Alt+Q; that key's paired text is dropped too.
pub(super) fn take_exact(ctx: &egui::Context, modifiers: Modifiers, key: Key) -> bool {
    take_exact_input(ctx, modifiers, key, modifiers.alt)
}

/// A personal shortcut can claim a printable key even without modifiers.
pub(super) fn take_configured(ctx: &egui::Context, modifiers: Modifiers, key: Key) -> bool {
    take_exact_input(ctx, modifiers, key, true)
}

fn take_exact_input(
    ctx: &egui::Context,
    modifiers: Modifiers,
    key: Key,
    suppress_text: bool,
) -> bool {
    ctx.input_mut(|i| {
        // On X11 Shift+1 can report the logical key "!" and physical key 1.
        // Only use the number row fallback for shifted layout shortcuts.
        let layout_digit = modifiers.alt && modifiers.shift && matches!(
            key, Key::Num1 | Key::Num2 | Key::Num3 | Key::Num4 | Key::Num5 | Key::Num8 | Key::Num9
        );
        let matches = |e: &egui::Event| {
            matches!(e, egui::Event::Key { key: k, physical_key, pressed: true, modifiers: m, .. }
                if m.matches_exact(modifiers) && (*k == key || (layout_digit && *physical_key == Some(key))))
        };
        let found = i.events.iter().position(matches);
        let Some(n) = found else {
            return false;
        };
        // Winit emits a key's text immediately after its Key event. Shift or
        // the keyboard layout can change it (e.g. Alt+Shift+2 produces '@').
        // Suppress paired text for coalesced repeats too, while taking only one
        // key press. Never remove unrelated typing elsewhere in the batch.
        if suppress_text
            && !modifiers.ctrl
            && !modifiers.command
            && !modifiers.mac_cmd
            && (key == Key::Space || key.name().chars().count() == 1)
        {
            for index in (n..i.events.len().saturating_sub(1)).rev() {
                if matches(&i.events[index])
                    && matches!(i.events.get(index + 1), Some(egui::Event::Text(_)))
                {
                    i.events.remove(index + 1);
                }
            }
        }
        i.events.remove(n);
        true
    })
}

impl HeditApp {
    /// Make a tab the active one, as clicking it does.
    pub(super) fn select_tab(&mut self, index: usize) {
        if index >= self.workspace.open.len() {
            return;
        }
        self.pdf_tabs.select_text(self.panes.focused_id());
        self.select_group_tab(index);
        self.leave_review();
        if index == self.workspace.active {
            self.focus_editor = true;
            return;
        }
        self.navigation_mark();
        self.workspace.active = index;
        self.navigation_mark();
        self.changed();
        self.focus_editor = true;
    }
    /// Keep the recently used order current. While Ctrl is held after Ctrl+Tab
    /// the order stays put, so repeated presses walk further back; releasing
    /// Ctrl makes the chosen tab the most recent.
    pub(super) fn track_recent_tabs(&mut self, ctx: &egui::Context) {
        self.sync_groups();
        let control =
            ctx.input(|i| i.modifiers.ctrl || (!cfg!(target_os = "macos") && i.modifiers.command));
        if self.tab_cycle.step.is_some() && !control {
            self.tab_cycle.step = None;
        }
        let open: Vec<u64> = self.workspace.open.iter().map(|b| b.view.id).collect();
        let open_ids: std::collections::HashSet<_> = open.iter().copied().collect();
        // Caches for closed files go too.
        self.fold_cache.retain(|view| open_ids.contains(&view));
        self.spell.forget_closed(&open_ids);
        let cycle = &mut self.tab_cycle;
        let mut seen = std::collections::HashSet::with_capacity(open.len());
        cycle
            .recent
            .retain(|id| open_ids.contains(id) && seen.insert(*id));
        for id in &open {
            if seen.insert(*id) {
                cycle.recent.push(*id);
            }
        }
        let current = self.workspace.open[self.workspace.active].view.id;
        if cycle.step.is_none() && cycle.recent.first() != Some(&current) {
            cycle.recent.retain(|id| *id != current);
            cycle.recent.insert(0, current);
        }
    }
    /// Ctrl+Tab: the next tab back in recently used order.
    pub(super) fn cycle_recent(&mut self, back: bool) {
        self.sync_groups();
        let local = self.group_tab_ids(self.panes.focused);
        if self.tab_cycle.step.is_none() {
            let active = self.active().view.id;
            self.tab_cycle.recent.retain(|id| *id != active);
            self.tab_cycle.recent.insert(0, active);
        }
        let recent: Vec<_> = self
            .tab_cycle
            .recent
            .iter()
            .copied()
            .filter(|id| local.contains(id))
            .collect();
        let count = recent.len();
        if count < 2 {
            return;
        }
        let step = self.tab_cycle.step.unwrap_or(0);
        let step = if back {
            (step + count - 1) % count
        } else {
            (step + 1) % count
        };
        self.tab_cycle.step = Some(step);
        let id = recent[step];
        if let Some(index) = self.workspace.open.iter().position(|b| b.view.id == id) {
            self.select_tab(index);
        }
    }
    /// Ctrl+PageDown / Ctrl+PageUp: the next or previous tab in the tab strip.
    pub(super) fn step_tab(&mut self, ctx: &egui::Context, forward: bool) {
        use super::pdf_viewer::TabTarget;
        self.sync_groups();
        let group = self.panes.focused_id();
        let ids = self.group_tab_ids(self.panes.focused);
        let tabs: Vec<_> = ids
            .into_iter()
            .map(TabTarget::Text)
            .chain(self.pdf_tabs.group_targets(group))
            .collect();
        if tabs.is_empty() {
            return;
        }
        let active = tabs
            .iter()
            .position(|target| *target == self.tab_target())
            .unwrap_or(0);
        match tabs[(active + if forward { 1 } else { tabs.len() - 1 }) % tabs.len()] {
            TabTarget::Text(id) => {
                if let Some(index) = self
                    .workspace
                    .open
                    .iter()
                    .position(|buffer| buffer.view.id == id)
                {
                    self.select_tab(index);
                }
            }
            TabTarget::Pdf(id) => {
                self.pdf_tabs.select_pdf(group, id);
                self.focus_pdf(ctx);
            }
        }
    }
    pub(super) fn select_tab_position(&mut self, position: usize) {
        self.sync_groups();
        if let Some(id) = self.group_tab_ids(self.panes.focused).get(position) {
            if let Some(index) = self.workspace.open.iter().position(|b| b.view.id == *id) {
                self.select_tab(index);
            }
        }
    }
    pub(super) fn tab_shortcuts(&mut self, ctx: &egui::Context) {
        self.dispatch_all_defaults(
            ctx,
            &[
                Command::RecentTabBack,
                Command::RecentTab,
                Command::NextTab,
                Command::PreviousTab,
                Command::Tab1,
                Command::Tab2,
                Command::Tab3,
                Command::Tab4,
                Command::Tab5,
                Command::Tab6,
                Command::Tab7,
                Command::Tab8,
                Command::Tab9,
            ],
        );
    }
}
