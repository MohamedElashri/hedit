//! Reading layout, equation baselines, navigation, and cache lifecycle.
use super::markdown_tests::{exact_text_shape, finish_media, fixture, render_preview};
use super::tests::{click_label, frame, frame_size, text_rect};
use super::*;

fn rect(output: &egui::FullOutput, text: &str) -> egui::Rect {
    output
        .shapes
        .iter()
        .find_map(|s| text_rect(&s.shape, text))
        .unwrap()
}

#[test]
fn markdown_preview_shapes_vocalized_arabic_with_mixed_inline_styles() {
    let heading = "السَّلَامُ";
    let lead = "أَهْلًا";
    let strong = "بِالضُّيُوفِ";
    let tail = "مَرْحَبًا";
    let paragraph = format!("{lead} {strong} API 2.4 {tail}");
    let source = format!("# {heading}\n\n{lead} **{strong}** `API 2.4` *{tail}*\n");
    let output = render_preview(&source, 14.0, egui::vec2(1280.0, 820.0));

    let heading = exact_text_shape(&output, heading);
    let row = &heading.galley.rows[0];
    assert!(row.glyphs[0].pos.x > row.glyphs[1].pos.x);

    let shape = exact_text_shape(&output, &paragraph);
    let row = &shape.galley.rows[0];
    assert_eq!(row.text(), paragraph);
    assert!(row.pos.x > 0.0, "Arabic prose should start at the right");
    let latin = paragraph[..paragraph.find("API").unwrap()].chars().count();
    assert!(row.glyphs[latin].pos.x < row.glyphs[latin + 1].pos.x);
    let strong_byte = paragraph.find(strong).unwrap();
    let format = shape
        .galley
        .job
        .format_at_byte(egui::text::ByteIndex(strong_byte));
    assert_eq!(
        format.font_id.family,
        egui::FontFamily::Name("hedit-reader-strong".into())
    );
}

#[test]
fn markdown_wrapped_latin_rows_keep_their_arabic_paragraph_direction() {
    let tail = "English words in a mixed paragraph. ".repeat(9);
    let paragraph = format!("سَلَامٌ {}", tail.trim_end());
    let output = render_preview(&paragraph, 14.0, egui::vec2(720.0, 820.0));
    let shape = exact_text_shape(&output, &paragraph);
    let rows = &shape.galley.rows;
    assert!(rows.len() > 2);
    assert!(rows.iter().skip(1).all(|row| row.text().is_ascii()));
    assert!(rows
        .iter()
        .all(|row| (row.rect().right() - rows[0].rect().right()).abs() <= 1.0));
}

#[test]
fn markdown_mixed_direction_link_only_uses_its_own_visual_spans() {
    let link = "أب AB";
    let paragraph = format!("{link} CD مرحبا");
    let source = format!("[{link}](target.txt) CD مرحبا\n");
    let (directory, ctx, mut app) = fixture(&source);
    let target = directory.path().join("target.txt");
    std::fs::write(&target, "Opened from one visual link span.").unwrap();
    app.execute(&ctx, Command::MarkdownPreview);
    let size = egui::vec2(1280.0, 820.0);
    for _ in 0..4 {
        frame_size(&ctx, &mut app, vec![], size);
    }
    let output = frame_size(&ctx, &mut app, vec![], size);
    let shape = exact_text_shape(&output, &paragraph);
    let row = &shape.galley.rows[0];
    let spans = row.visual_spans(0, link.chars().count());
    assert_eq!(spans.len(), 2, "{spans:?}");
    let at = |i: usize| {
        row.glyphs[i]
            .logical_rect()
            .translate(shape.pos.to_vec2() + row.pos.to_vec2())
            .center()
    };
    super::tests::click_at(&ctx, &mut app, at(link.chars().count() + 1), size);
    super::tests::finish_app_job(&mut app, &ctx);
    assert_eq!(app.active().page.text, source);

    super::tests::click_at(&ctx, &mut app, at(link.chars().count() - 2), size);
    super::tests::finish_app_job(&mut app, &ctx);
    assert_eq!(
        app.active().page.info.path.as_deref(),
        std::fs::canonicalize(target).unwrap().to_str()
    );
}

#[test]
fn markdown_inline_fractions_share_the_text_baseline_and_leave_room_below() {
    for equation in [
        r"E = mc^2",
        r"\frac{a_i}{b_j}",
        r"\sum_{i=1}^{n} x_i",
        r"\begin{bmatrix} a & b \\ c & d \end{bmatrix}",
    ] {
        let source =
            format!("A paragraph above.\n\nBefore ${equation}$ after.\n\nThe next paragraph.\n");
        let (_directory, ctx, mut app) = fixture(&source);
        app.execute(&ctx, Command::MarkdownPreview);
        for theme in [Theme::default(), Theme::paper()] {
            app.set_theme(&ctx, theme);
            let output = finish_media(&ctx, &mut app, 1);
            let baselines = app.markdown.media.baselines();
            let (image, baseline) = output
                .shapes
                .iter()
                .find_map(|s| {
                    let egui::Shape::Mesh(mesh) = &s.shape else {
                        return None;
                    };
                    let baseline = *baselines.get(&mesh.texture_id)?;
                    let bounds = mesh.vertices.iter().fold(egui::Rect::NOTHING, |r, v| {
                        r.union(egui::Rect::from_min_max(v.pos, v.pos))
                    });
                    Some((bounds, baseline))
                })
                .expect("equation image");
            for text in ["Before ", " after."] {
                let baseline_y = output
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text() == text => {
                            Some(t.pos.y + t.galley.rows[0].glyphs[0].pos.y)
                        }
                        _ => None,
                    })
                    .unwrap();
                assert!(
                    (baseline_y - image.top() - baseline).abs() <= 1.5,
                    "{equation}: text baseline {baseline_y}, math baseline {}, image {image:?}, labels {:?}",
                    image.top() + baseline,
                    output.shapes.iter().filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text().contains("Before") => Some((&t.galley.job, t.pos, &t.galley.rect)),
                        _ => None,
                    }).collect::<Vec<_>>()
                );
            }
            assert!(rect(&output, "The next paragraph.").top() > image.bottom());
            assert!(image.top() > rect(&output, "A paragraph above.").bottom());
            assert_eq!(app.active().page.text, source);
        }
    }
}

#[test]
fn markdown_wrapped_prose_keeps_the_last_line_aligned_with_inline_math() {
    for font_size in [14.0, 22.0] {
        let prefix = "A paragraph with enough words to wrap before the equation. ".repeat(4);
        let source = format!("{prefix}$\\frac{{a_i}}{{b_j}}$ after.\n");
        let (_directory, ctx, mut app) = fixture(&source);
        app.settings.font_size = font_size;
        app.execute(&ctx, Command::MarkdownPreview);
        let output = finish_media(&ctx, &mut app, 1);
        let baseline = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == prefix => {
                    assert!(t.galley.rows.len() > 1);
                    let row = t.galley.rows.last().unwrap();
                    Some(t.pos.y + row.pos.y + row.glyphs.last().unwrap().pos.y)
                }
                _ => None,
            })
            .unwrap();
        let baselines = app.markdown.media.baselines();
        let image_baseline = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Mesh(m) => baselines
                    .get(&m.texture_id)
                    .map(|b| m.vertices[0].pos.y + b),
                _ => None,
            })
            .unwrap();
        assert!(
            (baseline - image_baseline).abs() <= 1.5,
            "font {font_size}: prose {baseline}, equation {image_baseline}"
        );
        assert_eq!(app.active().page.text, source);
    }
}

#[test]
fn markdown_styled_text_and_link_punctuation_wrap_as_continuous_prose() {
    let source = "A calm reading surface for **important ideas**, clear [references](https://example.com), and equations that belong with the text.\n";
    let (_directory, ctx, mut app) = fixture(source);
    app.execute(&ctx, Command::MarkdownPreview);
    let size = egui::vec2(720.0, 820.0);
    for _ in 0..3 {
        frame_size(&ctx, &mut app, vec![], size);
    }
    let output = frame_size(&ctx, &mut app, vec![], size);
    let paragraph = output.shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == "A calm reading surface for important ideas, clear references, and equations that belong with the text." => Some(&t.galley),
        _ => None,
    }).expect("one continuous styled paragraph");
    assert!(paragraph.rows.len() > 1);
    assert!(paragraph
        .rows
        .iter()
        .all(|row| !row.text().trim_start().starts_with(',')));
    let link_at = paragraph.text().find("references").unwrap();
    let link = paragraph
        .job
        .sections
        .iter()
        .find(|s| s.byte_range.contains(&egui::text::ByteIndex(link_at)))
        .unwrap()
        .format
        .color;
    assert_ne!(link, app.theme.text.color());
    assert!(Theme::contrast(Rgb::new(link.r(), link.g(), link.b()), app.theme.surface) >= 4.5);
    assert_eq!(app.active().page.text, source);
}

#[test]
fn markdown_display_equations_are_centered_and_keep_following_paragraphs_separate() {
    let source = "# Equations\n\nBefore the equation.\n\n$$\n\\frac{1}{2} + x^2\n$$\n\nAfter the equation.\n";
    let (_directory, ctx, mut app) = fixture(source);
    app.execute(&ctx, Command::MarkdownPreview);
    let output = finish_media(&ctx, &mut app, 1);
    let textures = app.markdown.media.textures();
    let equation = ctx
        .tessellate(output.shapes.clone(), 1.0)
        .iter()
        .find_map(|s| {
            let egui::epaint::Primitive::Mesh(mesh) = &s.primitive else {
                return None;
            };
            textures.contains_key(&mesh.texture_id).then(|| {
                mesh.vertices.iter().fold(egui::Rect::NOTHING, |r, v| {
                    r.union(egui::Rect::from_min_max(v.pos, v.pos))
                })
            })
        })
        .unwrap();
    let viewport = output
        .shapes
        .iter()
        .find(|s| text_rect(&s.shape, "Before the equation.").is_some())
        .unwrap()
        .clip_rect;
    assert!(
        (equation.center().x - viewport.center().x).abs() < 12.0,
        "{equation:?} in {viewport:?}"
    );
    assert!(equation.top() > rect(&output, "Before the equation.").bottom());
    assert!(rect(&output, "After the equation.").top() > equation.bottom());
}

#[test]
fn markdown_math_keeps_its_baseline_inside_lists_quotes_and_tables() {
    let source = "- List before $\\frac{a_i}{b_j}$ after.\n\n> Quote before $\\begin{bmatrix} a & b \\\\ c & d \\end{bmatrix}$ after.\n\n| Container | Content |\n| --- | --- |\n| Cell | Cell before $\\frac{a_i}{b_j}$ after. |\n\nA paragraph after the containers.\n";
    let (_directory, ctx, mut app) = fixture(source);
    app.execute(&ctx, Command::MarkdownPreview);
    let output = finish_media(&ctx, &mut app, 2);
    let baselines = app.markdown.media.baselines();
    let images: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|s| {
            let egui::Shape::Mesh(mesh) = &s.shape else {
                return None;
            };
            let baseline = *baselines.get(&mesh.texture_id)?;
            Some((mesh.vertices[0].pos.y + baseline, mesh.vertices[0].pos.x))
        })
        .collect();
    for label in ["List before ", "Quote before ", "Cell before "] {
        let (baseline, left) = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some((t.pos.y + t.galley.rows[0].glyphs[0].pos.y, t.pos.x))
                }
                _ => None,
            })
            .unwrap();
        assert!(
            images
                .iter()
                .any(|&(y, x)| (baseline - y).abs() <= 1.5 && x > left),
            "{label}: {baseline} versus {images:?}"
        );
    }
    rect(&output, "A paragraph after the containers.");
    assert_eq!(app.active().page.text, source);
}

#[test]
fn markdown_wide_equations_scroll_locally_without_shrinking_or_widening_prose() {
    let equation = "x + ".repeat(80) + "y";
    let source =
        format!("# Wide equation\n\n$$\n{equation}\n$$\n\nA paragraph after the wide equation.\n");
    let (_directory, ctx, mut app) = fixture(&source);
    app.execute(&ctx, Command::MarkdownPreview);
    let output = finish_media(&ctx, &mut app, 1);
    let textures = app.markdown.media.textures();
    let primitives = ctx.tessellate(output.shapes.clone(), 1.0);
    let figures: Vec<_> = primitives.iter().filter(|p| matches!(&p.primitive, egui::epaint::Primitive::Mesh(m) if textures.contains_key(&m.texture_id))).collect();
    assert!(
        textures.len() > 1,
        "wide raster should use multiple texture tiles"
    );
    let side = ctx.input(|i| i.max_texture_side);
    assert!(textures
        .values()
        .all(|image| image.resolution()[0] <= side && image.resolution()[1] <= side));
    let bounds = figures.iter().fold(egui::Rect::NOTHING, |bounds, p| {
        let egui::epaint::Primitive::Mesh(mesh) = &p.primitive else {
            unreachable!()
        };
        mesh.vertices.iter().fold(bounds, |r, v| {
            r.union(egui::Rect::from_min_max(v.pos, v.pos))
        })
    });
    assert!(bounds.width() > 900.0 && figures.iter().all(|p| p.clip_rect.width() < 1050.0));
    assert!(rect(&output, "A paragraph after the wide equation.").left() < 300.0);
    assert_eq!(app.active().page.text, source);
}

#[test]
fn markdown_heading_math_matches_heading_type_and_coexists_with_body_math() {
    let source = "# Before $x^2$ after.\n\nA paragraph $y$.\n";
    let (_directory, ctx, mut app) = fixture(source);
    app.execute(&ctx, Command::MarkdownPreview);
    let output = finish_media(&ctx, &mut app, 2);
    let baselines = app.markdown.media.baselines();
    let images: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|s| {
            let egui::Shape::Mesh(mesh) = &s.shape else {
                return None;
            };
            Some(mesh.vertices[0].pos.y + baselines.get(&mesh.texture_id)?)
        })
        .collect();
    for label in ["Before ", " after."] {
        let y = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.pos.y + t.galley.rows[0].glyphs[0].pos.y)
                }
                _ => None,
            })
            .unwrap();
        assert!(
            images.iter().any(|baseline| (baseline - y).abs() <= 1.5),
            "{label}: {y} versus {images:?}"
        );
    }
    let textures: std::collections::HashSet<_> =
        app.markdown.media.textures().into_keys().collect();
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    assert_eq!(
        textures,
        app.markdown.media.textures().into_keys().collect()
    );
    assert_eq!(app.active().page.text, source);
}

#[test]
fn markdown_oversized_inline_math_wraps_into_its_own_scrollable_row() {
    let source = format!(
        "Before ${}y$ after.\n\nAnother paragraph.\n",
        "x + ".repeat(80)
    );
    let (_directory, ctx, mut app) = fixture(&source);
    app.execute(&ctx, Command::MarkdownPreview);
    let output = finish_media(&ctx, &mut app, 1);
    let before = rect(&output, "Before ");
    let after = rect(&output, " after.");
    assert!(after.top() > before.bottom());
    assert!(after.left() < 400.0 && rect(&output, "Another paragraph.").left() < 400.0);
    assert!(app.markdown.media.textures().len() > 1);
    assert_eq!(app.active().page.text, source);
}

#[test]
fn markdown_prose_edits_reuse_equations_and_removed_equations_release_textures() {
    let source = "A paragraph.\n\nInline $x^2$.\n";
    let (_directory, ctx, mut app) = fixture(source);
    app.execute(&ctx, Command::MarkdownPreview);
    finish_media(&ctx, &mut app, 1);
    let before: std::collections::HashSet<_> = app.markdown.media.textures().into_keys().collect();
    let index = app.workspace.active;
    app.workspace.open[index].page.text = source.replace("A paragraph.", "An edited paragraph.");
    app.workspace.edit(index, source).unwrap();
    finish_media(&ctx, &mut app, 1);
    assert_eq!(before, app.markdown.media.textures().into_keys().collect());
    let old = app.active().page.text.clone();
    app.workspace.open[index].page.text = "Only prose remains.".into();
    app.workspace.edit(index, &old).unwrap();
    frame(&ctx, &mut app, vec![]);
    assert!(app.markdown.media.textures().is_empty());
}

#[test]
fn markdown_contents_navigates_without_moving_the_source_caret() {
    let source = format!(
        "# Start\n\n{}\n\n## Destination\n\nTarget paragraph.\n",
        "A paragraph with enough content to scroll. ".repeat(200)
    );
    let (_directory, ctx, mut app) = fixture(&source);
    let caret = (app.active().view.anchor, app.active().view.head);
    app.execute(&ctx, Command::MarkdownPreview);
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    click_label(&ctx, &mut app, "Contents");
    click_label(&ctx, &mut app, "Destination");
    for _ in 0..4 {
        frame(&ctx, &mut app, vec![]);
    }
    let output = frame(&ctx, &mut app, vec![]);
    let destination = rect(&output, "Destination");
    assert!(
        destination.top() > 100.0 && destination.bottom() < 760.0,
        "{destination:?}"
    );
    assert_eq!((app.active().view.anchor, app.active().view.head), caret);
    assert_eq!(app.active().page.text, source);
}

#[test]
fn markdown_comments_are_hidden_and_code_samples_remain_literal() {
    let source = "# Heading\n\n<!--hedit-markdown-figure:0-->\n\n<!--\nHidden secret\n-->\n\nA visible paragraph.\n\n```html\n<!--hedit-markdown-anchor:0-->\n```\n";
    let (_directory, ctx, mut app) = fixture(source);
    app.execute(&ctx, Command::MarkdownPreview);
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
    let output = frame(&ctx, &mut app, vec![]);
    assert!(output
        .shapes
        .iter()
        .all(|s| text_rect(&s.shape, "<!--hedit-markdown-figure:0-->\n").is_none()));
    rect(&output, "A visible paragraph.");
    assert!(output.shapes.iter().all(
        |s| !matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("Hidden secret"))
    ));
    rect(&output, "<!--hedit-markdown-anchor:0-->");
    assert!(!app.markdown.media.pending());
}

#[test]
fn markdown_equation_context_menu_copies_notation_without_editing_the_document() {
    let source = "A formula $x^2$.\n";
    let (_directory, ctx, mut app) = fixture(source);
    app.execute(&ctx, Command::MarkdownPreview);
    let output = finish_media(&ctx, &mut app, 1);
    let textures = app.markdown.media.textures();
    let point = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Mesh(mesh) if textures.contains_key(&mesh.texture_id) => {
                Some((mesh.vertices[0].pos + mesh.vertices[2].pos.to_vec2()) / 2.0)
            }
            _ => None,
        })
        .unwrap();
    let event = |pos, button, pressed| egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        &ctx,
        &mut app,
        vec![
            egui::Event::PointerMoved(point),
            event(point, egui::PointerButton::Secondary, true),
        ],
    );
    frame(
        &ctx,
        &mut app,
        vec![event(point, egui::PointerButton::Secondary, false)],
    );
    let menu = frame(&ctx, &mut app, vec![]);
    let copy = rect(&menu, "Copy source").center();
    frame(
        &ctx,
        &mut app,
        vec![
            egui::Event::PointerMoved(copy),
            event(copy, egui::PointerButton::Primary, true),
        ],
    );
    let copied = frame(
        &ctx,
        &mut app,
        vec![event(copy, egui::PointerButton::Primary, false)],
    );
    assert!(copied
        .platform_output
        .commands
        .iter()
        .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == "x^2")));
    assert_eq!(app.active().page.text, source);
    assert!(!app.active().page.info.dirty);
}

const READER_SAMPLE: &str = r#"# Notes worth reading

A calm reading surface for **important ideas**, clear [references](https://example.com), and equations that belong with the text. Inline $E = mc^2$ and $\frac{a_i}{b_j}$ share the surrounding baseline.

## From an idea to an equation

Text keeps a comfortable line length, even in a wide window. Display equations have their own space, while the next paragraph continues naturally.

$$
\int_0^1 x^2\,dx = \frac{1}{3}
$$

> A useful note can contain **emphasis**, a list, and mathematics without changing the layout of the rest of the document.
>
> - Keep the context close.
> - Keep the hierarchy clear.

| Surface | Behavior |
| :--- | :--- |
| Prose | Comfortable type, spacing, and a bounded reading column |
| Equations | Native rendering with a real mathematical baseline |

```rust
fn main() {
    println!("A native Markdown reader");
}
```
"#;

#[test]
#[ignore = "writes reader layout screenshots to HEDIT_PREVIEW_DIR"]
fn export_markdown_reader_previews() {
    let output = PathBuf::from(std::env::var_os("HEDIT_PREVIEW_DIR").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    for (theme, name) in [(Theme::default(), "dark"), (Theme::paper(), "light")] {
        for (command, layout, size) in [
            (
                Command::MarkdownPreview,
                "preview",
                egui::vec2(1280.0, 1100.0),
            ),
            (Command::MarkdownSplit, "split", egui::vec2(1280.0, 1100.0)),
            (Command::MarkdownSplit, "compact", egui::vec2(720.0, 1000.0)),
        ] {
            let (_directory, ctx, mut app) = fixture(READER_SAMPLE);
            app.set_theme(&ctx, theme.clone());
            app.execute(&ctx, command);
            finish_media(&ctx, &mut app, 3);
            for _ in 0..4 {
                frame_size(&ctx, &mut app, vec![], size);
            }
            let rendered = frame_size(&ctx, &mut app, vec![], size);
            std::fs::write(
                output.join(format!("markdown-reader-{name}-{layout}.ppm")),
                super::rtl_tests::rasterize_with_textures(
                    &ctx,
                    rendered,
                    size,
                    1.0,
                    &app.markdown.media.textures(),
                ),
            )
            .unwrap();
        }
    }
}
