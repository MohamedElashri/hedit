//! Geometry regressions and visual fixtures for the shared Markdown renderer.
use super::markdown_tests::{exact_text_shape as text, fixture, render_preview as render};
use super::tests::frame_size;
use super::*;

#[test]
fn markdown_inline_code_uses_the_surrounding_type_size() {
    for font_size in [14.0, 22.0, 29.0] {
        let output = render(
            "Before `code` after.\n\n# Before `code` after.\n",
            font_size,
            egui::vec2(1280.0, 1100.0),
        );
        let paragraphs: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Before code after." => Some(&t.galley),
                _ => None,
            })
            .collect();
        assert_eq!(paragraphs.len(), 2);
        for galley in paragraphs {
            let prose = &galley.job.sections[0].format;
            let code = &galley.job.sections[1].format;
            assert_eq!(
                code.font_id.size, prose.font_id.size,
                "inline code must scale with its paragraph or heading"
            );
            let row = &galley.rows[0];
            let before = &row.glyphs[0];
            let code = &row.glyphs[7];
            assert!(
                (before.pos.y - code.pos.y).abs() <= 1.0,
                "code and prose must share a baseline: {row:?}"
            );
            assert!(
                (row.pos.y + code.logical_rect().center().y - row.rect().center().y).abs() <= 1.0,
                "code background must be centered in the line: {row:?}"
            );
        }
    }
}

#[test]
fn markdown_wrapped_code_keeps_the_surrounding_line_spacing() {
    let code = "inline code ".repeat(30);
    let (_directory, ctx, mut app) = fixture(&format!("`{code}`"));
    app.execute(&ctx, Command::MarkdownPreview);
    for font_size in [14.0, 22.0, 29.0] {
        for scale in [1.0, 1.5, 2.0] {
            ctx.set_pixels_per_point(scale);
            app.settings.font_size = font_size;
            let size = egui::vec2(720.0, 1600.0);
            for _ in 0..4 {
                frame_size(&ctx, &mut app, vec![], size);
            }
            let output = frame_size(&ctx, &mut app, vec![], size);
            let code = &text(&output, &code).galley;
            let line_height = font_size.clamp(10.0, 32.0) * 1.6;
            assert!(code.rows.len() > 2);
            for row in &code.rows {
                assert!(
                    (row.rect().height() - line_height).abs() <= 1.0,
                    "code-only rows must retain prose spacing at scale {scale}: {} versus {line_height}",
                    row.rect().height()
                );
                assert!(
                    (row.pos.y + row.glyphs[0].logical_rect().center().y - row.rect().center().y)
                        .abs()
                        <= 1.0
                );
            }
            for pair in code.rows.windows(2) {
                assert!(
                    (pair[1].pos.y + pair[1].glyphs[0].pos.y
                        - pair[0].pos.y
                        - pair[0].glyphs[0].pos.y
                        - line_height)
                        .abs()
                        <= 1.0,
                    "wrapped baselines must remain evenly spaced"
                );
            }
        }
    }
}

#[test]
fn markdown_wrapped_code_keeps_link_targets_and_native_copying() {
    for linked in [false, true] {
        let code = "code words ".repeat(18);
        let source = if linked {
            format!("[`{code}`](target.txt)")
        } else {
            format!("`{code}`")
        };
        let (directory, ctx, mut app) = fixture(&source);
        let target = directory.path().join("target.txt");
        std::fs::write(&target, "Opened from wrapped code.").unwrap();
        app.execute(&ctx, Command::MarkdownPreview);
        let size = egui::vec2(720.0, 1400.0);
        for _ in 0..4 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        let output = frame_size(&ctx, &mut app, vec![], size);
        let shape = text(&output, &code);
        let first = &shape.galley.rows[0];
        let first = first.glyphs[0]
            .logical_rect()
            .translate(shape.pos.to_vec2() + first.pos.to_vec2());
        let last = shape.galley.rows.last().unwrap();
        let last = last
            .glyphs
            .last()
            .unwrap()
            .logical_rect()
            .translate(shape.pos.to_vec2() + last.pos.to_vec2());
        assert!(shape.galley.rows.len() > 1);
        if linked {
            super::tests::click_at(&ctx, &mut app, last.center(), size);
            super::tests::finish_app_job(&mut app, &ctx);
            assert_eq!(
                app.active().page.info.path.as_deref(),
                std::fs::canonicalize(target).unwrap().to_str()
            );
        } else {
            let start = egui::pos2(first.left() + 0.1, first.center().y);
            let end = egui::pos2(last.right() - 0.1, last.center().y);
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame_size(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(start), button(start, true)],
                size,
            );
            frame_size(&ctx, &mut app, vec![egui::Event::PointerMoved(end)], size);
            frame_size(&ctx, &mut app, vec![button(end, false)], size);
            let output = frame_size(&ctx, &mut app, vec![egui::Event::Copy], size);
            assert!(output.platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::CopyText(value) if value == &code)), "wrapped inline code must retain native selection and exact source text copying");
            assert_eq!(app.active().page.text, source);
        }
    }
}

#[test]
fn markdown_table_images_do_not_shift_later_columns() {
    let source = "| Image | Label |\n| --- | --- |\n| ![Wide](wide.png) | Beside image |\n| Plain | Beside text |\n";
    let (directory, ctx, mut app) = fixture(source);
    image::RgbaImage::from_pixel(800, 80, image::Rgba([80, 120, 160, 255]))
        .save(directory.path().join("wide.png"))
        .unwrap();
    app.execute(&ctx, Command::MarkdownPreview);
    let size = egui::vec2(720.0, 1100.0);
    let started = Instant::now();
    loop {
        frame_size(&ctx, &mut app, vec![], size);
        let uri = format!("hedit-markdown://{}/wide.png", app.active().view.id);
        if matches!(
            ctx.try_load_image(&uri, egui::load::SizeHint::default()),
            Ok(egui::load::ImagePoll::Ready { .. })
        ) {
            for _ in 0..4 {
                frame_size(&ctx, &mut app, vec![], size);
            }
            let output = frame_size(&ctx, &mut app, vec![], size);
            let beside_image = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Beside image" => Some(t.pos.x),
                _ => None,
            });
            assert!(
                (beside_image.expect("second cell must remain visible")
                    - text(&output, "Beside text").pos.x)
                    .abs()
                    <= 1.0,
                "an image must not expand only its own row's first column"
            );
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "image must finish loading"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn markdown_table_footnotes_stay_in_the_text_flow() {
    let output = render(
        "| Header |\n| --- |\n| Before[^note] after |\n\n[^note]: A footnote.\n",
        14.0,
        egui::vec2(1280.0, 1100.0),
    );
    let galley = &text(&output, "Beforenote after").galley;
    assert_eq!(galley.rows.len(), 1, "footnotes must stay on the same row");
    assert!(
        galley.job.sections[1].format.font_id.size < galley.job.sections[0].format.font_id.size
    );
    assert_eq!(galley.job.sections[1].format.valign, egui::Align::TOP);
}

#[test]
fn markdown_arabic_inline_media_does_not_cover_text() {
    let source = "قَبْلَ $x+1$ بَيْنَ ![صُورَةٌ](marker.png) بَعْدَ\n";
    let (directory, ctx, mut app) = fixture(source);
    image::RgbaImage::from_pixel(40, 18, image::Rgba([80, 120, 160, 255]))
        .save(directory.path().join("marker.png"))
        .unwrap();
    app.execute(&ctx, Command::MarkdownPreview);
    super::markdown_tests::finish_media(&ctx, &mut app, 1);
    let size = egui::vec2(1280.0, 900.0);
    let uri = format!("hedit-markdown://{}/marker.png", app.active().view.id);
    let start = Instant::now();
    let image = loop {
        frame_size(&ctx, &mut app, vec![], size);
        if let Ok(egui::load::TexturePoll::Ready { texture }) = ctx.try_load_texture(
            &uri,
            egui::TextureOptions::LINEAR,
            egui::load::SizeHint::default(),
        ) {
            break texture.id;
        }
        assert!(start.elapsed() < Duration::from_secs(3), "image must load");
        thread::sleep(Duration::from_millis(5));
    };
    let output = frame_size(&ctx, &mut app, vec![], size);
    let textures = app.markdown.media.textures();
    let mut bounds: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Rect(rect) if rect.fill_texture_id() == image => Some(rect.rect),
            egui::Shape::Mesh(mesh)
                if mesh.texture_id == image || textures.contains_key(&mesh.texture_id) =>
            {
                Some(mesh.vertices.iter().fold(egui::Rect::NOTHING, |bounds, v| {
                    bounds.union(egui::Rect::from_min_max(v.pos, v.pos))
                }))
            }
            _ => None,
        })
        .collect();
    assert_eq!(bounds.len(), 2, "expected the equation and local image");
    let mut text_top = None;
    for label in ["قَبْلَ ", " بَيْنَ ", " بَعْدَ"] {
        let shape = text(&output, label);
        let row = &shape.galley.rows[0];
        let origin = shape.pos.to_vec2() + row.pos.to_vec2();
        let rect = row.glyphs.iter().fold(egui::Rect::NOTHING, |bounds, g| {
            bounds.union(g.logical_rect().translate(origin))
        });
        let top = text_top.get_or_insert(rect.top());
        assert!((rect.top() - *top).abs() <= 1.0, "{label} must stay inline");
        bounds.push(rect);
    }
    bounds.sort_by(|left, right| left.left().total_cmp(&right.left()));
    for pair in bounds.windows(2) {
        assert!(pair[0].right() <= pair[1].left() + 1.0, "overlap: {pair:?}");
    }
}

#[test]
fn markdown_nested_inline_styles_restore_the_outer_formatting() {
    for (source, kind) in [
        ("**Outer __inner__ tail** plain.", "strong"),
        ("*Outer _inner_ tail* plain.", "emphasis"),
        ("~~Outer ~~inner~~ tail~~ plain.", "strike"),
    ] {
        let output = render(source, 14.0, egui::vec2(1280.0, 1100.0));
        let galley = &text(&output, "Outer inner tail plain.").galley;
        let styled = |needle: &str| {
            let at = galley.text().find(needle).unwrap();
            let format = &galley
                .job
                .sections
                .iter()
                .find(|s| s.byte_range.contains(&egui::text::ByteIndex(at)))
                .unwrap()
                .format;
            match kind {
                "strong" => {
                    format.font_id.family == egui::FontFamily::Name("hedit-reader-strong".into())
                }
                "emphasis" => {
                    format.font_id.family == egui::FontFamily::Name("hedit-reader-emphasis".into())
                }
                _ => format.strikethrough.width > 0.0,
            }
        };
        for span in ["Outer", "inner", "tail"] {
            assert!(styled(span), "{kind} lost on {span}");
        }
        assert!(
            !styled("plain"),
            "{kind} must end at its own closing delimiter"
        );
    }
}

#[test]
fn markdown_table_headers_keep_their_weight_after_inline_styles() {
    let output = render(
        "| **Bold** tail | _Italic_ tail |\n| --- | --- |\n| Plain | Also plain |\n",
        14.0,
        egui::vec2(1280.0, 1100.0),
    );
    for label in ["Bold tail", "Italic tail"] {
        assert!(
            text(&output, label)
                .galley
                .job
                .sections
                .iter()
                .all(|s| s.format.font_id.family
                    == egui::FontFamily::Name("hedit-reader-strong".into())
                    || s.format.font_id.family
                        == egui::FontFamily::Name("hedit-reader-strong-emphasis".into())),
            "header must remain semibold throughout {label}"
        );
    }
    for label in ["Plain", "Also plain"] {
        assert!(text(&output, label)
            .galley
            .job
            .sections
            .iter()
            .all(|s| s.format.font_id.family == egui::FontFamily::Name("hedit-reader".into())));
    }
}

#[test]
fn markdown_tables_size_short_columns_and_reserve_wrapped_row_height() {
    let short = render(
        "| Key | Value |\n| --- | --- |\n| a | b |\n",
        14.0,
        egui::vec2(1280.0, 2000.0),
    );
    let value = text(&short, "Value");
    assert!(
        value.pos.x + value.galley.size().x < 500.0,
        "a two-word table must not stretch to page width"
    );
    let long = "Words that wrap within one cell and must never overlap the next row. ".repeat(3);
    let source = format!(
        "| First | Second | Third |\n| --- | --- | --- |\n| Top | {long} | Side |\n| Next | Below | End |\n\nAfter table.\n"
    );
    for (font, size) in [
        (14.0, egui::vec2(1280.0, 1600.0)),
        (22.0, egui::vec2(720.0, 2000.0)),
    ] {
        let output = render(&source, font, size);
        let cell = text(&output, long.trim_end());
        let short_cell = text(&output, "Top");
        assert!(
            cell.pos.x - short_cell.pos.x < 140.0 * font / 14.0,
            "short keys do not consume half of the table"
        );
        assert!(cell.galley.rows.len() > 1);
        let bottom = cell.pos.y + cell.galley.rect.bottom();
        for label in ["Next", "Below", "End", "After table."] {
            assert!(
                text(&output, label).pos.y > bottom,
                "{label} overlaps wrapped table cell ending at {bottom}"
            );
        }
        assert!(
            (short_cell.pos.y - cell.pos.y).abs() <= 1.0,
            "cells must align to the top of a row"
        );
    }
}

#[test]
fn markdown_tables_honor_column_alignment_and_keep_empty_cells() {
    let source = "| Left | Center | Right |\n| :--- | :---: | ---: |\n| A | B | C |\n| D | | F |\n| G | H | I |\n";
    let output = render(source, 14.0, egui::vec2(1280.0, 1100.0));
    let bounds = |label| {
        let t = text(&output, label);
        t.galley.rect.translate(t.pos.to_vec2())
    };
    assert!((bounds("Left").left() - bounds("A").left()).abs() <= 1.0);
    assert!(
        (bounds("Center").center().x - bounds("B").center().x).abs() <= 1.0,
        "center-aligned column"
    );
    assert!(
        (bounds("Right").right() - bounds("C").right()).abs() <= 1.0,
        "right-aligned column"
    );
    assert!(
        (bounds("C").right() - bounds("F").right()).abs() <= 1.0,
        "empty middle cell must keep the last column in place"
    );
    assert!((bounds("F").right() - bounds("I").right()).abs() <= 1.0);
}

#[test]
fn markdown_table_alignment_is_shared_by_short_and_long_rows() {
    let long =
        "A long description that should stay in its own column and share the header alignment.";
    let source = format!(
        "| Option | Description | Default |\n| :--- | :---: | ---: |\n| `font_size` | {long} | `14` |\n| A longer option name | Short | 123 |\n"
    );
    let output = render(&source, 14.0, egui::vec2(1280.0, 1100.0));
    let center = |label| {
        let shape = text(&output, label);
        shape.pos.x + shape.galley.rect.center().x
    };
    assert!(
        (center("Description") - center(long)).abs() <= 1.0,
        "{} versus {}",
        center("Description"),
        center(long)
    );
    assert!((center("Short") - center(long)).abs() <= 1.0);
}

#[test]
fn markdown_arabic_table_defaults_to_reading_direction_but_honors_alignment() {
    let output = render(
        "| العُنْوَانُ الطَّوِيلُ | وَصْفٌ طَوِيلٌ |\n| --- | :--- |\n| سَطْرٌ | خَطٌّ |\n",
        14.0,
        egui::vec2(1280.0, 1100.0),
    );
    let bounds = |label| {
        let shape = text(&output, label);
        let row = &shape.galley.rows[0];
        let origin = shape.pos.to_vec2() + row.pos.to_vec2();
        row.glyphs
            .iter()
            .fold(egui::Rect::NOTHING, |bounds, glyph| {
                bounds.union(glyph.logical_rect().translate(origin))
            })
    };
    assert!((bounds("العُنْوَانُ الطَّوِيلُ").right() - bounds("سَطْرٌ").right()).abs() <= 1.0);
    assert!((bounds("وَصْفٌ طَوِيلٌ").left() - bounds("خَطٌّ").left()).abs() <= 1.0);
}

#[test]
fn markdown_aligned_table_links_keep_their_click_targets() {
    for alignment in [":---:", "---:"] {
        let source = format!("| Header |\n| {alignment} |\n| [Read file](target.txt) |\n");
        let (directory, ctx, mut app) = fixture(&source);
        let target = directory.path().join("target.txt");
        std::fs::write(&target, "Opened from an aligned cell.").unwrap();
        app.execute(&ctx, Command::MarkdownPreview);
        let size = egui::vec2(1280.0, 1100.0);
        for _ in 0..4 {
            frame_size(&ctx, &mut app, vec![], size);
        }
        let output = frame_size(&ctx, &mut app, vec![], size);
        let link = text(&output, "Read file");
        let position = link.galley.rect.translate(link.pos.to_vec2()).center();
        super::tests::click_at(&ctx, &mut app, position, size);
        super::tests::finish_app_job(&mut app, &ctx);
        assert_eq!(
            app.active().page.info.path.as_deref(),
            std::fs::canonicalize(target).unwrap().to_str()
        );
    }
}

#[test]
fn markdown_wide_tables_scroll_without_widening_following_prose() {
    let header = (0..12)
        .map(|i| format!("Column {i}"))
        .collect::<Vec<_>>()
        .join(" | ");
    let source = format!(
        "| {header} |\n| {} |\n| {} |\n\nFollowing prose.\n",
        ["---"; 12].join(" | "),
        ["Value"; 12].join(" | ")
    );
    let (_directory, ctx, mut app) = fixture(&source);
    app.execute(&ctx, Command::MarkdownPreview);
    let size = egui::vec2(720.0, 1100.0);
    for _ in 0..4 {
        frame_size(&ctx, &mut app, vec![], size);
    }
    let output = frame_size(&ctx, &mut app, vec![], size);
    let after = text(&output, "Following prose.");
    assert!(after.pos.x < 300.0 && after.pos.x + after.galley.size().x < 720.0);
    let after_position = after.pos;
    let first = text(&output, "Column 0");
    let hover = first.pos + first.galley.rect.center().to_vec2();
    frame_size(
        &ctx,
        &mut app,
        vec![
            egui::Event::PointerMoved(hover),
            egui::Event::MouseWheel {
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(-2000.0, 0.0),
                modifiers: Modifiers::NONE,
            },
        ],
        size,
    );
    for _ in 0..4 {
        frame_size(&ctx, &mut app, vec![], size);
    }
    let output = frame_size(&ctx, &mut app, vec![], size);
    let last = text(&output, "Column 11");
    assert!(
        last.pos.x + last.galley.rect.right() < 720.0,
        "last column is reachable by scrolling"
    );
    assert_eq!(
        text(&output, "Following prose.").pos,
        after_position,
        "horizontal table scrolling must not move following prose"
    );
}

const LAYOUT_SAMPLE: &str = r#"# Markdown layout sample

Before `inline code` after, with **bold**, _italic_ and [a link](https://example.com).
Same letters: Hgjy `Hgjy` Hgjy. Adjacent `one` `two` and punctuation `three`, done.

## Heading with `code`

| Option | Description | Default |
| :--- | :---: | ---: |
| `font_size` | A long description that should wrap over several lines without touching its neighbours. | `14` |
| Next row | Short | 123 |
| Empty neighbour | | 456 |
| **Bold and _nested_ still bold** | A<br>hard break | 789 |

After the table, ordinary prose stays in the reading column.

- Before `list code` after.
- **Bold with **nested bold** still bold**, and _italic with *nested italic* still italic_.

> Before `quote code` after, and **important text**.

Last paragraph stays separate.
"#;

#[test]
#[ignore = "writes Markdown layout screenshots to HEDIT_PREVIEW_DIR"]
fn export_markdown_layout_previews() {
    let output = PathBuf::from(std::env::var_os("HEDIT_PREVIEW_DIR").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    for (theme, name) in [(Theme::default(), "dark"), (Theme::paper(), "light")] {
        for (command, layout, size) in [
            (
                Command::MarkdownPreview,
                "preview",
                egui::vec2(1280.0, 1100.0),
            ),
            (Command::MarkdownSplit, "compact", egui::vec2(720.0, 1100.0)),
        ] {
            let (_directory, ctx, mut app) = fixture(LAYOUT_SAMPLE);
            app.set_theme(&ctx, theme.clone());
            app.execute(&ctx, command);
            for _ in 0..5 {
                frame_size(&ctx, &mut app, vec![], size);
            }
            let rendered = frame_size(&ctx, &mut app, vec![], size);
            std::fs::write(
                output.join(format!("markdown-layout-{name}-{layout}.ppm")),
                super::rtl_tests::rasterize(&ctx, rendered, size, 1.0),
            )
            .unwrap();
        }
    }
}
