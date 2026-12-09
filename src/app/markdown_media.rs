//! Cached native equation and Mermaid rendering, performed off the UI thread.
use super::markdown::{PixelBudget, PixelReservation, PreviewImageError, PIXEL_LIMIT};
use super::*;
use std::{collections::HashMap, sync::Mutex};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum Kind {
    InlineMath,
    DisplayMath,
    Mermaid,
}

#[derive(Clone)]
pub(super) struct Figure {
    pub kind: Kind,
    pub source: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct Key {
    document: u64,
    kind: Kind,
    source: String,
    size: u16,
    color: [u8; 4],
    dark: bool,
}

pub(super) struct Raster {
    pub image: egui::ColorImage,
    pub size: egui::Vec2,
    /// Distance from the image top to the TeX baseline, in logical points.
    pub baseline: Option<f32>,
}

struct Entry {
    result: Option<Result<Arc<Raster>, PreviewImageError>>,
    tiles: Vec<Tile>,
    reservation: Option<PixelReservation>,
}

struct Tile {
    texture: egui::TextureHandle,
    rect: egui::Rect,
    #[cfg(test)]
    image: egui::ColorImage,
}

#[derive(Default)]
pub(super) struct Media {
    entries: Mutex<HashMap<Key, Arc<Mutex<Entry>>>>,
    working: Arc<std::sync::atomic::AtomicUsize>,
    appearance: Mutex<Option<(u32, [u8; 4], bool)>>,
    pixels: Arc<PixelBudget>,
}

impl Media {
    pub(super) fn with_budget(pixels: Arc<PixelBudget>) -> Self {
        Self {
            pixels,
            ..Self::default()
        }
    }

    pub(super) fn set_appearance(&self, size: f32, color: egui::Color32, dark: bool) {
        let current = (size.to_bits(), color.to_array(), dark);
        let mut appearance = self.appearance.lock().unwrap();
        if *appearance != Some(current) {
            self.entries.lock().unwrap().clear();
            *appearance = Some(current);
        }
    }
    pub(super) fn inline_height(
        &self,
        ui: &egui::Ui,
        document: u64,
        source: &str,
    ) -> egui_commonmark::InlineMathMetrics {
        let size = egui::TextStyle::Body
            .resolve(ui.style())
            .size
            .round()
            .clamp(8.0, 96.0) as u16;
        let key = Key {
            document,
            kind: Kind::InlineMath,
            source: source.to_owned(),
            size,
            color: ui.visuals().text_color().to_array(),
            dark: ui.visuals().dark_mode,
        };
        let entries = self.entries.lock().unwrap();
        entries
            .get(&key)
            .and_then(|entry| {
                let entry = entry.lock().unwrap();
                let raster = entry.result.as_ref()?.as_ref().ok()?;
                let (height, text_baseline, baseline) = inline_geometry(ui, raster);
                Some(egui_commonmark::InlineMathMetrics {
                    height,
                    above: (baseline - text_baseline).max(0.0).ceil(),
                    width: raster.size.x.ceil(),
                })
            })
            .unwrap_or_else(|| egui_commonmark::InlineMathMetrics {
                height: f32::from(size) * 1.6,
                above: 0.0,
                width: ui.fonts_mut(|fonts| {
                    fonts
                        .layout_no_wrap(
                            source.to_owned(),
                            egui::TextStyle::Monospace.resolve(ui.style()),
                            egui::Color32::WHITE,
                        )
                        .size()
                        .x
                }),
            })
    }
    pub(super) fn forget(&self, document: u64) {
        self.entries
            .lock()
            .unwrap()
            .retain(|key, _| key.document != document);
    }

    pub(super) fn retain(&self, document: u64, figures: &[Figure]) {
        let keep: std::collections::HashSet<_> = figures
            .iter()
            .map(|figure| (figure.kind, figure.source.as_str()))
            .collect();
        self.entries.lock().unwrap().retain(|key, _| {
            key.document != document || keep.contains(&(key.kind, key.source.as_str()))
        });
    }

    pub(super) fn show(&self, ui: &mut egui::Ui, document: u64, source: &str, kind: Kind) {
        let block = kind != Kind::InlineMath;
        let color = ui.visuals().text_color();
        // Font size and line height are different metrics. Using the latter
        // enlarged equations whenever the reader's line spacing increased.
        let size = egui::TextStyle::Body
            .resolve(ui.style())
            .size
            .round()
            .clamp(8.0, 96.0) as u16;
        let key = Key {
            document,
            kind,
            source: source.to_owned(),
            size,
            color: color.to_array(),
            dark: ui.visuals().dark_mode,
        };
        let mut entries = self.entries.lock().unwrap();
        if entries.get(&key).is_some_and(|entry| {
            matches!(&entry.lock().unwrap().result, Some(Err(error)) if error.can_retry(&self.pixels))
        }) {
            entries.remove(&key);
        }
        let at_capacity = !entries.contains_key(&key) && entries.len() >= 256;
        let entry = if let Some(entry) = entries.get(&key) {
            Some(entry.clone())
        } else if !at_capacity && self.working.load(Ordering::Relaxed) < 2 {
            let entry = Arc::new(Mutex::new(Entry {
                result: None,
                tiles: vec![],
                reservation: None,
            }));
            entries.insert(key.clone(), entry.clone());
            self.working.fetch_add(1, Ordering::Relaxed);
            let output = entry.clone();
            let pixels = self.pixels.clone();
            let working = self.working.clone();
            let ctx = ui.ctx().clone();
            let request = key.clone();
            thread::spawn(move || {
                let result = jobs::run(|| render(&request))
                    .map_err(PreviewImageError::Render)
                    .and_then(|raster| {
                        let reservation = pixels
                            .reserve(raster.image.pixels.len())
                            .map_err(PreviewImageError::Capacity)?;
                        Ok((Arc::new(raster), reservation))
                    });
                let mut output = output.lock().unwrap();
                output.result = Some(result.map(|(raster, reservation)| {
                    output.reservation = Some(reservation);
                    raster
                }));
                drop(output);
                working.fetch_sub(1, Ordering::Relaxed);
                ctx.request_repaint();
            });
            Some(entry)
        } else {
            None
        };
        drop(entries);
        let result = entry
            .as_ref()
            .and_then(|entry| entry.lock().unwrap().result.clone())
            .or_else(|| {
                at_capacity.then(|| Err(PreviewImageError::Render(PIXEL_LIMIT.to_owned())))
            });
        let wide_inline = !block
            && result
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .is_some_and(|r| r.size.x > ui.max_rect().width());
        let contents = |ui: &mut egui::Ui| match &result {
            Some(Ok(raster)) => {
                let mut entry = entry.as_ref().unwrap().lock().unwrap();
                if entry.tiles.is_empty() {
                    entry.tiles = upload(ui.ctx(), raster, egui::Id::unique(&key).value());
                }
                let response = if block {
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(raster.size.x.ceil(), raster.size.y.ceil()),
                        egui::Sense::click(),
                    );
                    paint(ui, &entry.tiles, rect.min);
                    response
                } else {
                    inline_image(ui, &entry.tiles, raster)
                };
                response.on_hover_text(source).context_menu(|ui| {
                    if ui.button("Copy source").clicked() {
                        ui.ctx().copy_text(source.to_owned());
                        ui.close();
                    }
                });
            }
            Some(Err(error)) => {
                if block {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        if kind == Kind::Mermaid {
                            "Mermaid could not be rendered"
                        } else {
                            "Math could not be rendered"
                        },
                    )
                    .on_hover_text(error.message());
                }
                ui.label(
                    RichText::new(source.trim_end_matches('\n'))
                        .monospace()
                        .text_style(egui::TextStyle::Monospace),
                )
                .on_hover_text(error.message());
            }
            None => {
                if block {
                    ui.set_min_height(56.0);
                    ui.spinner();
                    ui.weak(if kind == Kind::Mermaid {
                        "Rendering diagram…"
                    } else {
                        "Rendering equation…"
                    });
                } else {
                    ui.label(RichText::new(source).monospace());
                }
            }
        };
        if block || wide_inline {
            if wide_inline {
                ui.end_row();
            }
            let width = ui.available_width().max(1.0);
            // Wide equations retain their font size and scroll locally instead
            // of shrinking into illegible text or shifting the whole page.
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.add_space(8.0);
                egui::ScrollArea::both()
                    .id_salt(("figure", ui.scope_id(), &key))
                    .auto_shrink([false, true])
                    .max_height(480.0)
                    .show(ui, |ui| {
                        let natural_width = result
                            .as_ref()
                            .and_then(|r| r.as_ref().ok())
                            .map_or(width, |r| r.size.x);
                        ui.horizontal_top(|ui| {
                            ui.add_space(((width - natural_width) / 2.0).max(0.0).round());
                            ui.vertical(|ui| contents(ui));
                        });
                    });
                ui.add_space(8.0);
            });
            if wide_inline {
                ui.end_row();
                ui.set_row_height(f32::from(size) * 1.6);
            }
        } else {
            contents(ui);
        }
    }

    #[cfg(test)]
    pub(super) fn rendered_count(&self) -> usize {
        self.entries
            .lock()
            .unwrap()
            .values()
            .filter(|entry| !entry.lock().unwrap().tiles.is_empty())
            .count()
    }

    #[cfg(test)]
    pub(super) fn baselines(&self) -> HashMap<egui::TextureId, f32> {
        self.entries
            .lock()
            .unwrap()
            .values()
            .flat_map(|entry| {
                let entry = entry.lock().unwrap();
                let baseline = entry
                    .result
                    .as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .and_then(|r| r.baseline);
                entry
                    .tiles
                    .iter()
                    .filter_map(|tile| Some((tile.texture.id(), baseline? - tile.rect.top())))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn pending(&self) -> bool {
        self.working.load(Ordering::Relaxed) > 0
    }

    #[cfg(test)]
    pub(super) fn textures(&self) -> HashMap<egui::TextureId, egui::ColorImage> {
        self.entries
            .lock()
            .unwrap()
            .values()
            .flat_map(|entry| {
                entry
                    .lock()
                    .unwrap()
                    .tiles
                    .iter()
                    .map(|tile| (tile.texture.id(), tile.image.clone()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

/// Align the TeX baseline with the surrounding reader font's actual baseline.
/// Center-aligned flow reserves enough ascent AND descent, including fractions.
fn inline_image(ui: &mut egui::Ui, tiles: &[Tile], raster: &Raster) -> egui::Response {
    let (height, text_baseline, baseline) = inline_geometry(ui, raster);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(raster.size.x.ceil(), height.ceil()),
        egui::Sense::click(),
    );
    let image = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.top() + text_baseline - baseline),
        raster.size,
    );
    paint(ui, tiles, image.min);
    response
}

/// GPU texture limits apply to each side, independently of the pixel budget.
/// Tile the raster while retaining its logical dimensions and sampling density.
fn upload(ctx: &egui::Context, raster: &Raster, id: u64) -> Vec<Tile> {
    let side = ctx.input(|i| i.max_texture_side).max(1);
    let [width, height] = raster.image.size;
    let mut tiles = vec![];
    for y in (0..height).step_by(side) {
        for x in (0..width).step_by(side) {
            let w = side.min(width - x);
            let h = side.min(height - y);
            let pixels = (y..y + h)
                .flat_map(|row| {
                    raster.image.pixels[row * width + x..row * width + x + w]
                        .iter()
                        .copied()
                })
                .collect();
            let image = egui::ColorImage::new([w, h], pixels);
            #[cfg(test)]
            let retained = image.clone();
            let texture = ctx.load_texture(
                format!("markdown-media-{id}-{x}-{y}"),
                image,
                egui::TextureOptions::LINEAR,
            );
            let at = |x: usize, y: usize| {
                egui::pos2(
                    raster.size.x * x as f32 / width as f32,
                    raster.size.y * y as f32 / height as f32,
                )
            };
            tiles.push(Tile {
                texture,
                rect: egui::Rect::from_min_max(at(x, y), at(x + w, y + h)),
                #[cfg(test)]
                image: retained,
            });
        }
    }
    tiles
}

fn paint(ui: &egui::Ui, tiles: &[Tile], origin: egui::Pos2) {
    let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    for tile in tiles {
        ui.painter().image(
            tile.texture.id(),
            tile.rect.translate(origin.to_vec2()),
            uv,
            egui::Color32::WHITE,
        );
    }
}

fn inline_geometry(ui: &egui::Ui, raster: &Raster) -> (f32, f32, f32) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple(
        "x".into(),
        font.clone(),
        ui.visuals().text_color(),
        f32::INFINITY,
    );
    job.sections[0].format.line_height = Some(font.size * 1.6);
    job.center_text_in_line_height = false;
    let reference = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let glyph = &reference.rows[0].glyphs[0];
    let offset = glyph.pos.y - reference.size().y / 2.0;
    let baseline = raster.baseline.unwrap_or(raster.size.y * 0.75);
    let height =
        (2.0 * (baseline - offset).max(raster.size.y - baseline + offset)).max(reference.size().y);
    (height.ceil(), glyph.pos.y, baseline)
}

fn render(key: &Key) -> Result<Raster, String> {
    let (svg, baseline) = match key.kind {
        Kind::InlineMath | Kind::DisplayMath => {
            if key.source.len() > 16 * 1024 {
                return Err("The equation exceeds 16 KiB.".into());
            }
            static FONT: std::sync::OnceLock<Result<latex_rust::MathFont, String>> =
                std::sync::OnceLock::new();
            let font = FONT
                .get_or_init(|| latex_rust::MathFont::stix_two_math().map_err(|e| e.to_string()))
                .as_ref()
                .map_err(Clone::clone)?;
            let options = latex_rust::SvgOptions {
                font_size_pt: latex_rust::Dim::ratio(i64::from(key.size) * 3, 4),
                color: latex_rust::Color::rgb(key.color[0], key.color[1], key.color[2]),
                display: key.kind == Kind::DisplayMath,
            };
            let ast = latex_rust::parse(&key.source).map_err(|e| e.to_string())?;
            let tree = latex_rust::layout(
                &ast,
                font,
                if options.display {
                    latex_rust::MathStyle::Display
                } else {
                    latex_rust::MathStyle::Text
                },
            )
            .map_err(|e| e.to_string())?;
            let baseline = f32::from_bits(tree.height.to_ieee32_bits()) * f32::from(key.size);
            (
                latex_rust::render_svg(&tree, font, &options).map_err(|e| e.to_string())?,
                Some(baseline),
            )
        }
        Kind::Mermaid => {
            if key.source.len() > 64 * 1024 || key.source.lines().count() > 1000 {
                return Err("The diagram exceeds 64 KiB or 1,000 lines.".into());
            }
            let parsed = mermaid_rs_renderer::parse_mermaid_strict(&key.source)
                .map_err(|e| e.to_string())?;
            if parsed.graph.nodes.len() > 256 || parsed.graph.edges.len() > 1024 {
                return Err("The diagram exceeds 256 nodes or 1,024 edges.".into());
            }
            let mut options = mermaid_rs_renderer::RenderOptions::default();
            if key.dark {
                options.theme = mermaid_rs_renderer::Theme::dark();
            }
            options.theme.font_size = f32::from(key.size);
            (
                mermaid_rs_renderer::render_strict(&key.source, options)
                    .map_err(|e| e.to_string())?,
                None,
            )
        }
    };
    let mut raster = rasterize(&svg)?;
    raster.baseline = baseline;
    Ok(raster)
}

fn rasterize(svg: &str) -> Result<Raster, String> {
    rasterize_with_fonts(svg, || {
        use resvg::usvg;
        static FONTS: std::sync::OnceLock<Arc<usvg::fontdb::Database>> = std::sync::OnceLock::new();
        FONTS
            .get_or_init(|| {
                let mut fonts = usvg::fontdb::Database::new();
                #[cfg(not(test))]
                fonts.load_system_fonts();
                // Keep rendering tests independent of the runner's fonts and font scan time.
                #[cfg(test)]
                {
                    let bundled = egui::FontDefinitions::default();
                    fonts.load_font_data(
                        bundled.font_data["Ubuntu-Light"]
                            .font
                            .as_ref()
                            .as_ref()
                            .to_vec(),
                    );
                    fonts.set_sans_serif_family("Ubuntu");
                }
                Arc::new(fonts)
            })
            .clone()
    })
}

fn rasterize_with_fonts(
    svg: &str,
    load_fonts: impl Fn() -> Arc<resvg::usvg::fontdb::Database> + Send + Sync,
) -> Result<Raster, String> {
    use resvg::{tiny_skia, usvg};
    let select_font = usvg::FontResolver::default_font_selector();
    let options = usvg::Options {
        font_resolver: usvg::FontResolver {
            select_font: Box::new(move |font, database| {
                // Outlined equations need no host fonts. Populate the empty
                // SVG database only when actual text requests a font.
                if database.is_empty() {
                    *database = load_fonts();
                }
                select_font(font, database)
            }),
            ..Default::default()
        },
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            ..Default::default()
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(svg.as_bytes(), &options).map_err(|e| e.to_string())?;
    let natural = tree.size();
    let size = egui::vec2(natural.width(), natural.height());
    // Render at up to 2x density, while bounding memory for wide/tall diagrams.
    let scale = 2.0f32.min((4_000_000.0 / (size.x * size.y)).sqrt());
    if !scale.is_finite() || scale <= 0.0 {
        return Err("Invalid figure dimensions.".into());
    }
    let width = (size.x * scale).ceil().max(1.0) as u32;
    let height = (size.y * scale).ceil().max(1.0) as u32;
    if u64::from(width) * u64::from(height) > 4_020_000 {
        return Err("The figure is too large.".into());
    }
    let mut pixels = tiny_skia::Pixmap::new(width, height).ok_or("The figure is too large.")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixels.as_mut(),
    );
    Ok(Raster {
        image: egui::ColorImage::from_rgba_premultiplied(
            [width as usize, height as usize],
            pixels.data(),
        ),
        size,
        baseline: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlined_svg_renders_without_requesting_system_fonts() {
        let loads = std::sync::atomic::AtomicUsize::new(0);
        let raster = rasterize_with_fonts(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><path d="M2 2h12v12H2z" fill="black"/></svg>"#,
            || {
                loads.fetch_add(1, Ordering::Relaxed);
                Arc::new(resvg::usvg::fontdb::Database::new())
            },
        ).unwrap();
        assert_eq!(loads.load(Ordering::Relaxed), 0);
        assert!(raster.image.pixels.iter().any(|pixel| pixel.a() > 0));
    }

    #[test]
    fn svg_text_loads_fonts_once_and_keeps_visible_labels() {
        let loads = std::sync::atomic::AtomicUsize::new(0);
        let raster = rasterize_with_fonts(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="48"><text x="2" y="18" font-family="Ubuntu">First</text><text x="2" y="38" font-family="Ubuntu">Second</text></svg>"#,
            || {
                loads.fetch_add(1, Ordering::Relaxed);
                let mut fonts = resvg::usvg::fontdb::Database::new();
                fonts.load_font_data(egui::FontDefinitions::default().font_data["Ubuntu-Light"].font.as_ref().as_ref().to_vec());
                Arc::new(fonts)
            },
        ).unwrap();
        assert_eq!(loads.load(Ordering::Relaxed), 1);
        assert!(raster.image.pixels.iter().any(|pixel| pixel.a() > 0));
    }

    #[test]
    fn warm_figures_with_different_text_colors_keep_their_cached_results() {
        let ctx = egui::Context::default();
        let media = Media::default();
        let size = egui::TextStyle::Body.resolve(&ctx.global_style()).size;
        let color = ctx.global_style().visuals.text_color();
        let dark = ctx.global_style().visuals.dark_mode;
        media.set_appearance(size, color, dark);
        let originals: Vec<_> = [egui::Color32::RED, egui::Color32::BLUE]
            .into_iter()
            .map(|color| {
                let key = Key {
                    document: 1,
                    kind: Kind::InlineMath,
                    source: "x".into(),
                    size: size.round().clamp(8.0, 96.0) as u16,
                    color: color.to_array(),
                    dark: ctx.global_style().visuals.dark_mode,
                };
                let entry = Arc::new(Mutex::new(Entry {
                    result: Some(Ok(Arc::new(Raster {
                        image: egui::ColorImage::filled([4, 4], egui::Color32::WHITE),
                        size: egui::vec2(4.0, 4.0),
                        baseline: Some(2.0),
                    }))),
                    tiles: vec![],
                    reservation: None,
                }));
                media
                    .entries
                    .lock()
                    .unwrap()
                    .insert(key.clone(), entry.clone());
                (key, entry)
            })
            .collect();
        for _ in 0..3 {
            let _ = crate::app::tests::run_pass(&ctx, egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show_in_context(ctx, |ui| {
                    for color in [egui::Color32::RED, egui::Color32::BLUE] {
                        ui.visuals_mut().override_text_color = Some(color);
                        media.show(ui, 1, "x", Kind::InlineMath);
                    }
                });
            });
            let entries = media.entries.lock().unwrap();
            assert_eq!(entries.len(), 2, "drawing one color evicted the other");
            for (key, original) in &originals {
                assert!(Arc::ptr_eq(entries.get(key).unwrap(), original));
            }
            assert!(!media.pending(), "warm figures started new rendering work");
        }
        media.set_appearance(size, color, dark);
        assert_eq!(media.entries.lock().unwrap().len(), 2);
        media.set_appearance(size, color, !dark);
        assert!(media.entries.lock().unwrap().is_empty());
    }

    fn key(source: &str, kind: Kind) -> Key {
        Key {
            document: 1,
            source: source.into(),
            kind,
            size: 18,
            color: [20, 30, 40, 255],
            dark: false,
        }
    }
    #[test]
    fn native_math_and_mermaid_produce_pixels_and_reject_bad_input() {
        for (source, kind) in [
            (r"\frac{1}{2} + x^2", Kind::DisplayMath),
            (r"\text{energy} = \frac{1}{2}mv^2", Kind::InlineMath),
            (
                r"\begin{bmatrix} a & b \\ c & d \end{bmatrix}",
                Kind::DisplayMath,
            ),
            ("flowchart LR\n A[Edit] --> B[Preview]", Kind::Mermaid),
            ("sequenceDiagram\n Alice->>Bob: Hello", Kind::Mermaid),
        ] {
            let raster = render(&key(source, kind)).unwrap();
            assert!(raster.size.x > 1.0 && raster.size.y > 1.0);
            assert!(raster.image.pixels.iter().any(|color| color.a() > 0));
        }
        assert!(render(&key(r"\frac{", Kind::DisplayMath)).is_err());
        assert!(render(&key("not a diagram", Kind::Mermaid)).is_err());
    }
}
