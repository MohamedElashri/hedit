//! Right-to-left text in the editor: logical text, visual caret and clicks.
use super::tests::{click_at, frame, key};
use super::*;

const SIZE: egui::Vec2 = egui::vec2(1280.0, 820.0);

fn app_with(text: &str) -> (tempfile::TempDir, egui::Context, HeditApp) {
    let directory = tempfile::tempdir().unwrap();
    let (mut workspace, _) = Workspace::restore(directory.path().into()).unwrap();
    workspace.open[0].page.text = text.into();
    workspace.edit(0, "").unwrap();
    let ctx = egui::Context::default();
    settings_store::initialize_fallback_fonts();
    settings_store::set_editor_font(&ctx, None);
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.focus_editor = true;
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    (directory, ctx, app)
}

/// Where the editor drew its text, and the galley it drew.
fn drawn(output: &egui::FullOutput, text: &str) -> (egui::Pos2, Arc<egui::Galley>) {
    output
        .shapes
        .iter()
        // An untitled tab can also display the first line of this document.
        .rev()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(t) if t.galley.text() == text => Some((t.pos, t.galley.clone())),
            _ => None,
        })
        .expect("editor text is drawn")
}

#[test]
fn arabic_typed_into_the_editor_stays_in_logical_order() {
    let (_directory, ctx, mut app) = app_with("");
    for c in "سلام world".chars() {
        frame(&ctx, &mut app, vec![egui::Event::Text(c.into())]);
    }
    assert_eq!(app.active().page.text, "سلام world");
    assert_eq!(app.active().view.head, 10);
}

#[test]
fn clicks_and_arrows_follow_the_text_on_screen() {
    let text = "مرحبا";
    let (_directory, ctx, mut app) = app_with(text);
    let output = frame(&ctx, &mut app, vec![]);
    let (pos, galley) = drawn(&output, text);
    let row = &galley.rows[0];
    assert_eq!(row.text(), text);
    // The first letter is drawn rightmost; clicking at its right edge puts the
    // caret before it (index 0), and at the line's left edge after the last.
    let first = &row.glyphs[0];
    assert!(first.pos.x > row.glyphs[4].pos.x);
    let y = pos.y + row.rect().center().y;
    let right_edge = egui::pos2(
        pos.x + row.pos.x + first.pos.x + first.advance_width - 1.0,
        y,
    );
    click_at(&ctx, &mut app, right_edge, SIZE);
    assert_eq!(app.active().view.head, 0);
    // Left moves left on screen: further into the word, so forward in the text.
    frame(&ctx, &mut app, vec![key(Key::ArrowLeft, Modifiers::NONE)]);
    assert_eq!(app.active().view.head, 1);
    frame(&ctx, &mut app, vec![key(Key::ArrowRight, Modifiers::NONE)]);
    assert_eq!(app.active().view.head, 0);
    // Shift+Left selects the first letter.
    frame(&ctx, &mut app, vec![key(Key::ArrowLeft, Modifiers::SHIFT)]);
    assert_eq!((app.active().view.anchor, app.active().view.head), (0, 1));

    // Clicking at the line's left edge puts the caret after the last letter.
    let (_directory, ctx, mut app) = app_with(text);
    let left_edge = egui::pos2(pos.x + row.pos.x + row.glyphs[4].pos.x + 1.0, y);
    click_at(&ctx, &mut app, left_edge, SIZE);
    assert_eq!(app.active().view.head, 5);
}

#[test]
fn mixed_arabic_arrows_cross_both_run_boundaries() {
    for (text, forward, backward) in [
        ("A مَرْحَبًا B", Key::ArrowRight, Key::ArrowLeft),
        ("مَرْحَبًا ABC بكم", Key::ArrowLeft, Key::ArrowRight),
    ] {
        let (_directory, ctx, mut app) = app_with(text);
        let length = text.chars().count();
        for (start, direction, end) in [(Key::Home, forward, length), (Key::End, backward, 0)] {
            frame(&ctx, &mut app, vec![key(start, Modifiers::NONE)]);
            let mut x = app.caret_screen.unwrap().left();
            for _ in 0..length {
                if app.active().view.head == end {
                    break;
                }
                frame(&ctx, &mut app, vec![key(direction, Modifiers::NONE)]);
                let next = app.caret_screen.unwrap().left();
                assert_ne!(x, next, "caret stalled before reaching {end} in {text}");
                assert_eq!(
                    next > x,
                    direction == Key::ArrowRight,
                    "caret reversed at {} in {text}",
                    app.active().view.head
                );
                x = next;
            }
            assert_eq!(app.active().view.head, end);
        }
        assert_eq!(app.active().page.text, text);
    }
}

#[test]
fn arabic_paragraphs_follow_the_right_edge_of_the_editor() {
    let text = "English\n\u{0645}\u{0631}\u{062d}\u{0628}\u{0627} 42\n\u{0628}\u{064e}\n";
    let (_directory, ctx, mut app) = app_with(text);
    for wrap in [false, true] {
        app.settings.word_wrap = wrap;
        let output = frame(&ctx, &mut app, vec![]);
        let (_, galley) = drawn(&output, text);
        assert_eq!(galley.rows[0].pos.x, 0.0);
        let right = galley.rows[1].rect().right();
        assert!(right > 400.0);
        assert!((right - galley.rows[2].rect().right()).abs() <= 1.0);

        let narrower = egui::vec2(920.0, SIZE.y);
        let output = super::tests::frame_size(&ctx, &mut app, vec![], narrower);
        let (_, galley) = drawn(&output, text);
        assert!(galley.rows[1].rect().right() < right - 100.0);
    }

    app.set_syntax(Some(hedit::syntax::Language::Rust));
    let output = frame(&ctx, &mut app, vec![]);
    let (_, galley) = drawn(&output, text);
    assert_eq!(galley.rows[1].pos.x, 0.0);
    assert!(galley.rows[1].glyphs[0].pos.x > galley.rows[1].glyphs[4].pos.x);
}

#[test]
fn finding_visible_arabic_keeps_the_left_edge_of_the_editor_visible() {
    let query = "السَّلَامُ";
    let text = format!("English stays visible\nمَرْحَبًا {query} عَلَيْكُمْ\n");
    let (_directory, ctx, mut app) = app_with(&text);
    app.settings.word_wrap = false;
    ctx.all_styles_mut(|style| style.scroll_animation = egui::style::ScrollAnimation::none());
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![key(Key::F, Modifiers::COMMAND)]);
    frame(&ctx, &mut app, vec![egui::Event::Text(query.into())]);
    for _ in 0..4 {
        frame(&ctx, &mut app, vec![]);
    }

    let start = text[..text.find(query).unwrap()].chars().count();
    let view = &app.active().view;
    assert_eq!(
        (view.anchor, view.head),
        (start, start + query.chars().count())
    );
    assert_eq!(view.scroll_left, 0.0);
}

/// Draw a whole frame in software, as the GPU would: tessellate the shapes and
/// fill each textured triangle. `size` is in points and `scale` is pixels per
/// point, which must match the context's. Writes a binary PPM.
pub(super) fn rasterize(
    ctx: &egui::Context,
    output: egui::FullOutput,
    size: egui::Vec2,
    scale: f32,
) -> Vec<u8> {
    rasterize_with_textures(ctx, output, size, scale, &Default::default())
}

pub(super) fn rasterize_with_textures(
    ctx: &egui::Context,
    output: egui::FullOutput,
    size: egui::Vec2,
    scale: f32,
    textures: &std::collections::HashMap<egui::TextureId, egui::ColorImage>,
) -> Vec<u8> {
    let size = size * scale;
    let (width, height) = (size.x as usize, size.y as usize);
    let font = ctx.fonts(|f| f.image());
    let primitives = ctx.tessellate(output.shapes, scale);
    let mut canvas = vec![[0f32; 3]; width * height];
    for primitive in primitives {
        let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive else {
            continue;
        };
        let clip = egui::Rect::from_min_max(
            primitive.clip_rect.min * scale,
            primitive.clip_rect.max * scale,
        );
        for tri in mesh.indices.chunks(3) {
            let v = [0, 1, 2].map(|k| {
                let mut vertex = mesh.vertices[tri[k] as usize];
                vertex.pos = (vertex.pos.to_vec2() * scale).to_pos2();
                vertex
            });
            let (min, max) = (
                v.iter()
                    .fold(egui::pos2(f32::MAX, f32::MAX), |m, v| m.min(v.pos)),
                v.iter()
                    .fold(egui::pos2(f32::MIN, f32::MIN), |m, v| m.max(v.pos)),
            );
            let area = (v[1].pos - v[0].pos).x * (v[2].pos - v[0].pos).y
                - (v[1].pos - v[0].pos).y * (v[2].pos - v[0].pos).x;
            if area.abs() < 1e-6 {
                continue;
            }
            let (x0, x1) = (
                min.x.max(clip.min.x).max(0.0) as usize,
                max.x.min(clip.max.x).min(size.x) as usize,
            );
            let (y0, y1) = (
                min.y.max(clip.min.y).max(0.0) as usize,
                max.y.min(clip.max.y).min(size.y) as usize,
            );
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
                    let w = |a: egui::Pos2, b: egui::Pos2| {
                        (b - a).x * (p - a).y - (b - a).y * (p - a).x
                    };
                    let (w0, w1, w2) = (
                        w(v[1].pos, v[2].pos) / area,
                        w(v[2].pos, v[0].pos) / area,
                        w(v[0].pos, v[1].pos) / area,
                    );
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }
                    let mix = |f: &dyn Fn(&egui::epaint::Vertex) -> f32| {
                        w0 * f(&v[0]) + w1 * f(&v[1]) + w2 * f(&v[2])
                    };
                    let color: [f32; 4] =
                        [0, 1, 2, 3].map(|c| mix(&|v| v.color.to_array()[c] as f32 / 255.0));
                    let sample = if mesh.texture_id == egui::TextureId::default() {
                        let [font_width, font_height] = font.resolution();
                        let (u, t) = (mix(&|v| v.uv.x), mix(&|v| v.uv.y));
                        let (u, t) = (
                            (u * font_width as f32) as usize,
                            (t * font_height as f32) as usize,
                        );
                        [font.pixels()[t.min(font_height - 1) * font_width + u.min(font_width - 1)]
                            .a() as f32
                            / 255.0; 4]
                    } else if let Some(texture) = textures.get(&mesh.texture_id) {
                        let [tex_width, tex_height] = texture.resolution();
                        let x = (mix(&|v| v.uv.x) * tex_width as f32) as usize;
                        let y = (mix(&|v| v.uv.y) * tex_height as f32) as usize;
                        texture.pixels()[y.min(tex_height - 1) * tex_width + x.min(tex_width - 1)]
                            .to_array()
                            .map(|c| c as f32 / 255.0)
                    } else {
                        [1.0; 4]
                    };
                    let pixel = &mut canvas[y * width + x];
                    let alpha = color[3] * sample[3];
                    for c in 0..3 {
                        pixel[c] = color[c] * sample[c] + pixel[c] * (1.0 - alpha);
                    }
                }
            }
        }
    }
    let mut ppm = format!("P6 {width} {height} 255\n").into_bytes();
    for pixel in canvas {
        ppm.extend(pixel.map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8));
    }
    ppm
}

#[test]
#[ignore = "writes an editor screenshot with RTL text to HEDIT_PREVIEW_DIR"]
fn export_rtl_editor() {
    let output_dir = std::path::PathBuf::from(
        std::env::var_os("HEDIT_PREVIEW_DIR").expect("set HEDIT_PREVIEW_DIR"),
    );
    let text = "// تعليق بالعربية: comment\nlet name = \"مرحبا\"; // greeting\n\nسلام عليكم ورحمة الله وبركاته\nالعدد 42 والنص English في السطر.\nfn main() {}\n";
    for (name, language) in [
        ("text", hedit::syntax::Language::PlainText),
        ("code", hedit::syntax::Language::Rust),
    ] {
        let (_directory, ctx, mut app) = app_with(text);
        app.set_syntax(Some(language));
        app.settings.caret_blink = false;
        // Select «م ورحمة الل» in line 4, with an extra caret in line 5.
        let view = &mut app.workspace.open[app.workspace.active].view;
        (view.anchor, view.head) = (69, 80);
        view.selections = vec![hedit::advanced::Selection::caret(96)];
        let size = egui::vec2(900.0, 360.0);
        let mut output = None;
        for _ in 0..3 {
            output = Some(super::tests::frame_size(&ctx, &mut app, vec![], size));
        }
        let ppm = rasterize(&ctx, output.unwrap(), size, 1.0);
        std::fs::write(output_dir.join(format!("rtl-editor-{name}.ppm")), ppm).unwrap();
    }
}

#[test]
fn input_method_commits_without_composing_all_reach_the_editor() {
    // GNOME's Arabic layout on Wayland: one commit per letter, no preedit.
    let (_directory, ctx, mut app) = app_with("");
    for c in "سلام".chars() {
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::Ime(egui::ImeEvent::Commit(c.into()))],
        );
    }
    assert_eq!(app.active().page.text, "سلام");
    // A composing input method (Chinese, Japanese) still works as before.
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "ni".into(),
            active_range_chars: None,
        })],
    );
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Ime(egui::ImeEvent::Commit("你".into()))],
    );
    assert_eq!(app.active().page.text, "سلام你");
}

fn preedit(text: &str) -> egui::Event {
    let end = text.chars().count();
    egui::Event::Ime(egui::ImeEvent::Preedit {
        text: text.into(),
        active_range_chars: Some(end..end),
    })
}

#[test]
fn navigation_cancels_an_rtl_candidate_without_touching_the_document() {
    let (_directory, ctx, mut app) = app_with("abc");
    let candidate = "\u{0633}\u{0644}\u{0627}\u{0645}";
    let output = frame(&ctx, &mut app, vec![preedit(candidate)]);
    let (pos, galley) = drawn(&output, candidate);
    let anchor = output.platform_output.ime.unwrap().cursor_rect;
    assert!(anchor.center().x < pos.x + galley.size().x / 2.0);
    frame(&ctx, &mut app, vec![key(Key::ArrowRight, Modifiers::NONE)]);
    assert!(app.editor_preedit.is_none());
    assert_eq!(app.active().page.text, "abc");
}

#[test]
fn checkpoint_and_focus_transfer_ignore_a_pending_candidate() {
    let (directory, ctx, mut app) = app_with("alpha\tbeta");
    ctx.enable_accesskit();
    frame(&ctx, &mut app, vec![egui::Event::Text("z".into())]);
    let committed = app.active().page.text.clone();
    let output = frame(&ctx, &mut app, vec![preedit("ue9")]);
    let tree =
        accesskit_consumer::Tree::new(output.platform_output.accesskit_update.unwrap(), true);
    assert_eq!(
        tree.state().focus().unwrap().document_range().text(),
        committed
    );
    app.workspace.checkpoint().unwrap();
    app.execute(&ctx, Command::Find);
    for _ in 0..2 {
        frame(&ctx, &mut app, vec![]);
    }
    assert!(app.editor_preedit.is_none());
    assert_eq!(app.active().page.text, committed);
    drop(app);
    let (restored, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(restored.open[restored.active].page.text, committed);
}

#[test]
fn composition_is_visible_but_only_the_commit_enters_editor_history() {
    let (_directory, ctx, mut app) = app_with("alpha\tbeta");
    let revision = app.active().page.info.revision;
    app.set_selections(vec![hedit::advanced::Selection { anchor: 0, head: 2 }]);
    for candidate in ["u", "ue", "ue9"] {
        let output = frame(&ctx, &mut app, vec![preedit(candidate)]);
        assert!(output
            .shapes
            .iter()
            .any(|s| super::tests::text_rect(&s.shape, candidate).is_some()));
        assert_eq!(app.active().page.text, "alpha\tbeta");
        assert_eq!(app.active().page.info.revision, revision);
        assert_eq!((app.active().view.anchor, app.active().view.head), (0, 2));
    }
    frame(&ctx, &mut app, vec![preedit("")]);
    assert_eq!(app.active().page.text, "alpha\tbeta");
    assert!(app.editor_preedit.is_none());
    frame(&ctx, &mut app, vec![preedit("ni")]);
    frame(
        &ctx,
        &mut app,
        vec![
            preedit(""),
            egui::Event::Ime(egui::ImeEvent::Commit("\u{4f60}".into())),
        ],
    );
    assert_eq!(app.active().page.text, "\u{4f60}pha\tbeta");
    assert_eq!(app.active().page.info.revision, revision + 1);
    app.execute(&ctx, Command::Undo);
    super::tests::finish_app_job(&mut app, &ctx);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.active().page.text, "alpha\tbeta");
    app.execute(&ctx, Command::Redo);
    super::tests::finish_app_job(&mut app, &ctx);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.active().page.text, "\u{4f60}pha\tbeta");
}

#[test]
fn navigation_in_the_commit_batch_keeps_the_candidate_out_of_recovery() {
    let (directory, ctx, mut app) = app_with("alpha\tbeta");
    let revision = app.active().page.info.revision;
    app.set_selections(vec![hedit::advanced::Selection { anchor: 0, head: 2 }]);
    frame(&ctx, &mut app, vec![preedit("ni")]);
    frame(
        &ctx,
        &mut app,
        vec![
            preedit(""),
            key(Key::ArrowRight, Modifiers::NONE),
            egui::Event::Ime(egui::ImeEvent::Commit("你".into())),
        ],
    );
    assert!(app.editor_preedit.is_none());
    assert_eq!(app.active().page.info.revision, revision);
    app.workspace.checkpoint().unwrap();
    drop(app);
    let (restored, errors) = Workspace::restore(directory.path().into()).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(restored.open[restored.active].page.text, "alpha\tbeta");
}

#[test]
fn focus_loss_does_not_forward_a_commit_into_find() {
    let (_directory, ctx, mut app) = app_with("alpha");
    frame(&ctx, &mut app, vec![preedit("ni")]);
    app.execute(&ctx, Command::Find);
    ctx.memory_mut(|m| m.request_focus(egui::Id::unique("other field")));
    frame(
        &ctx,
        &mut app,
        vec![
            preedit(""),
            egui::Event::Ime(egui::ImeEvent::Commit("你".into())),
        ],
    );
    assert_eq!(app.active().page.text, "alpha");
    assert!(app.query.is_empty());
    assert!(app.editor_preedit.is_none());
}
