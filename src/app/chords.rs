//! Two-key shortcuts such as Ctrl+K, Ctrl+D, as in Sublime Text.
use super::*;
use egui::KeyboardShortcut;
use quality::BindingCommand;
use std::sync::LazyLock;

static DEFAULT_CHORDS: LazyLock<Vec<(Command, KeyboardShortcut, KeyboardShortcut)>> =
    LazyLock::new(|| {
        Command::ALL
            .iter()
            .flat_map(|&command| {
                command
                    .default_shortcuts()
                    .iter()
                    .filter_map(move |keys| match keys.as_slice() {
                        [first, second] => Some((command, *first, *second)),
                        _ => None,
                    })
            })
            .collect()
    });

/// A shortcut of one key or a two-key chord, as written in keybindings.json.
pub(super) fn parse(value: &str) -> Result<Vec<KeyboardShortcut>, String> {
    if value.trim().is_empty() {
        return Ok(vec![]);
    }
    let keys = value
        .replace("+,", "+Comma")
        .replace("++", "+Plus")
        .split(',')
        .map(|part| {
            quality_windows::shortcut(part)?.ok_or_else(|| format!("Invalid shortcut: {value}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if keys.len() > 2 {
        return Err(format!("Shortcuts have at most two keys: {value}"));
    }
    Ok(keys)
}

/// Physical modifier events can arrive separately between shortcut strokes.
pub(super) fn pressed(ctx: &egui::Context) -> Option<(Key, Modifiers)> {
    ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Key {
                key:
                    Key::ControlLeft
                    | Key::ControlRight
                    | Key::ShiftLeft
                    | Key::ShiftRight
                    | Key::AltLeft
                    | Key::AltRight
                    | Key::SuperLeft
                    | Key::SuperRight,
                ..
            } => None,
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } => Some((*key, *modifiers)),
            _ => None,
        })
    })
}

fn matches(shortcut: &KeyboardShortcut, key: Key, modifiers: Modifiers) -> bool {
    shortcut.logical_key == key && modifiers.matches_exact(shortcut.modifiers)
}

fn consume_keys(ctx: &egui::Context) {
    ctx.input_mut(|i| {
        i.events
            .retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)))
    });
}

impl HeditApp {
    /// Every active chord: user bindings, then defaults not overridden.
    fn chords(
        &self,
        ctx: &egui::Context,
    ) -> Vec<(BindingCommand, KeyboardShortcut, KeyboardShortcut)> {
        let editor_focused =
            !self.preferences_open && ctx.memory(|m| m.has_focus(self.editor_id()));
        let bindings = self.configured_bindings();
        let user = bindings
            .iter()
            .filter(|resolved| self.configured_shortcut_enabled(&resolved.binding, editor_focused))
            .filter_map(|resolved| match resolved.keys.as_slice() {
                [first, second] => Some((resolved.binding.command.clone(), *first, *second)),
                _ => None,
            });
        let defaults = DEFAULT_CHORDS
            .iter()
            .filter(|(command, _, _)| {
                !self.overridden(*command) && self.binding_context_allows(*command)
            })
            .map(|&(command, first, second)| (command.into(), first, second));
        user.chain(defaults).collect()
    }
    /// Start or finish a chord. Returns true when the keys were used, so no
    /// other shortcut sees them.
    pub(super) fn handle_chords(&mut self, ctx: &egui::Context) -> bool {
        let Some((key, modifiers)) = pressed(ctx) else {
            return false;
        };
        let label = |s: &KeyboardShortcut| ctx.format_shortcut(s);
        if let Some(first) = self.chord.take() {
            consume_keys(ctx);
            self.focus_editor = true;
            if key == Key::Escape && modifiers.is_none() {
                self.notice = "Shortcut cancelled.".into();
                return true;
            }
            let found = self
                .chords(ctx)
                .into_iter()
                .find(|(_, a, b)| *a == first && matches(b, key, modifiers));
            match found {
                Some((command, _, _)) => {
                    self.notice.clear();
                    self.execute_binding(ctx, command);
                }
                None => {
                    self.notice = format!(
                        "{} is not followed by that key in any shortcut.",
                        label(&first)
                    );
                }
            }
            return true;
        }
        let first = self
            .chords(ctx)
            .into_iter()
            .map(|(_, a, _)| a)
            .find(|a| matches(a, key, modifiers));
        if let Some(first) = first {
            consume_keys(ctx);
            self.notice = format!("{} was pressed. Waiting for the second key…", label(&first));
            self.chord = Some(first);
            return true;
        }
        false
    }
}
