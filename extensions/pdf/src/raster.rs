use hayro::hayro_interpret::{InterpreterSettings, TransformExt};
use hayro::hayro_syntax::page::Page;
use hayro::kurbo::Affine;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{RenderCache, RenderSettings, render_into};
use hedit_protocol::viewer::{self as wire, PageSize, RenderTile, WorkerError};

const HALO: u32 = 2;

pub(super) fn size(page: &Page<'_>, index: u32) -> Result<PageSize, WorkerError> {
    let (width, height) = page.render_dimensions();
    let width = f64::from(width);
    let height = f64::from(height);
    if [width, height]
        .iter()
        .any(|&side| !side.is_finite() || side <= 0.0 || side > 100_000.0)
    {
        return Err(WorkerError::GeometryLimit);
    }
    Ok(PageSize {
        page: index,
        width,
        height,
    })
}

pub(super) fn transform(page: &Page<'_>, request: &RenderTile) -> Result<Affine, WorkerError> {
    let geometry = size(page, request.page)?;
    let dimensions = geometry
        .device_size(request.scale, request.rotation)
        .map_err(|_| WorkerError::GeometryLimit)?;
    if dimensions != [request.full_width, request.full_height] || request.pixel_len().is_err() {
        return Err(WorkerError::GeometryLimit);
    }
    let scale = f64::from(request.scale.numerator) / f64::from(request.scale.denominator);
    let width = geometry.width * scale;
    let height = geometry.height * scale;
    let turn = match request.rotation {
        0 => Affine::IDENTITY,
        90 => Affine::new([0.0, 1.0, -1.0, 0.0, height, 0.0]),
        180 => Affine::new([-1.0, 0.0, 0.0, -1.0, width, height]),
        270 => Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, width]),
        _ => return Err(WorkerError::GeometryLimit),
    };
    let transform = turn * Affine::scale(scale) * page.initial_transform(true).to_kurbo();
    if !transform.is_finite() {
        return Err(WorkerError::GeometryLimit);
    }
    Ok(transform)
}

fn outer_axis(origin: u32, length: u32, full: u32) -> (u32, u32) {
    let room = wire::MAX_TILE_SIDE - length;
    let before = HALO.min(origin).min(room);
    let after = HALO.min(full - origin - length).min(room - before);
    (origin - before, length + before + after)
}

pub(super) fn tile<'a>(
    page: &'a Page<'a>,
    cache: &RenderCache<'a>,
    request: &RenderTile,
) -> Result<Vec<u8>, WorkerError> {
    let transform = transform(page, request)?;
    let rect = request.rect;
    let (x, width) = outer_axis(rect.x, rect.width, request.full_width);
    let (y, height) = outer_axis(rect.y, rect.height, request.full_height);
    let transform = Affine::translate((-f64::from(x), -f64::from(y))) * transform;
    let width = width as u16;
    let height = height as u16;
    let mut context = RenderContext::new_with(
        width,
        height,
        hayro::vello_cpu::RenderSettings {
            num_threads: 0,
            ..Default::default()
        },
    );
    render_into(
        page,
        cache,
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &mut context,
        transform,
    );
    context.flush();
    let mut pixmap = Pixmap::new(width, height);
    context.render_with(
        &mut pixmap,
        &mut Resources::default(),
        RasterizerSettings {
            target_init: TargetInit::Clear(hayro::vello_cpu::peniko::color::palette::css::WHITE),
            ..Default::default()
        },
    );
    let stride = usize::from(width) * 4;
    let left = (rect.x - x) as usize * 4;
    let start = (rect.y - y) as usize * stride;
    let end = start + rect.height as usize * stride;
    let count = rect.width as usize * 4;
    let len = count * rect.height as usize;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(len)
        .map_err(|_| WorkerError::ResourceLimit)?;
    for row in pixmap.data_as_u8_slice()[start..end].chunks_exact(stride) {
        rgba.extend_from_slice(&row[left..left + count]);
    }
    if !wire::opaque(&rgba) {
        return Err(WorkerError::RenderFailed);
    }
    Ok(rgba)
}
