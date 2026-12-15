//! Visible page layout, controls and texture composition.
use super::*;

impl Zoom {
    fn scale(self, available: egui::Vec2, page: [f32; 2]) -> f32 {
        let fit = (available - egui::vec2(26.0, 26.0)).max(egui::Vec2::splat(64.0));
        match self {
            Self::Width => fit.x / page[0],
            Self::Page => (fit.x / page[0]).min(fit.y / page[1]),
            Self::Fixed(scale) => scale,
        }
        .clamp(0.02, 16.0)
    }

    fn stepped(self, delta: f32, available: egui::Vec2, page: [f32; 2]) -> Self {
        Self::Fixed((self.scale(available, page) * delta).clamp(0.02, 16.0))
    }
}

fn tile_density(dpr: f32, viewport: egui::Vec2) -> f32 {
    // Keep an oversized viewport within the tile cache by limiting its raster
    // resolution in both axes. Partial edge tiles can increase the tile count.
    dpr.min(5.0 * TILE as f32 / viewport.x.max(viewport.y).max(1.0))
}

fn tile_scale(size: wire::PageSize, requested: f32) -> wire::Scale {
    let ratio =
        f64::from(requested).min(f64::from(wire::MAX_DEVICE_SIDE) / size.width.max(size.height));
    wire::Scale {
        numerator: (ratio * 1024.0).floor().clamp(1.0, 65_536.0) as u32,
        denominator: 1024,
    }
}

impl Tabs {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        group: u64,
        id: u64,
        theme: &super::super::Theme,
    ) -> bool {
        let Some(doc) = self.docs.get_mut(&id) else {
            return false;
        };
        let group_state = self.groups.entry(group).or_default();
        let view = group_state.views.entry(id).or_default();
        let worker = self
            .running
            .as_ref()
            .filter(|running| {
                group == self.focused_group
                    && running.id == id
                    && running.generation == doc.generation
                    && !running.retiring
            })
            .and_then(|running| match &running.worker {
                Worker::Live(worker) => Some(worker),
                _ => None,
            });
        let count = doc.page_count();
        view.page = view.page.min(count.saturating_sub(1));
        let mut invalidate = false;
        let mut zoom_step = None;
        let mut reload = false;
        let mut settings = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(view.page > 0, egui::Button::new("Previous page"))
                .clicked()
            {
                view.page -= 1;
                view.within_page = 0.0;
                view.jump = true;
            }
            if count > 0 {
                let mut page = view.page + 1;
                if ui
                    .add(
                        egui::DragValue::new(&mut page)
                            .range(1..=count)
                            .prefix("Page "),
                    )
                    .on_hover_text("Page number")
                    .changed()
                {
                    view.page = page - 1;
                    view.within_page = 0.0;
                    view.jump = true;
                }
                ui.label(format!("of {count}"));
            }
            if ui
                .add_enabled(view.page + 1 < count, egui::Button::new("Next page"))
                .clicked()
            {
                view.page += 1;
                view.within_page = 0.0;
                view.jump = true;
            }
            for (label, zoom) in [("Fit width", Zoom::Width), ("Fit page", Zoom::Page)] {
                if ui.button(label).clicked() {
                    view.zoom = zoom;
                    view.jump = true;
                    invalidate = true;
                }
            }
            for (label, delta) in [("Zoom out", 0.8), ("Zoom in", 1.25)] {
                if ui
                    .add_enabled(count > 0, egui::Button::new(label))
                    .clicked()
                {
                    zoom_step = Some(delta);
                    view.jump = true;
                    invalidate = true;
                }
            }
            if ui.button("Rotate").clicked() {
                view.rotation = (view.rotation + 90) % 360;
                view.jump = true;
                invalidate = true;
            }
            if ui.button("100%").clicked() {
                view.zoom = Zoom::Fixed(1.0);
                view.jump = true;
                invalidate = true;
            }
            if ui
                .button(if doc.error.is_some() {
                    "Retry"
                } else {
                    "Reload"
                })
                .clicked()
            {
                reload = true;
            }
        });
        if let Some(message) = &doc.error {
            super::super::notifications::Kind::Error.inline(ui, theme, message);
            settings = ui.button("Extension settings").clicked();
        } else if doc.generation != doc.displayed {
            ui.label(if doc.displayed == 0 {
                "Opening PDF…"
            } else {
                "Reloading PDF… Showing the previous snapshot."
            });
        }
        if reload {
            self.refresh(id);
            return settings;
        }
        if let Some(worker) = worker.filter(|_| invalidate) {
            worker.invalidate_viewport();
            doc.pending = None;
        }
        if count == 0 {
            return settings;
        }
        let available = ui.available_size();
        let fallback = wire::PageSize {
            page: view.page,
            width: 612.0,
            height: 792.0,
        };
        let reference = doc
            .sizes
            .get(&view.page)
            .or_else(|| doc.prior_sizes.get(&view.page))
            .copied()
            .unwrap_or(fallback);
        let rotated = !view.rotation.is_multiple_of(180);
        let orient = |size: wire::PageSize| {
            if rotated {
                [size.height as f32, size.width as f32]
            } else {
                [size.width as f32, size.height as f32]
            }
        };
        if let Some(delta) = zoom_step {
            view.zoom = view.zoom.stepped(delta, available, orient(reference));
        }
        let zoom = view.zoom.scale(available, orient(reference));
        let geometry_of = |page: u32| {
            doc.sizes
                .get(&page)
                .or_else(|| doc.prior_sizes.get(&page))
                .copied()
                .unwrap_or(reference)
        };
        let height: f64 = (0..count)
            .map(|page| f64::from(orient(geometry_of(page))[1]))
            .sum();
        // Keep egui's f32 scroll coordinates below the point where it loses
        // pixel-level precision, even for long documents at extreme zoom.
        let scroll_limit = (8_000_000.0 - 34.0 * f64::from(count)) / height;
        let point_scale = zoom.min(scroll_limit as f32);
        let dpr = ui.ctx().pixels_per_point().max(0.25);
        let generation = doc.generation;
        let mut bottoms = Vec::with_capacity(count as usize + 1);
        bottoms.push(0.0_f64);
        let mut width = available.x.max(64.0);
        for page in 0..count {
            let geometry = geometry_of(page);
            let [w, h] = orient(geometry);
            bottoms.push(
                bottoms.last().copied().unwrap_or(0.0)
                    + f64::from((h * point_scale).max(16.0))
                    + 18.0,
            );
            width = width.max(w * point_scale + 24.0);
        }
        let mut scroll = egui::ScrollArea::both()
            .id_salt(("pdf", group, id))
            .auto_shrink([false, false]);
        let layout_height = *bottoms.last().unwrap();
        if std::mem::take(&mut view.jump)
            || (view.layout_height != 0.0 && view.layout_height != layout_height)
        {
            let index = view.page.min(count - 1) as usize;
            let top = bottoms[index];
            let offset = top + view.within_page * (bottoms[index + 1] - top);
            scroll = scroll.vertical_scroll_offset(offset as f32);
        }
        view.layout_height = layout_height;
        let mut wanted = None;
        let mut prefetch = None;
        let mut visible_tiles = 0;
        scroll.show_viewport(ui, |ui, viewport| {
            let origin = ui.cursor().min;
            let density = tile_density(dpr, viewport.size());
            // Let the last page reach the top even when it is shorter than
            // the viewport. The page indicator follows that scroll position.
            let last_page_height = layout_height - bottoms[count as usize - 1];
            let padding = (f64::from(viewport.height()) - last_page_height).max(0.0);
            ui.set_min_size(egui::vec2(width, (layout_height + padding) as f32));
            let first = bottoms
                .partition_point(|bottom| *bottom <= f64::from(viewport.top()))
                .saturating_sub(1)
                .min(count as usize - 1);
            let end = bottoms
                .partition_point(|bottom| *bottom <= f64::from(viewport.bottom()))
                .min(count as usize);
            view.page = first as u32;
            view.within_page = ((f64::from(viewport.top()) - bottoms[first])
                / (bottoms[first + 1] - bottoms[first]))
                .clamp(0.0, 1.0);
            for (page, &top) in bottoms
                .iter()
                .enumerate()
                .take(end.max(first + 1))
                .skip(first)
            {
                let page = page as u32;
                let geometry = geometry_of(page);
                let [w, h] = orient(geometry);
                let page_rect = egui::Rect::from_min_size(
                    origin + egui::vec2((width - w * point_scale) / 2.0, top as f32 + 8.0),
                    egui::vec2(w * point_scale, h * point_scale),
                );
                let painter = ui.painter_at(page_rect);
                painter.rect_filled(page_rect, 0.0, egui::Color32::WHITE);
                if let Some(error) = doc.page_errors.get(&page) {
                    painter.text(
                        page_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        display_error(Error::Worker(*error)),
                        egui::FontId::default(),
                        egui::Color32::DARK_GRAY,
                    );
                    continue;
                }
                if doc.displayed != 0 {
                    for texture in self.tiles.iter().filter(|cached| {
                        cached.id == id
                            && cached.generation == doc.displayed
                            && cached.tile.page == page
                            && cached.tile.rotation == view.rotation
                    }) {
                        paint(&painter, page_rect, texture);
                    }
                }
                let Some(size) = doc.sizes.get(&page).copied() else {
                    if wanted.is_none() && doc.next_pages > page {
                        wanted = Some(Pending::Info(page));
                    }
                    continue;
                };
                let scale = tile_scale(size, point_scale * density);
                let Ok([full_width, full_height]) = size.device_size(scale, view.rotation) else {
                    continue;
                };
                let visible = page_rect.intersect(viewport.translate(origin.to_vec2()));
                if !visible.is_positive() {
                    continue;
                }
                let pixels = |position: f32, start: f32, length: f32, full: u32| {
                    ((position - start) / length * full as f32).clamp(0.0, full as f32) as u32
                };
                let left = pixels(
                    visible.left(),
                    page_rect.left(),
                    page_rect.width(),
                    full_width,
                ) / TILE
                    * TILE;
                let top = pixels(
                    visible.top(),
                    page_rect.top(),
                    page_rect.height(),
                    full_height,
                ) / TILE
                    * TILE;
                let right = (pixels(
                    visible.right(),
                    page_rect.left(),
                    page_rect.width(),
                    full_width,
                ) + 1)
                    .min(full_width);
                let bottom = (pixels(
                    visible.bottom(),
                    page_rect.top(),
                    page_rect.height(),
                    full_height,
                ) + 1)
                    .min(full_height);
                let tile_at = |x, y| wire::RenderTile {
                    page,
                    level_id: scale.numerator,
                    scale,
                    rotation: view.rotation,
                    rect: wire::Rect {
                        x,
                        y,
                        width: TILE.min(full_width - x),
                        height: TILE.min(full_height - y),
                    },
                    full_width,
                    full_height,
                };
                'rows: for y in (top..bottom).step_by(TILE as usize) {
                    for x in (left..right).step_by(TILE as usize) {
                        // Leave room for the previous preview or one neighbor.
                        // Very short pages can otherwise exhaust the cache
                        // even with a reduced raster resolution.
                        if visible_tiles == MAX_TEXTURES - 1 {
                            break 'rows;
                        }
                        visible_tiles += 1;
                        let tile = tile_at(x, y);
                        if let Some(position) = self.tiles.iter().position(|cached| {
                            cached.id == id
                                && cached.generation == generation
                                && cached.tile == tile
                        }) {
                            let cached = self.tiles.remove(position).unwrap();
                            paint(&painter, page_rect, &cached);
                            self.tiles.push_back(cached);
                        } else if wanted.is_none() {
                            wanted = Some(Pending::Tile(tile));
                        }
                    }
                }
                let neighbor = bottom.div_ceil(TILE) * TILE;
                if prefetch.is_none()
                    && self.tiles.len() < MAX_TEXTURES / 2
                    && neighbor < full_height
                    && left < full_width
                {
                    let tile = tile_at(left, neighbor);
                    if !self.tiles.iter().any(|cached| {
                        cached.id == id && cached.generation == generation && cached.tile == tile
                    }) {
                        prefetch = Some(Pending::Tile(tile));
                    }
                }
            }
        });
        if doc.pending.is_none() && doc.error.is_none() {
            if let Some(wanted) = wanted.or(prefetch.filter(|_| worker.is_some())) {
                if let Some(worker) = worker {
                    let demand = match &wanted {
                        Pending::Info(first) => Demand::PageInfo(wire::PageRange {
                            first: *first,
                            count: 1,
                        }),
                        Pending::Tile(tile) => Demand::RenderTile(tile.clone()),
                    };
                    if worker.request(demand).is_ok() {
                        doc.pending = Some(wanted);
                    }
                } else if group == self.focused_group && doc.idle {
                    doc.idle = false;
                    ui.ctx().request_repaint();
                }
            }
        }
        settings
    }
}

fn paint(painter: &egui::Painter, page: egui::Rect, tile: &Texture) {
    let rect = tile.tile.rect;
    let unit = egui::vec2(
        page.width() / tile.tile.full_width as f32,
        page.height() / tile.tile.full_height as f32,
    );
    let target = egui::Rect::from_min_size(
        page.min + unit * egui::vec2(rect.x as f32, rect.y as f32),
        unit * egui::vec2(rect.width as f32, rect.height as f32),
    );
    painter.image(
        tile.image.id(),
        target,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_scale_preserves_fractional_page_dimensions_at_the_device_limit() {
        let size = wire::PageSize {
            page: 0,
            width: 4096.0001,
            height: 600.0,
        };
        let scale = tile_scale(size, 16.0);
        assert_eq!(size.device_size(scale, 0).unwrap()[0], 32_765);
    }

    #[test]
    fn a_short_final_page_stays_selected_after_a_jump() {
        let mut tabs = Tabs::default();
        tabs.open(1, "short.pdf".into(), true).unwrap();
        let id = tabs.active(1).unwrap();
        let doc = tabs.docs.get_mut(&id).unwrap();
        doc.pages = 3;
        doc.sizes.extend((0..3).map(|page| {
            (
                page,
                wire::PageSize {
                    page,
                    width: 100.0,
                    height: 100.0,
                },
            )
        }));
        tabs.groups
            .get_mut(&1)
            .unwrap()
            .views
            .entry(id)
            .or_default()
            .zoom = Zoom::Fixed(1.0);
        let ctx = egui::Context::default();
        let frame = |tabs: &mut Tabs| {
            let mut output = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    ctx.root_ui(|ui| tabs.show(ui, 1, id, &hedit::theme::Theme::default()));
                },
            );
            output.textures_delta.clear();
        };
        frame(&mut tabs);
        let view = tabs.groups.get_mut(&1).unwrap().views.get_mut(&id).unwrap();
        view.page = 2;
        view.jump = true;
        frame(&mut tabs);
        frame(&mut tabs);
        assert_eq!(tabs.groups[&1].views[&id].page, 2);
    }

    #[test]
    fn zoom_steps_from_the_displayed_fit_scale() {
        let viewport = egui::vec2(626.0, 426.0);
        let page = [300.0, 800.0];
        let wide = Zoom::Width.stepped(1.25, viewport, page);
        assert_eq!(wide.scale(viewport, page), 2.5);
        let fitted = Zoom::Page.stepped(0.8, viewport, page);
        assert_eq!(fitted.scale(viewport, page), 0.4);
    }

    #[test]
    fn raster_density_bounds_visible_tiles_on_large_displays() {
        assert_eq!(tile_density(2.0, egui::vec2(1100.0, 800.0)), 2.0);
        for viewport in [egui::vec2(8000.0, 3000.0), egui::vec2(3000.0, 8000.0)] {
            let density = tile_density(3.0, viewport);
            assert!((viewport.x.max(viewport.y) * density).ceil() <= 5.0 * TILE as f32);
        }
    }
}
