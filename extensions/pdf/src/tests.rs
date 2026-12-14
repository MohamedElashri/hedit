use super::*;
use wire::{PageRange, Rect, RenderTile, Scale};

const GEOMETRY: &[u8] = include_bytes!("../../../tests/fixtures/viewer/geometry.pdf");
const ENCRYPTED: &[u8] = include_bytes!("../../../tests/fixtures/viewer/encrypted.pdf");

#[test]
fn rejects_empty_password_encryption_and_truncated_xref() {
    assert!(matches!(
        parse(ENCRYPTED.to_vec()),
        Err(WorkerError::EncryptedUnsupported)
    ));
    assert!(matches!(
        parse(GEOMETRY[..GEOMETRY.len() / 2].to_vec()),
        Err(WorkerError::InvalidPdf)
    ));
}

#[test]
fn encryption_in_an_earlier_revision_is_rejected() {
    let marker = b"startxref";
    let last = ENCRYPTED
        .windows(marker.len())
        .rposition(|window| window == marker)
        .unwrap();
    let previous = std::str::from_utf8(&ENCRYPTED[last + marker.len()..])
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let mut revised = ENCRYPTED.to_vec();
    let offset = revised.len();
    write!(
        revised,
        "xref\n0 1\n0000000000 65535 f \ntrailer\n<< /Size 32 /Root 1 0 R /Prev {previous} >>\nstartxref\n{offset}\n%%EOF\n"
    ).unwrap();
    assert!(matches!(
        parse(revised),
        Err(WorkerError::EncryptedUnsupported)
    ));
}

#[test]
fn tile_and_full_render_agree_with_crop_and_both_rotations() {
    let pdf = parse(GEOMETRY.to_vec()).unwrap();
    let cache = RenderCache::new();
    assert_eq!(pdf.pages().len(), 4);
    for (index, page) in pdf.pages().iter().enumerate() {
        let size = raster::size(page, index as u32).unwrap();
        for rotation in [0, 90, 180, 270] {
            for scale in [
                Scale {
                    numerator: 1,
                    denominator: 1,
                },
                Scale {
                    numerator: 5,
                    denominator: 4,
                },
            ] {
                let [width, height] = size.device_size(scale, rotation).unwrap();
                let mut request = RenderTile {
                    page: index as u32,
                    level_id: 1,
                    rotation,
                    scale,
                    rect: Rect {
                        x: 0,
                        y: 0,
                        width,
                        height,
                    },
                    full_width: width,
                    full_height: height,
                };
                let full = raster::tile(page, &cache, &request).unwrap();
                let transform = raster::transform(page, &request).unwrap();
                for ((x, y), color) in [
                    ((105.0, 95.0), [255, 0, 0, 255]),
                    ((490.0, 150.0), [0, 255, 0, 255]),
                    ((188.0, 400.0), [0, 0, 255, 255]),
                ] {
                    let point = transform * hayro::kurbo::Point::new(x, y);
                    let byte = (point.y as usize * width as usize + point.x as usize) * 4;
                    assert_eq!(full[byte..byte + 4], color);
                }
                let mut error = 0usize;
                for y in (0..height).step_by(128) {
                    for x in (0..width).step_by(128) {
                        let tile_width = (width - x).min(128);
                        let tile_height = (height - y).min(128);
                        request.rect = Rect {
                            x,
                            y,
                            width: tile_width,
                            height: tile_height,
                        };
                        let tile = raster::tile(page, &cache, &request).unwrap();
                        for (row, pixels) in tile.chunks_exact(tile_width as usize * 4).enumerate()
                        {
                            let source = ((y as usize + row) * width as usize + x as usize) * 4;
                            for (&actual, &expected) in
                                pixels.iter().zip(&full[source..source + pixels.len()])
                            {
                                let delta = actual.abs_diff(expected);
                                assert!(delta <= 8);
                                error += usize::from(delta);
                            }
                        }
                    }
                }
                assert!(error <= full.len());
            }
        }
    }
}

#[test]
fn rejects_replayed_requests_without_rendering_another_document() {
    let hello = Id {
        request: 1,
        document: 0,
        generation: 0,
    };
    let open = Id {
        request: 2,
        document: 7,
        generation: 3,
    };
    let mut input = Request::Hello.encode(hello).unwrap();
    input.extend(Request::Open.encode(open).unwrap());
    input.extend(
        Request::PageInfo(PageRange { first: 0, count: 1 })
            .encode(open)
            .unwrap(),
    );
    let mut output = Vec::new();
    assert!(
        serve(&mut input.as_slice(), &mut output, || parse(
            GEOMETRY.to_vec()
        ))
        .is_err()
    );
    assert_eq!(
        output,
        [
            Reply::HelloAck.encode(hello).unwrap(),
            Reply::Opened(4).encode(open).unwrap()
        ]
        .concat()
    );
}
