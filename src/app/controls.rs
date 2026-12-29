//! Standard buttons shared by panels and dialogs, so closing, confirming and
//! cancelling look and behave the same everywhere.
use super::*;

/// Keep secondary labels readable on the workbench, including custom themes.
pub(super) fn readable_text(
    theme: &Theme,
    preferred: hedit::theme::Rgb,
    background: hedit::theme::Rgb,
) -> egui::Color32 {
    let black = hedit::theme::Rgb::new(0, 0, 0);
    let white = hedit::theme::Rgb::new(255, 255, 255);
    [preferred, theme.text]
        .into_iter()
        .find(|color| Theme::contrast(*color, background) >= 4.5)
        .unwrap_or_else(|| {
            if Theme::contrast(white, background) >= Theme::contrast(black, background) {
                white
            } else {
                black
            }
        })
        .color()
}

pub(super) fn focus_outline(ui: &egui::Ui, response: &egui::Response) {
    if response.has_focus() && ui.is_rect_visible(response.rect) {
        ui.painter().rect_stroke(
            response.rect.shrink(1.0),
            ui.visuals().widgets.active.corner_radius,
            egui::Stroke::new(1.0, ui.visuals().widgets.active.bg_stroke.color),
            egui::StrokeKind::Inside,
        );
    }
}

pub(super) fn scrollable_menu(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    let used = ui.next_widget_position().y - ui.min_rect().top();
    let margins = egui::Frame::popup(ui.style()).total_margin().sum().y;
    let height = (ui.ctx().content_rect().height() - used - margins).max(0.0);
    egui::ScrollArea::vertical()
        .max_height(height)
        // Popups start from their previous size. Let the menu fit its current contents.
        .min_scrolled_height(height)
        .auto_shrink([true, true])
        .show(ui, contents);
}

pub(super) const TIP_LABEL: &str = "Leave a tip on Ko-fi";
pub(super) const TIP_URL: &str = "https://ko-fi.com/melashri";

/// Name the modal layer itself so the reader announces it before its controls.
pub(super) fn name_dialog(ui: &egui::Ui, title: &str) {
    ui.ctx().accesskit_node_builder(ui.layer_id().id, |node| {
        node.set_label(title);
        node.set_modal();
    });
}

pub(super) fn dialog_heading(ui: &mut egui::Ui, title: &str) {
    name_dialog(ui, title);
    ui.heading(title);
}

pub(super) fn command_review<T>(
    ctx: &egui::Context,
    title: &str,
    location: Option<&str>,
    command: &str,
    buttons: impl FnOnce(&mut egui::Ui) -> T,
) -> egui::ModalResponse<T> {
    let visible = |text: &str, multiline: bool| {
        let mut output = String::new();
        for ch in text.chars() {
            if !(multiline && ch == '\n')
                && (ch.is_control()
                    || matches!(ch, '\u{61c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
            {
                output.extend(ch.escape_unicode());
            } else {
                output.push(ch);
            }
        }
        output
    };
    egui::Modal::new(egui::Id::unique("command-review")).show(ctx, |ui| {
        ui.set_width((ctx.viewport_rect().width() - 40.0).clamp(0.0, 550.0));
        egui::ScrollArea::vertical()
            .max_height((ctx.viewport_rect().height() * 0.55).min(260.0))
            .show(ui, |ui| {
                dialog_heading(ui, &visible(title, false));
                if let Some(location) = location {
                    ui.label("Working directory");
                    ui.add(
                        egui::Label::new(visible(location, false))
                            .wrap()
                            .selectable(true),
                    );
                }
                ui.label("Command");
                ui.add(
                    egui::Label::new(RichText::new(visible(command, true)).monospace())
                        .wrap()
                        .selectable(true),
                );
            });
        ui.horizontal_wrapped(buttons).inner
    })
}

/// A font-independent split-pane icon that remains available when the sidebar
/// is hidden. Use a regular button for keyboard activation and focus feedback.
pub(super) fn sidebar_button(
    ui: &mut egui::Ui,
    _theme: &Theme,
    shown: bool,
    shortcut: &str,
) -> egui::Response {
    use hedit::icons::{self, Icon};
    let label = if shown {
        "Hide sidebar"
    } else {
        "Show sidebar"
    };
    icons::toggle(
        ui,
        if shown {
            Icon::Sidebar
        } else {
            Icon::SidebarOff
        },
        label,
        shown,
    )
    .on_hover_text(format!("{label} · {shortcut}"))
}

pub(super) fn sidebar_frame(theme: &Theme) -> egui::Frame {
    egui::Frame::new()
        .fill(theme.sidebar_background().color())
        .corner_radius(14)
        .outer_margin(egui::Margin {
            left: 3,
            right: 6,
            ..Default::default()
        })
        .inner_margin(egui::Margin::symmetric(6, 8))
}

pub(super) fn sidebar_header(
    ui: &mut egui::Ui,
    title: Option<&str>,
    actions: impl FnOnce(&mut egui::Ui),
) {
    let metrics = hedit::ui_style::Metrics::for_ui(ui);
    egui::containers::Sides::new()
        .height(metrics.control)
        .shrink_left()
        .truncate()
        .show(
            ui,
            |ui| {
                if let Some(title) = title {
                    ui.strong(title);
                }
            },
            actions,
        );
    ui.add_space(metrics.padding);
}

/// The same workspace selector in Files and Source Control. Labels stay visible
/// in a narrow sidebar, and the entire segment is a keyboard-accessible target.
pub(super) fn workspace_switcher(
    ui: &mut egui::Ui,
    theme: &Theme,
    selected: Option<bool>,
    source_control_enabled: bool,
    shortcut: &str,
) -> Option<bool> {
    use hedit::icons::Icon;
    let m = hedit::ui_style::Metrics::for_ui(ui);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), m.toolbar),
        egui::Sense::hover(),
    );
    let width = |text: &str| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap(
                text.into(),
                FontId::proportional(m.font),
                theme.text.color(),
            )
            .size()
            .x
        })
    };
    let file_width = width("Files");
    let source_label = if rect.width() >= file_width + width("Source Control") + 32.0 {
        "Source Control"
    } else {
        "Git"
    };
    let show_icons = rect.width() >= file_width + width(source_label) + 32.0 + 44.0;
    let first_width =
        (file_width + 16.0 + if show_icons { 22.0 } else { 0.0 }).min(rect.width() * 0.6);
    let split = rect.left() + first_width;
    let mut changed = None;
    for (source, label, icon, part) in [
        (
            false,
            "Files",
            Icon::Files,
            egui::Rect::from_min_max(rect.min, egui::pos2(split, rect.bottom())),
        ),
        (
            true,
            source_label,
            Icon::SourceControl,
            egui::Rect::from_min_max(egui::pos2(split, rect.top()), rect.max),
        ),
    ] {
        let enabled = ui.is_enabled() && (!source || source_control_enabled);
        let response = ui.add_enabled(enabled, |ui: &mut egui::Ui| {
            ui.interact(
                part,
                ui.scope_id().with(("workspace-mode", source)),
                egui::Sense::click(),
            )
        });
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::Role::ListItem,
                enabled,
                selected == Some(source),
                label,
            )
        });
        let active = selected == Some(source);
        if response.hovered() {
            let hover = ui.visuals().widgets.hovered;
            ui.painter()
                .rect_filled(part, hover.corner_radius, hover.weak_bg_fill);
        }
        if active {
            ui.painter().rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(part.left() + 6.0, part.bottom() - 2.0),
                    egui::pos2(part.right() - 6.0, part.bottom()),
                ),
                0.0,
                theme.accent.color(),
            );
        }
        focus_outline(ui, &response);
        let color = if !enabled {
            theme.muted.color().gamma_multiply(0.5)
        } else if active {
            theme.text.color()
        } else {
            theme.muted.color()
        };
        let show_icon = show_icons;
        let left = part.left() + 8.0;
        if show_icon {
            icon.paint(
                ui,
                egui::Rect::from_center_size(
                    egui::pos2(left + 8.0, part.center().y),
                    egui::vec2(16.0, 16.0),
                ),
                color,
            );
        }
        let text_left = left + if show_icon { 22.0 } else { 0.0 };
        let galley = egui::WidgetText::from(RichText::new(label).size(m.font)).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (part.right() - text_left - 6.0).max(0.0),
            egui::TextStyle::Button,
        );
        ui.painter()
            .with_clip_rect(part.intersect(ui.clip_rect()))
            .galley(
                egui::pos2(text_left, part.center().y - galley.size().y / 2.0),
                galley,
                color,
            );
        if response.clicked() {
            changed = Some(source);
        }
        response.on_hover_text(format!("{label} · {shortcut}"));
    }
    changed
}

/// A shared panel heading and explanation.
pub(super) fn info_header(
    ui: &mut egui::Ui,
    theme: &Theme,
    title: &str,
    subtitle: &str,
    loading: bool,
) {
    ui.horizontal(|ui| {
        brand::paint(ui, 48.0, theme.accent.color(), theme.muted.color());
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.label(
                RichText::new(title)
                    .size(hedit::ui_style::Metrics::for_ui(ui).font + 5.0)
                    .strong(),
            );
            ui.label(RichText::new(subtitle).small().color(theme.muted.color()));
        });
        if loading {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spinner();
            });
        }
    });
}

pub(super) const ACTION_WIDTH: f32 = 72.0;

/// Space to reserve alongside a flexible input field.
pub(super) fn action_width(ui: &egui::Ui, label: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, ui.visuals().text_color());
    ACTION_WIDTH.max(text.size().x.ceil() + 2.0 * ui.spacing().button_padding.x)
}

fn action_button<'a>(label: impl egui::IntoAtoms<'a>) -> egui::Button<'a> {
    // egui supplies the height from the current workbench density.
    egui::Button::new(label).min_size(egui::vec2(ACTION_WIDTH, 0.0))
}

// Styling uses a child UI, which cannot wrap back to its parent's left edge.
// Start the new row before entering that scope.
pub(super) fn wrap_action(ui: &mut egui::Ui, label: &str) {
    if ui.layout().is_horizontal() && ui.layout().main_wrap() {
        let remaining = ui.available_size_before_wrap().x;
        if remaining < ui.available_width() && remaining < action_width(ui, label) {
            ui.end_row();
        }
    }
}

/// Inline actions should fit the row without losing keyboard focus feedback.
pub(super) fn compact_button(
    ui: &mut egui::Ui,
    label: impl Into<egui::WidgetText>,
) -> egui::Response {
    compact_button_enabled(ui, label, true)
}

pub(super) fn compact_button_enabled(
    ui: &mut egui::Ui,
    label: impl Into<egui::WidgetText>,
    enabled: bool,
) -> egui::Response {
    let response = ui.add_enabled(enabled, egui::Button::new(label.into()).small());
    focus_outline(ui, &response);
    response
}

pub(super) fn secondary_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    neutral_button(ui, label, enabled, true)
}

pub(super) fn cancel_button(ui: &mut egui::Ui) -> egui::Response {
    neutral_button(ui, "Cancel", true, false)
}

fn neutral_button(ui: &mut egui::Ui, label: &str, enabled: bool, outlined: bool) -> egui::Response {
    wrap_action(ui, label);
    // Keep the same scope as a primary action when emphasis changes.
    ui.add_enabled_ui(enabled, |ui| {
        let style = ui.ctx().global_style();
        let widgets = &mut ui.visuals_mut().widgets;
        // A popup can have a flat menu style. Explicit actions still get a frame.
        *widgets = style.visuals.widgets.clone();
        widgets.noninteractive.weak_bg_fill = egui::Color32::TRANSPARENT;
        widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
        widgets.active.weak_bg_fill = widgets.hovered.weak_bg_fill;
        let button = action_button(label).frame(true);
        let response = ui.add(if outlined {
            button
        } else {
            button.stroke(egui::Stroke::NONE)
        });
        focus_outline(ui, &response);
        response
    })
    .inner
}

pub(super) fn destructive_button(
    ui: &mut egui::Ui,
    theme: &Theme,
    label: &str,
    enabled: bool,
) -> egui::Response {
    wrap_action(ui, label);
    destructive_action(ui, theme, action_button(label), enabled)
}

pub(super) fn destructive_menu_item(
    ui: &mut egui::Ui,
    theme: &Theme,
    label: &str,
    enabled: bool,
) -> egui::Response {
    destructive_action(ui, theme, egui::Button::new(label).truncate(), enabled)
}

fn destructive_action(
    ui: &mut egui::Ui,
    theme: &Theme,
    button: egui::Button<'_>,
    enabled: bool,
) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        if ui.is_enabled() {
            let error = if Theme::contrast(theme.error, theme.surface) < 1.5 {
                if theme.dark {
                    Theme::default().error
                } else {
                    Theme::paper().error
                }
            } else {
                theme.error
            };
            let visuals = ui.visuals_mut();
            visuals.override_text_color = None;
            let widgets = &mut visuals.widgets;
            for (state, mix) in [
                (&mut widgets.inactive, 0.15),
                (&mut widgets.hovered, 0.23),
                (&mut widgets.active, 0.30),
            ] {
                let fill = theme.surface.color().lerp_to_gamma(error.color(), mix);
                let background = rgb(fill);
                let text = readable_text(theme, error, background);
                let border = if Theme::contrast(error, background) >= 1.5 {
                    error.color()
                } else {
                    text
                };
                state.weak_bg_fill = fill;
                state.bg_stroke = egui::Stroke::new(1.0, border);
                state.fg_stroke.color = text;
            }
        }
        let response = ui.add(button.frame(true));
        focus_outline(ui, &response);
        response
    })
    .inner
}

pub(super) fn primary_button(
    ui: &mut egui::Ui,
    theme: &Theme,
    label: &str,
    enabled: bool,
) -> egui::Response {
    wrap_action(ui, label);
    primary_action(ui, theme, enabled, |_, color| {
        action_button(RichText::new(label).color(color))
    })
}

/// Custom content, such as a split button, uses the same contrast and states.
pub(super) fn primary_action<'a>(
    ui: &mut egui::Ui,
    theme: &Theme,
    enabled: bool,
    content: impl FnOnce(&egui::Ui, egui::Color32) -> egui::Button<'a>,
) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        let text = if ui.is_enabled() {
            theme.accent_text()
        } else {
            theme.muted
        };
        let button = content(ui, text.color()).frame(true);
        if !ui.is_enabled() {
            return ui.add(button.fill(theme.elevated.color()));
        }

        // Keep the label stable, even for custom accents near the contrast limit.
        let accent = theme.accent.color();
        let mut pressed = accent.lerp_to_gamma(text.color(), 0.18);
        if Theme::contrast(text, rgb(pressed)) < 4.5 {
            let opposite = if text.color() == egui::Color32::WHITE {
                egui::Color32::BLACK
            } else {
                egui::Color32::WHITE
            };
            pressed = accent.lerp_to_gamma(opposite, 0.18);
        }
        let widgets = &mut ui.visuals_mut().widgets;
        for (state, fill) in [
            (&mut widgets.inactive, accent),
            (&mut widgets.hovered, accent.lerp_to_gamma(pressed, 0.5)),
            (&mut widgets.active, pressed),
        ] {
            state.weak_bg_fill = fill;
            state.bg_stroke = if Theme::contrast(rgb(fill), theme.surface) < 1.3
                || Theme::contrast(rgb(fill), theme.sidebar_background()) < 1.3
            {
                egui::Stroke::new(1.0, text.color())
            } else {
                egui::Stroke::NONE
            };
        }
        let response = ui.add(button);
        if response.has_focus() {
            ui.painter().rect_stroke(
                response.rect.shrink(2.0),
                ui.visuals().widgets.active.corner_radius,
                egui::Stroke::new(1.0, text.color()),
                egui::StrokeKind::Inside,
            );
        }
        response
    })
    .inner
}

fn rgb(color: egui::Color32) -> hedit::theme::Rgb {
    hedit::theme::Rgb::new(color.r(), color.g(), color.b())
}

/// The close button for panels, bars and banners: an × drawn like the one in
/// window title bars, highlighted on hover.
pub(super) fn close_button(ui: &mut egui::Ui, hint: &str) -> egui::Response {
    close_control(ui, hint, false)
}

/// Keep the dirty marker and close icon in the same hit target, without moving
/// the title when hovering an unsaved tab.
pub(super) fn tab_close_button(ui: &mut egui::Ui, dirty: bool, label: &str) -> egui::Response {
    close_control(ui, label, dirty)
}

fn close_control(ui: &mut egui::Ui, hint: &str, dirty: bool) -> egui::Response {
    let side = hedit::ui_style::Metrics::for_ui(ui).control;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), hint));
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&response);
        if response.hovered() || response.has_focus() {
            ui.painter()
                .rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
        }
        focus_outline(ui, &response);
        let cross = egui::Rect::from_center_size(rect.center(), egui::vec2(16.0, 16.0));
        let color = if response.hovered() || response.has_focus() {
            visuals.fg_stroke.color
        } else {
            ui.visuals().weak_text_color()
        };
        if dirty && !response.hovered() && !response.has_focus() {
            ui.painter().circle_filled(rect.center(), 3.0, color);
        } else {
            hedit::icons::Icon::Close.paint(ui, cross, color);
        }
    }
    response
        .on_hover_cursor(egui::CursorIcon::Default)
        .on_hover_text(hint)
}

/// What the buttons at the foot of a dialog asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Choice {
    #[default]
    None,
    Confirm,
    Cancel,
}

/// A review starts on Cancel. Only an explicit confirmation or an approved
/// shortcut from the caller may proceed.
pub(super) fn review_buttons(
    ui: &mut egui::Ui,
    first: bool,
    submit: bool,
    confirm: impl FnOnce(&mut egui::Ui) -> egui::Response,
) -> Choice {
    ui.horizontal_wrapped(|ui| {
        let cancel = cancel_button(ui);
        if first {
            cancel.request_focus();
        }
        let action = confirm(ui);
        if cancel.clicked() {
            Choice::Cancel
        } else if action.clicked() || (action.enabled() && submit) {
            Choice::Confirm
        } else {
            Choice::None
        }
    })
    .inner
}

/// The row at the foot of a dialog, aligned right: Cancel, then the default
/// action, highlighted, last, as on macOS and GNOME. Pressing Enter in the
/// dialog's field (`enter`) confirms too, when the action is enabled.
pub(super) fn dialog_buttons(
    ui: &mut egui::Ui,
    theme: &Theme,
    confirm: &str,
    enabled: bool,
    enter: bool,
) -> Choice {
    dialog_buttons_with(ui, enter, |ui| primary_button(ui, theme, confirm, enabled))
}

pub(super) fn dialog_buttons_with(
    ui: &mut egui::Ui,
    enter: bool,
    confirm: impl FnOnce(&mut egui::Ui) -> egui::Response,
) -> Choice {
    let mut choice = Choice::None;
    ui.add_space(4.0);
    // Inside a horizontal strip, so the right-aligned row keeps one line's height.
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let confirm = confirm(ui).on_hover_text("Enter");
            if confirm.clicked() || (confirm.enabled() && enter) {
                choice = Choice::Confirm;
            }
            if cancel_button(ui).on_hover_text("Esc").clicked() {
                choice = Choice::Cancel;
            }
        })
    });
    choice
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_workbench_text_uses_a_readable_foreground_on_the_actual_surface() {
        for theme in [
            Theme::default(),
            Theme::paper(),
            hedit::theme::builtin("Monokai").unwrap(),
        ] {
            for background in [theme.panel, theme.selection, theme.accent] {
                let color = readable_text(&theme, theme.muted, background);
                assert!(
                    Theme::contrast(
                        hedit::theme::Rgb::new(color.r(), color.g(), color.b()),
                        background
                    ) >= 4.5
                );
            }
        }
    }

    fn run(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        mut add: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 200.0),
            )),
            events,
            ..Default::default()
        };
        crate::app::tests::run_pass(ctx, input, |ctx| {
            egui::CentralPanel::default().show_in_context(ctx, |ui| add(ui));
        })
    }

    #[test]
    fn compact_actions_keep_focus_geometry_and_respect_disabled_state() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let draw = |enabled, events| {
            let mut action = None;
            let output = run(&ctx, events, |ui| {
                action = Some(compact_button_enabled(ui, "Retry", enabled));
            });
            (action.unwrap(), output)
        };
        let (idle, _) = draw(true, vec![]);
        idle.request_focus();
        let (focused, output) = draw(true, vec![]);
        assert!(focused.has_focus());
        assert_eq!(focused.rect, idle.rect);
        assert!(output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::Shape::Rect(r)
            if r.rect == focused.rect.shrink(1.0) && r.stroke.width > 0.0)));
        let enter = || vec![crate::app::tests::key(Key::Enter, Modifiers::NONE)];
        assert!(draw(true, enter()).0.clicked());
        draw(false, vec![]);
        let (disabled, output) = draw(false, enter());
        assert!(!disabled.clicked());
        assert_eq!(disabled.rect, idle.rect);
        assert!(output
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| node.is_disabled() && node.label() == Some("Retry")));
    }

    #[test]
    fn command_review_bounds_long_text_and_names_the_modal() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let theme = Theme::default();
        theme.apply(&ctx);
        hedit::ui_style::apply(&ctx, 20.0, hedit::ui_style::Density::Comfortable);
        let title = "Long command ".repeat(26);
        let size = egui::vec2(440.0, 360.0);
        let draw = || {
            crate::app::tests::run_pass(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ctx| {
                    command_review(
                        ctx,
                        &title,
                        Some("/tmp"),
                        &"echo hello\n".repeat(100),
                        |ui| {
                            primary_button(ui, &theme, "Run task", false);
                            secondary_button(ui, "Trust SSH workspace…", true);
                            cancel_button(ui);
                        },
                    );
                },
            )
        };
        for _ in 0..3 {
            draw();
        }
        let output = draw();
        for label in ["Run task", "Trust SSH workspace…", "Cancel"] {
            assert!(
                output
                    .shapes
                    .iter()
                    .any(
                        |s| crate::app::tests::text_rect(&s.shape, label).is_some_and(|r| s
                            .clip_rect
                            .contains_rect(r)
                            && r.right() <= size.x
                            && r.bottom() <= size.y)
                    ),
                "clipped {label}"
            );
        }
        let tree = output.platform_output.accesskit_update.unwrap();
        assert!(tree
            .nodes
            .iter()
            .any(|(_, node)| node.is_modal() && node.label() == Some(&title)));
        assert!(tree
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Run task") && node.is_disabled()));
    }

    #[test]
    fn primary_button_changes_fill_without_moving_or_restyling_its_neighbors() {
        let ctx = egui::Context::default();
        let theme = Theme::default();
        theme.apply(&ctx);
        let draw = |events| {
            let mut response = None;
            let output = run(&ctx, events, |ui| {
                let before = ui.visuals().widgets.clone();
                response = Some(primary_button(ui, &theme, "Save", true));
                assert_eq!(ui.visuals().widgets, before);
            });
            let response = response.unwrap();
            let fill = output
                .shapes
                .iter()
                .rev()
                .find_map(|s| match &s.shape {
                    egui::Shape::Rect(r)
                        if r.rect.contains(response.rect.center()) && r.fill.is_opaque() =>
                    {
                        Some(r.fill)
                    }
                    _ => None,
                })
                .unwrap();
            (response.rect, fill)
        };
        let (rect, idle) = draw(vec![]);
        assert_eq!(idle, theme.accent.color());
        let pos = rect.center();
        let (hover_rect, hover) = draw(vec![egui::Event::PointerMoved(pos)]);
        let (pressed_rect, pressed) = draw(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        assert_eq!(rect, hover_rect);
        assert_eq!(rect, pressed_rect);
        assert_ne!(idle, hover);
        assert_ne!(hover, pressed);
        assert_ne!(idle, pressed);
    }

    #[test]
    fn popup_action_roles_stay_distinct_across_themes_and_pointer_states() {
        let mut custom = Theme::default();
        custom.accent = custom.surface;
        custom.error = custom.surface;
        for theme in hedit::theme::builtins().iter().chain([&custom]) {
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            let draw = |events| {
                let mut buttons = None;
                let out = run(&ctx, events, |ui| {
                    // Some popups start from a flat menu style.
                    ui.visuals_mut().button_frame = false;
                    buttons = Some([
                        primary_button(ui, theme, "Save", true),
                        secondary_button(ui, "Save as", true),
                        destructive_button(ui, theme, "Discard", true),
                        cancel_button(ui),
                        destructive_menu_item(ui, theme, "Trash", true),
                    ]);
                });
                let buttons = buttons.unwrap();
                let frames = buttons.each_ref().map(|button| {
                    out.shapes
                        .iter()
                        .find_map(|s| match &s.shape {
                            egui::Shape::Rect(r)
                                if r.rect.center().distance(button.rect.center()) < 0.1
                                    && (r.rect.size() - button.rect.size()).length() < 1.0 =>
                            {
                                Some((r.fill, r.stroke))
                            }
                            _ => None,
                        })
                        .unwrap_or((egui::Color32::TRANSPARENT, egui::Stroke::NONE))
                });
                let warning_text = out
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(text) if text.galley.text() == "Discard" => {
                            let color = text.galley.job.sections[0].format.color;
                            Some(text.override_text_color.unwrap_or(
                                if color == egui::Color32::PLACEHOLDER {
                                    text.fallback_color
                                } else {
                                    color
                                },
                            ))
                        }
                        _ => None,
                    })
                    .unwrap();
                assert!(
                    Theme::contrast(rgb(warning_text), rgb(frames[2].0)) >= 4.5,
                    "{}",
                    theme.name
                );
                (buttons.map(|button| button.rect), frames)
            };
            let (rects, idle) = draw(vec![]);
            let [save, alternate, discard, cancel, trash] = idle;
            assert_eq!(save.0, theme.accent.color(), "{}", theme.name);
            assert_eq!(alternate.0, egui::Color32::TRANSPARENT, "{}", theme.name);
            assert!(alternate.1.width > 0.0, "{}", theme.name);
            assert!(
                discard.0.is_opaque() && discard.1.width > 0.0,
                "{}",
                theme.name
            );
            assert_ne!(save, discard, "{}", theme.name);
            assert_eq!(cancel, (egui::Color32::TRANSPARENT, egui::Stroke::NONE));
            assert_eq!(trash, discard, "{}", theme.name);
            assert!(rects[4].width() < rects[2].width(), "{}", theme.name);
            if theme.accent == theme.surface {
                assert!(save.1.width > 0.0, "{}", theme.name);
            }

            let pos = rects[2].center();
            let (hover_rects, hover) = draw(vec![egui::Event::PointerMoved(pos)]);
            let (pressed_rects, pressed) = draw(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }]);
            assert_eq!(rects, hover_rects);
            assert_eq!(rects, pressed_rects);
            for frame in [hover[2], pressed[2]] {
                assert!(frame.0.is_opaque() && frame.1.width > 0.0, "{}", theme.name);
            }
            assert_ne!(discard.0, hover[2].0, "{}", theme.name);
            assert_ne!(hover[2].0, pressed[2].0, "{}", theme.name);
        }
    }

    #[test]
    fn close_button_is_a_small_square_that_clicks() {
        let ctx = egui::Context::default();
        let mut rect = egui::Rect::NOTHING;
        run(&ctx, vec![], |ui| rect = close_button(ui, "Close").rect);
        assert_eq!(rect.width(), rect.height());
        assert!(
            rect.width() >= 22.0,
            "close targets must stay large enough to hit"
        );
        let pos = rect.center();
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut clicked = false;
        for events in [
            vec![egui::Event::PointerMoved(pos), button(true)],
            vec![button(false)],
        ] {
            run(&ctx, events, |ui| {
                clicked |= close_button(ui, "Close").clicked()
            });
        }
        assert!(clicked);
    }

    #[test]
    fn dirty_tab_marker_becomes_a_large_cross_on_hover_without_resizing() {
        let ctx = egui::Context::default();
        let mut rect = egui::Rect::NOTHING;
        let output = run(&ctx, vec![], |ui| {
            rect = tab_close_button(ui, true, "Close tab").rect;
        });
        let original = rect;
        assert!(
            output.shapes.iter().any(|s| matches!(&s.shape,
            egui::Shape::Circle(circle) if circle.center == rect.center() && circle.radius == 3.0))
        );
        let output = run(&ctx, vec![egui::Event::PointerMoved(rect.center())], |ui| {
            let response = tab_close_button(ui, true, "Close tab");
            assert_eq!(response.rect, original);
            assert!(response.hovered());
        });
        assert!(!output.shapes.iter().any(|s| matches!(&s.shape,
            egui::Shape::Circle(circle) if circle.center == rect.center())));
        assert!(output.shapes.iter().any(|s| matches!(&s.shape,
            egui::Shape::Mesh(mesh) if hedit::icons::Icon::Close.matches_texture(&ctx,mesh.texture_id)
                && original.contains_rect(mesh.calc_bounds()))));
    }

    #[test]
    fn enter_confirms_only_an_enabled_action() {
        let ctx = egui::Context::default();
        let theme = hedit::theme::builtins()[0].clone();
        for (enabled, expected) in [(false, Choice::None), (true, Choice::Confirm)] {
            let mut choice = Choice::None;
            run(&ctx, vec![], |ui| {
                choice = dialog_buttons(ui, &theme, "Create", enabled, true);
            });
            assert_eq!(choice, expected);
        }
    }
}
