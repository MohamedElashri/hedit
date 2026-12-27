//! Pointer and keyboard regression tests for the workbench.
use super::tests::{click_at, finish_app_job, frame_size, key, text_rect};
use super::*;

const SIZE: egui::Vec2 = egui::vec2(720.0, 480.0);

fn app() -> (tempfile::TempDir, egui::Context, HeditApp) {
    let directory = tempfile::tempdir().unwrap();
    let (workspace, _) = Workspace::restore(directory.path().join("session")).unwrap();
    let ctx = egui::Context::default();
    let app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    (directory, ctx, app)
}

fn sidebar_toggle(ctx: &egui::Context, output: &egui::FullOutput) -> egui::Rect {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Mesh(mesh)
                if hedit::icons::Icon::Sidebar.matches_texture(ctx, mesh.texture_id)
                    || hedit::icons::Icon::SidebarOff.matches_texture(ctx, mesh.texture_id) =>
            {
                let rect = mesh.calc_bounds();
                assert!(shape.clip_rect.contains_rect(rect));
                Some(rect)
            }
            _ => None,
        })
        .expect("visible sidebar toggle")
}

#[test]
fn sidebar_button_hides_and_restores_each_workspace_without_changing_files() {
    for theme in [Theme::default(), Theme::paper()] {
        for source_control in [false, true] {
            for tabs in [false, true] {
                let (_directory, ctx, mut app) = app();
                app.set_theme(&ctx, theme.clone());
                app.settings.show_tab_bar = tabs;
                app.source_control.open = source_control;
                app.sidebar = if source_control {
                    workbench_navigation::Sidebar::SourceControl
                } else {
                    workbench_navigation::Sidebar::Files
                };
                app.workspace.open[0].page.text = "Keep this unsaved text.".into();
                app.workspace.edit(0, "").unwrap();
                for _ in 0..3 {
                    frame_size(&ctx, &mut app, vec![], SIZE);
                }
                let output = frame_size(&ctx, &mut app, vec![], SIZE);
                let toggle = sidebar_toggle(&ctx, &output);
                let file = output
                    .shapes
                    .iter()
                    .find_map(|s| text_rect(&s.shape, "File"))
                    .unwrap();
                assert!(toggle.right() < file.left());
                click_at(&ctx, &mut app, toggle.center(), SIZE);
                assert!(!app.settings.show_sidebar);
                assert_eq!(app.source_control.open, source_control);
                let output = frame_size(&ctx, &mut app, vec![], SIZE);
                assert!(!output.shapes.iter().any(|s| {
                    text_rect(
                        &s.shape,
                        if source_control {
                            "Source Control"
                        } else {
                            "Files"
                        },
                    )
                    .is_some()
                }));
                assert_eq!(sidebar_toggle(&ctx, &output), toggle);
                click_at(&ctx, &mut app, toggle.center(), SIZE);
                assert!(app.settings.show_sidebar);
                assert_eq!(app.source_control.open, source_control);
                let output = frame_size(&ctx, &mut app, vec![], SIZE);
                assert!(output.shapes.iter().any(|s| {
                    text_rect(
                        &s.shape,
                        if source_control {
                            "Source Control"
                        } else {
                            "Files"
                        },
                    )
                    .is_some()
                }));
                assert_eq!(app.active().page.text, "Keep this unsaved text.");
            }
        }
    }
}

#[test]
fn sidebar_button_restores_the_sidebar_from_distraction_free_mode() {
    for shown in [false, true] {
        let (_directory, ctx, mut app) = app();
        app.settings.show_sidebar = shown;
        app.execute(&ctx, Command::DistractionFree);
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], SIZE);
        }
        assert!(!app.command_selected(Command::Sidebar));
        let output = frame_size(&ctx, &mut app, vec![], SIZE);
        click_at(&ctx, &mut app, sidebar_toggle(&ctx, &output).center(), SIZE);
        assert!(!app.distraction_free);
        assert!(app.settings.show_sidebar);
        assert!(app.command_selected(Command::Sidebar));
    }
}

#[test]
fn narrow_local_menu_wraps_and_help_still_opens() {
    let (_directory, ctx, mut app) = app();
    app.settings.ui_font_size = 20.0;
    app.settings.ui_density = hedit::ui_style::Density::Comfortable;
    for size in [SIZE, egui::vec2(440.0, 360.0), SIZE] {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        let output = frame_size(&ctx, &mut app, vec![], size);
        let mut titles = Vec::new();
        for label in [
            "File",
            "Edit",
            "Find",
            "View",
            "Goto",
            "Project",
            "Tools",
            "Preferences",
            "Help",
        ] {
            let rect = output
                .shapes
                .iter()
                .find_map(|s| {
                    text_rect(&s.shape, label)
                        .filter(|r| screen.contains_rect(*r) && s.clip_rect.contains_rect(*r))
                })
                .unwrap_or_else(|| panic!("{label} clipped at {size:?}"));
            assert!(titles.iter().all(|other| !rect.intersects(*other)));
            titles.push(rect);
        }
        for label in ["Notifications", "Status", "Spaces: 4", "LF", "UTF-8"] {
            assert!(
                output.shapes.iter().any(|s| text_rect(&s.shape, label)
                    .is_some_and(|r| screen.contains_rect(r) && s.clip_rect.contains_rect(r))),
                "status action {label} clipped at {size:?}"
            );
        }
        if size == SIZE {
            let notifications = output
                .shapes
                .iter()
                .find_map(|s| text_rect(&s.shape, "Notifications"))
                .unwrap();
            assert!(
                size.y - notifications.center().y < 32.0,
                "wide status bar still occupies two rows: {notifications:?}"
            );
        }
        click_at(&ctx, &mut app, titles.last().unwrap().center(), size);
        frame_size(&ctx, &mut app, vec![], size);
        let menu = frame_size(&ctx, &mut app, vec![], size);
        assert!(menu
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, Command::About.label())
                .is_some_and(|r| screen.contains_rect(r) && s.clip_rect.contains_rect(r))));
        egui::Popup::close_all(&ctx);
    }
}

#[test]
fn toolbar_save_cancels_drag_out_and_switching_documents_during_a_press() {
    let (directory, ctx, mut app) = app();
    let size = egui::vec2(1280.0, 820.0);
    ctx.enable_accesskit();
    let files = ["one.txt", "two.txt"].map(|name| directory.path().join(name));
    let mut indices = vec![];
    for path in &files {
        std::fs::write(path, "original").unwrap();
        app.open(&ctx, Some(path.clone()));
        finish_app_job(&mut app, &ctx);
        let index = app.workspace.active;
        app.workspace.open[index].page.text = "unsaved".into();
        app.workspace.edit(index, "original").unwrap();
        indices.push(index);
    }
    app.set_selections(vec![hedit::advanced::Selection { anchor: 1, head: 5 }]);
    let draw = |app: &mut HeditApp, events| frame_size(&ctx, app, events, size);
    let save_id = |out: &egui::FullOutput| {
        out.platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, n)| {
                n.role() == egui::Role::Button && n.label() == Some(Command::Save.label())
            })
            .expect("accessible Save button")
            .0
    };
    draw(&mut app, vec![]);
    let output = draw(&mut app, vec![]);
    let id = save_id(&output);
    let pos = output
        .shapes
        .iter()
        .find_map(|s| text_rect(&s.shape, "Save"))
        .unwrap()
        .center();
    let pointer = |pos, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    draw(&mut app, pointer(pos, true));
    assert_eq!((app.active().view.anchor, app.active().view.head), (1, 5));
    assert!(!app.jobs.is_running());
    draw(&mut app, pointer(pos + egui::vec2(0.0, 90.0), false));
    assert!(!app.jobs.is_running());
    draw(&mut app, pointer(pos, true));
    app.select_tab(indices[0]);
    let switched = draw(&mut app, pointer(pos, false));
    assert_ne!(id, save_id(&switched));
    finish_app_job(&mut app, &ctx);
    for path in &files {
        assert_eq!(std::fs::read_to_string(path).unwrap(), "original");
    }
    app.select_tab(indices[1]);
    draw(&mut app, vec![]);
    click_at(&ctx, &mut app, pos, size);
    finish_app_job(&mut app, &ctx);
    assert_eq!(std::fs::read_to_string(&files[1]).unwrap(), "unsaved");
    assert_eq!(
        save_id(&draw(&mut app, vec![])),
        id,
        "emphasis changes must preserve identity"
    );
}

#[test]
fn narrow_ssh_menu_keeps_state_and_every_command_menu_reachable() {
    let (_directory, ctx, mut app) = app();
    app.settings.ui_font_size = 20.0;
    app.settings.ui_density = hedit::ui_style::Density::Comfortable;
    app.apply_workbench_style(&ctx);
    let host = format!("{}.example.test", "workspace-group.".repeat(12));
    let ssh = super::remote::MenuStatus {
        host: &host,
        root: "/srv/workspace",
        connected: true,
        trusted: false,
        pending: 0,
        detail: "Durable on SSH host".into(),
    };
    for size in [SIZE, egui::vec2(1280.0, 820.0)] {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let draw = |app: &mut HeditApp, events| {
            super::tests::run_pass(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    focused: true,
                    events,
                    ..Default::default()
                },
                |ctx| ctx.root_ui(|ui| app.top_menu_bar(ui, Some(&ssh))),
            )
        };
        let visible = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .find_map(|s| {
                    let rect = text_rect(&s.shape, label)?;
                    (screen.contains_rect(rect) && s.clip_rect.contains_rect(rect)).then_some(rect)
                })
                .unwrap_or_else(|| {
                    let locations = output
                        .shapes
                        .iter()
                        .filter_map(|s| Some((text_rect(&s.shape, label)?, s.clip_rect)))
                        .collect::<Vec<_>>();
                    panic!("missing visible label {label:?} at {size:?}, found {locations:?}")
                })
        };
        let click = |app: &mut HeditApp, pos| {
            for pressed in [true, false] {
                draw(
                    app,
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
        };
        draw(&mut app, vec![]);
        let output = draw(&mut app, vec![]);
        let chip = visible(&output, "SSH \u{b7} restricted");
        for title in [
            "File",
            "Edit",
            "Find",
            "View",
            "Goto",
            "Project",
            "Tools",
            "Preferences",
            "Help",
        ] {
            let rect = visible(&output, title);
            assert!(
                !rect.intersects(chip),
                "{title} overlaps SSH status at {size:?}"
            );
            if size.x > SIZE.x {
                assert!(
                    (rect.center().y - chip.center().y).abs() < 2.0,
                    "{title} at {rect:?} is out of line with SSH status at {chip:?}"
                );
            }
        }

        click(&mut app, chip.center());
        draw(&mut app, vec![]);
        let output = draw(&mut app, vec![]);
        let host_label = format!("SSH \u{b7} {host}");
        let host_area = output
            .shapes
            .iter()
            .find_map(|s| {
                let area = text_rect(&s.shape, &host_label)?.intersect(s.clip_rect);
                area.is_positive().then_some(area)
            })
            .expect("visible beginning of the SSH host name");
        visible(&output, "Trust for Git, builds and terminal\u{2026}");
        draw(
            &mut app,
            vec![
                egui::Event::PointerMoved(host_area.center()),
                egui::Event::MouseWheel {
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -1000.0),
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        for _ in 0..8 {
            draw(&mut app, vec![]);
        }
        let output = draw(&mut app, vec![]);
        visible(&output, "Durable on SSH host");
        visible(&output, "Trust for Git, builds and terminal\u{2026}");

        egui::Popup::close_all(&ctx);
        let output = draw(&mut app, vec![]);
        click(&mut app, visible(&output, "Help").center());
        draw(&mut app, vec![]);
        visible(&draw(&mut app, vec![]), Command::About.label());
        egui::Popup::close_all(&ctx);
    }
}

#[test]
fn sidebar_headers_align_and_keep_their_actions_reachable() {
    use super::tests::sidebar_options_rect;
    for theme in [Theme::default(), Theme::paper()] {
        let (_directory, ctx, mut app) = app();
        app.set_theme(&ctx, theme);
        app.settings.ui_font_size = 20.0;
        app.settings.ui_density = hedit::ui_style::Density::Comfortable;
        let mut baseline = None;
        for (command, panel, title, action) in [
            (None, "buffers", "Files", None),
            (
                Some(Command::FindFiles),
                "search-sidebar",
                "Search",
                Some("Open search window"),
            ),
            (
                Some(Command::SourceControl),
                "source-control",
                "Source Control",
                Some("Open Repository\u{2026}"),
            ),
        ] {
            if let Some(command) = command {
                app.execute(&ctx, command);
            }
            frame_size(&ctx, &mut app, vec![], SIZE);
            let output = frame_size(&ctx, &mut app, vec![], SIZE);
            let bounds = egui::containers::panel::PanelState::load(
                &ctx,
                ctx.viewport_id().root_ui_id().with(panel),
            )
            .unwrap()
            .outer_rect;
            let fill = app.theme.sidebar_background().color();
            assert!(
                output.shapes.iter().any(|shape| matches!(
                    &shape.shape,
                    egui::Shape::Rect(rect) if rect.fill == fill && rect.rect.contains(bounds.center())
                )),
                "{title} uses the theme's sidebar background"
            );
            let heading = output
                .shapes
                .iter()
                .find_map(|s| {
                    let rect = text_rect(&s.shape, title)?;
                    (s.clip_rect.contains_rect(rect) && bounds.contains_rect(rect)).then_some(rect)
                })
                .unwrap_or_else(|| panic!("missing visible {title} heading"));
            let offset = heading.left_top() - bounds.left_top();
            let baseline = *baseline.get_or_insert(offset);
            assert!(
                (baseline - offset).length() < 1.0,
                "{title} heading is misaligned"
            );
            let Some(action) = action else { continue };
            let more = sidebar_options_rect(&ctx, &output, panel);
            assert!((more.center().y - heading.center().y).abs() < 2.0);
            click_at(&ctx, &mut app, more.center(), SIZE);
            frame_size(&ctx, &mut app, vec![], SIZE);
            let output = frame_size(&ctx, &mut app, vec![], SIZE);
            assert!(
                output.shapes.iter().any(|s| {
                    text_rect(&s.shape, action).is_some_and(|rect| s.clip_rect.contains_rect(rect))
                }),
                "missing {action} in the {title} options menu"
            );
            egui::Popup::close_all(&ctx);
        }
    }
}

#[test]
fn split_dividers_separate_the_visible_panes_in_both_themes() {
    for theme in [Theme::default(), Theme::paper()] {
        let (_directory, ctx, mut app) = app();
        let background = theme.background;
        app.set_theme(&ctx, theme);
        for (mode, columns, rows) in [
            (0, 1, 1),
            (1, 2, 1),
            (2, 1, 2),
            (3, 3, 1),
            (4, 4, 1),
            (5, 1, 3),
            (6, 2, 2),
        ] {
            app.split(mode);
            frame_size(&ctx, &mut app, vec![], SIZE);
            let output = frame_size(&ctx, &mut app, vec![], SIZE);
            if mode == 0 {
                assert!(ctx.read_response(app.editor_id()).is_some());
                assert!(!output
                    .shapes
                    .iter()
                    .any(|s| text_rect(&s.shape, "Group 1").is_some()));
                continue;
            }
            let panes: Vec<_> = (1..=columns * rows)
                .map(|number| {
                    let label = format!("Group {number}");
                    output
                        .shapes
                        .iter()
                        .find_map(|s| {
                            let label_rect = text_rect(&s.shape, &label)?;
                            s.clip_rect.contains_rect(label_rect).then_some(s.clip_rect)
                        })
                        .unwrap_or_else(|| panic!("layout {mode} did not show {label}"))
                })
                .collect();
            let canvas = panes[0].union(panes[panes.len() - 1]);
            for (i, pane) in panes.iter().enumerate() {
                assert!(pane.is_positive() && canvas.contains_rect(*pane));
                for other in &panes[..i] {
                    assert!(
                        !pane.intersect(*other).is_positive(),
                        "layout {mode} overlaps two panes"
                    );
                }
                assert_eq!(pane.x_range(), panes[i % columns].x_range());
                assert_eq!(pane.y_range(), panes[i / columns * columns].y_range());
            }
            let check_divider = |gap: std::ops::Range<f32>, vertical: bool| {
                assert!(
                    !gap.is_empty(),
                    "layout {mode} needs a gap between adjacent panes"
                );
                let mut lines = output.shapes.iter().filter_map(|s| {
                    let egui::Shape::LineSegment {
                        points: [a, b],
                        stroke,
                    } = s.shape
                    else {
                        return None;
                    };
                    let spans_canvas = if vertical {
                        a.x == b.x
                            && gap.contains(&a.x)
                            && a.y.min(b.y) <= canvas.top()
                            && a.y.max(b.y) >= canvas.bottom()
                    } else {
                        a.y == b.y
                            && gap.contains(&a.y)
                            && a.x.min(b.x) <= canvas.left()
                            && a.x.max(b.x) >= canvas.right()
                    };
                    spans_canvas.then_some((a, b, stroke, s.clip_rect))
                });
                let (a, b, stroke, clip) =
                    lines.next().expect("adjacent panes need a visible divider");
                assert!(
                    lines.next().is_none(),
                    "layout {mode} paints more than one divider in a gap"
                );
                assert!(
                    clip.contains(a)
                        && clip.contains(b)
                        && stroke.width > 0.0
                        && stroke.color.a() > 0
                );
                let color =
                    hedit::theme::Rgb([stroke.color.r(), stroke.color.g(), stroke.color.b()]);
                assert!(
                    Theme::contrast(color, background) > 1.15,
                    "divider blends into the editor background"
                );
            };
            for column in 1..columns {
                check_divider(panes[column - 1].right()..panes[column].left(), true);
            }
            for row in 1..rows {
                check_divider(
                    panes[(row - 1) * columns].bottom()..panes[row * columns].top(),
                    false,
                );
            }
        }
    }
}

#[test]
fn tabs_display_rtl_filenames_and_switch_to_the_correct_buffer() {
    for name in ["ملاحظات.txt", "שלום.txt", "notes-مرحبا.rs"] {
        let (_directory, ctx, mut app) = app();
        app.workspace.name_scratchpad(0, name).unwrap();
        app.workspace.new_buffer().unwrap();
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], SIZE);
        }
        let output = frame_size(&ctx, &mut app, vec![], SIZE);
        let visual = hedit::bidi::display(name);
        let row = output
            .shapes
            .iter()
            .find_map(|s| text_rect(&s.shape, &visual))
            .unwrap();
        click_at(&ctx, &mut app, row.center(), SIZE);
        assert_eq!(app.workspace.active, 0);
        assert_eq!(app.active().view.name, name);
        assert!(!output
            .shapes
            .iter()
            .any(|s| text_rect(&s.shape, "OPEN FILES").is_some()));
    }
}

#[test]
fn status_actions_stay_reachable_with_multicursor_and_a_long_notice() {
    let (_directory, ctx, mut app) = app();
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let language = syntax::Language::ALL
        .into_iter()
        .max_by_key(|l| l.label().len())
        .unwrap();
    app.set_syntax(Some(language));
    app.workspace.open[0].follow = true;
    app.workspace.open[0].view.selections = vec![hedit::advanced::Selection::caret(0); 12];
    app.notice = "An external file changed in a very long project path. ".repeat(30);
    let status_action = |output: &egui::FullOutput, label| {
        let status = egui::containers::panel::PanelState::load(
            &ctx,
            ctx.viewport_id().root_ui_id().with("status"),
        )
        .unwrap()
        .outer_rect;
        let (rect, clip) = output
            .shapes
            .iter()
            .find_map(|s| text_rect(&s.shape, label).map(|rect| (rect, s.clip_rect)))
            .unwrap_or_else(|| panic!("missing {label}"));
        assert!(
            status.contains_rect(rect) && clip.contains_rect(rect),
            "{label} was clipped: {rect:?}, status {status:?}, clip {clip:?}"
        );
        rect
    };
    for font in [10.0, 13.0, 20.0] {
        for density in [
            hedit::ui_style::Density::Compact,
            hedit::ui_style::Density::Default,
            hedit::ui_style::Density::Comfortable,
        ] {
            app.settings.ui_font_size = font;
            app.settings.ui_density = density;
            for _ in 0..3 {
                frame_size(&ctx, &mut app, vec![], SIZE);
            }
            let output = frame_size(&ctx, &mut app, vec![], SIZE);
            for label in [language.label(), "UTF-8", "LF", "Spaces: 4"] {
                status_action(&output, label);
            }
        }
    }
    for (label, opened) in [
        (language.label(), "Syntax for this file"),
        ("UTF-8", "File encoding"),
        ("LF", Command::ToLf.label()),
        ("Spaces: 4", Command::IndentTabs.label()),
    ] {
        let output = frame_size(&ctx, &mut app, vec![], SIZE);
        let pos = status_action(&output, label).center();
        frame_size(&ctx, &mut app, vec![egui::Event::PointerMoved(pos)], SIZE);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame_size(&ctx, &mut app, vec![button(true)], SIZE);
        let clicked = frame_size(&ctx, &mut app, vec![button(false)], SIZE);
        assert!(
            clicked
                .platform_output
                .events
                .iter()
                .any(|event| matches!(event,
                    egui::output::OutputEvent::Clicked(info) if info.label.as_deref() == Some(label)
                )),
            "click at {pos:?} did not reach {label}: {:?}, hit {:?}",
            clicked.platform_output.events,
            ctx.interaction_snapshot(|snapshot| snapshot.clicked)
                .and_then(|id| ctx.read_response(id)),
        );
        assert!(
            (0..3).any(|_| {
                let output = frame_size(&ctx, &mut app, vec![], SIZE);
                output.shapes.iter().any(|s| {
                    text_rect(&s.shape, opened)
                        .is_some_and(|rect| s.clip_rect.contains(rect.center()))
                })
            }),
            "clicking {label} did not show {opened}, popup open: {}, encoding open: {}",
            egui::Popup::is_any_open(&ctx),
            app.quality.encoding_open,
        );
        frame_size(
            &ctx,
            &mut app,
            vec![key(Key::Escape, Modifiers::NONE)],
            SIZE,
        );
        frame_size(&ctx, &mut app, vec![], SIZE);
        assert!(
            !egui::Popup::is_any_open(&ctx) && !app.quality.encoding_open,
            "Escape did not dismiss {opened}"
        );
    }
    ctx.memory_mut(|memory| {
        if let Some(id) = memory.focused() {
            memory.surrender_focus(id);
        }
    });
    assert!((0..64).any(|_| {
        frame_size(&ctx, &mut app, vec![key(Key::Tab, Modifiers::NONE)], SIZE)
            .platform_output.events.iter().any(|event| matches!(event,
                egui::output::OutputEvent::FocusGained(info) if info.label.as_deref() == Some("UTF-8")
            ))
    }), "Tab navigation must reach the encoding action");
    frame_size(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)], SIZE);
    assert!(
        app.quality.encoding_open,
        "Enter must open the focused encoding control"
    );
}

#[test]
fn find_and_replace_remain_clickable_beside_a_wide_sidebar() {
    for theme in [Theme::default(), Theme::paper()] {
        let (_directory, ctx, mut app) = app();
        app.set_theme(&ctx, theme);
        app.workspace.open[0].page.text = "cat cat dog".into();
        app.workspace.edit(0, "").unwrap();
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], SIZE);
        }
        // Resize the sidebar through the same pointer gesture a user makes.
        let side = egui::containers::panel::PanelState::load(
            &ctx,
            ctx.viewport_id().root_ui_id().with("buffers"),
        )
        .unwrap()
        .outer_rect;
        let from = egui::pos2(side.right() - 1.0, side.center().y);
        let to = egui::pos2(side.left() + 359.0, side.center().y);
        frame_size(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(from),
                egui::Event::PointerButton {
                    pos: from,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ],
            SIZE,
        );
        frame_size(&ctx, &mut app, vec![egui::Event::PointerMoved(to)], SIZE);
        frame_size(
            &ctx,
            &mut app,
            vec![egui::Event::PointerButton {
                pos: to,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
            SIZE,
        );
        let side = egui::containers::panel::PanelState::load(
            &ctx,
            ctx.viewport_id().root_ui_id().with("buffers"),
        )
        .unwrap()
        .outer_rect;
        assert!(side.width() >= 350.0, "sidebar did not resize: {side:?}");
        app.execute(&ctx, Command::Replace);
        app.query = "cat".into();
        app.replacement = "fox".into();
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], SIZE);
        }
        let output = frame_size(&ctx, &mut app, vec![], SIZE);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE);
        let mut replace = None;
        for label in ["Find next", "Replace", "Replace selected", "Replace all"] {
            let (shape, rect) = output
                .shapes
                .iter()
                .find_map(|s| text_rect(&s.shape, label).map(|r| (s, r)))
                .unwrap_or_else(|| panic!("missing action: {label}"));
            assert!(
                screen.contains_rect(rect) && shape.clip_rect.contains_rect(rect),
                "{label} clipped: {rect:?}, clip {:?}",
                shape.clip_rect
            );
            if label == "Replace all" {
                replace = Some(rect.center());
            }
        }
        click_at(&ctx, &mut app, replace.unwrap(), SIZE);
        assert_eq!(app.active().page.text, "fox fox dog");
        app.history(&ctx, false);
        finish_app_job(&mut app, &ctx);
        assert_eq!(app.active().page.text, "cat cat dog");
    }
}

#[test]
fn folder_sidebar_command_uses_the_visible_view() {
    let (_directory, ctx, mut app) = app();
    app.settings.show_folders = true;
    app.execute(&ctx, Command::FindFiles);
    assert!(!app.command_selected(Command::FolderSidebar));
    app.execute(&ctx, Command::FolderSidebar);
    assert!(app.sidebar_visible(workbench_navigation::Sidebar::Files));
    assert!(app.command_selected(Command::FolderSidebar));

    app.execute(&ctx, Command::DistractionFree);
    assert!(!app.command_selected(Command::FolderSidebar));
    app.execute(&ctx, Command::FolderSidebar);
    assert!(!app.distraction_free);
    assert!(app.command_selected(Command::FolderSidebar));
    app.execute(&ctx, Command::FolderSidebar);
    assert!(app.sidebar_visible(workbench_navigation::Sidebar::Files));
    assert!(!app.command_selected(Command::FolderSidebar));
}

#[test]
fn close_find_button_clears_replace_and_returns_focus_to_the_editor() {
    let (_directory, ctx, mut app) = app();
    app.execute(&ctx, Command::Replace);
    app.query = "cat".into();
    app.replacement = "dog".into();
    for _ in 0..3 {
        frame_size(&ctx, &mut app, vec![], SIZE);
    }
    let output = frame_size(&ctx, &mut app, vec![], SIZE);
    let panel = egui::containers::panel::PanelState::load(
        &ctx,
        ctx.viewport_id().root_ui_id().with("find-panel"),
    )
    .unwrap()
    .outer_rect;
    let close = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Mesh(mesh)
                if hedit::icons::Icon::Close.matches_texture(&ctx, mesh.texture_id) =>
            {
                let rect = mesh.calc_bounds();
                panel.contains_rect(rect).then_some(rect)
            }
            _ => None,
        })
        .expect("visible Find panel close button");
    click_at(&ctx, &mut app, close.center(), SIZE);
    assert!(!app.find_open && !app.replace_open);
    assert_eq!(app.query, "cat");
    assert_eq!(app.replacement, "dog");
    frame_size(
        &ctx,
        &mut app,
        vec![egui::Event::Text("editor input".into())],
        SIZE,
    );
    assert_eq!(app.active().page.text, "editor input");
}

#[test]
fn escape_from_sidebar_controls_keeps_find_and_output_open() {
    for (command, filter) in [
        (Command::FindFiles, Some(folder_search::FIELDS[0])),
        (Command::Outline, Some("outline-filter")),
        (Command::FocusExplorer, Some("explorer-tree")),
        (Command::SourceControl, None),
    ] {
        let (_directory, ctx, mut app) = app();
        app.execute(&ctx, Command::BuildResults);
        app.execute(&ctx, Command::Find);
        frame_size(&ctx, &mut app, vec![], SIZE);
        app.execute(&ctx, command);
        if command == Command::SourceControl {
            app.execute(&ctx, Command::FocusSidebar);
        }
        for _ in 0..3 {
            frame_size(&ctx, &mut app, vec![], SIZE);
        }
        let control = filter.map_or_else(
            || workbench_navigation::sidebar_control(&ctx, app.sidebar).unwrap(),
            egui::Id::unique,
        );
        assert!(ctx.memory(|m| m.has_focus(control)), "{command:?}");
        frame_size(
            &ctx,
            &mut app,
            vec![key(Key::Escape, Modifiers::NONE)],
            SIZE,
        );
        assert!(app.find_open);
        assert_eq!(app.active_panel(), Some(workbench_panel::Panel::Output));
        assert!(ctx.memory(|m| m.has_focus(app.editor_id())));
    }
}

#[test]
fn file_duplicate_accepts_typing_without_changing_the_open_document() {
    let (directory, ctx, mut app) = app();
    app.workspace.open[0].page.text = "Keep the editor draft.".into();
    app.workspace.edit(0, "").unwrap();
    frame_size(&ctx, &mut app, vec![], SIZE);
    let path = directory.path().join("document.txt");
    std::fs::write(&path, "original").unwrap();
    let revision = app.active().page.info.revision;

    app.begin_file_action(&ctx, path.clone(), quality::FileOperation::Duplicate);
    for _ in 0..3 {
        frame_size(&ctx, &mut app, vec![], SIZE);
    }
    frame_size(
        &ctx,
        &mut app,
        vec![egui::Event::Text("-copy".into())],
        SIZE,
    );
    assert!(app.quality.file_name.contains("-copy"));
    assert_eq!(app.active().page.text, "Keep the editor draft.");
    assert_eq!(app.active().page.info.revision, revision);
    frame_size(
        &ctx,
        &mut app,
        vec![key(Key::Escape, Modifiers::NONE)],
        SIZE,
    );
    assert!(app.quality.file_action.is_none());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "original");
}

#[test]
fn symbol_scope_changes_only_when_the_results_can_refresh() {
    let (directory, ctx, mut app) = app();
    let project = directory.path().join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("example.rs"), "fn project_symbol() {}").unwrap();
    app.set_folder(hedit::folder::read_directory(project).unwrap());
    app.workspace.open[0].page.text = "// A draft\nfn draft_symbol() {}\n".into();
    app.workspace.edit(0, "").unwrap();
    app.execute(&ctx, Command::Symbols);
    finish_app_job(&mut app, &ctx);
    app.start_test_job(None);
    for _ in 0..3 {
        frame_size(&ctx, &mut app, vec![], SIZE);
    }
    let scope_control = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|s| text_rect(&s.shape, "All project folders"))
            .expect("visible symbol scope control")
            .center()
    };
    let output = frame_size(&ctx, &mut app, vec![], SIZE);
    click_at(&ctx, &mut app, scope_control(&output), SIZE);
    assert!(!app.quality.symbols_project);
    let symbol_names = |app: &HeditApp| {
        app.quality
            .symbols
            .as_ref()
            .unwrap()
            .results
            .as_ref()
            .unwrap()
            .iter()
            .map(|symbol| symbol.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(symbol_names(&app), ["draft_symbol"]);
    app.clear_test_job();

    let output = frame_size(&ctx, &mut app, vec![], SIZE);
    click_at(&ctx, &mut app, scope_control(&output), SIZE);
    assert!(app.quality.symbols_project);
    finish_app_job(&mut app, &ctx);
    assert_eq!(symbol_names(&app), ["draft_symbol", "project_symbol"]);
}

#[test]
fn symbols_never_apply_an_untitled_buffers_results_to_another_tab() {
    let (_directory, ctx, mut app) = app();
    app.workspace.open[0].page.text = "// First draft\nfn first_symbol() {}\n".into();
    app.workspace.edit(0, "").unwrap();
    app.workspace.new_buffer().unwrap();
    let second = "// Second draft\n\nfn second_symbol() {}\n";
    app.workspace.open[1].page.text = second.into();
    app.workspace.edit(1, "").unwrap();
    app.select_tab(0);

    app.execute(&ctx, Command::Symbols);
    app.select_tab(1);
    finish_app_job(&mut app, &ctx);
    assert!(app.quality.symbols.as_ref().unwrap().results.is_none());

    app.select_tab(0);
    app.execute(&ctx, Command::Symbols);
    finish_app_job(&mut app, &ctx);
    app.select_tab(1);
    for _ in 0..3 {
        frame_size(&ctx, &mut app, vec![], SIZE);
    }
    let output = frame_size(&ctx, &mut app, vec![], SIZE);
    let locate = |label: &str| {
        output
            .shapes
            .iter()
            .find_map(|s| text_rect(&s.shape, label))
            .unwrap_or_else(|| panic!("missing visible label {label}"))
            .center()
    };
    locate("The document or project changed. Refresh symbols.");
    click_at(&ctx, &mut app, locate("Filter symbols"), SIZE);
    frame_size(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)], SIZE);
    assert!(app.quality.symbols_open);
    assert!(!app.jobs.is_running());
    assert_eq!(app.active().view.head, 0);

    click_at(&ctx, &mut app, locate("Refresh symbols"), SIZE);
    finish_app_job(&mut app, &ctx);
    frame_size(&ctx, &mut app, vec![], SIZE);
    frame_size(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)], SIZE);
    assert!(!app.quality.symbols_open);
    assert_eq!(app.active().view.head, "// Second draft\n\n".len());
    assert_eq!(app.active().page.text, second);
}
