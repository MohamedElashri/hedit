#![no_main]

use hedit_protocol::viewer::{
    has_pdf_header, Header, Id, PageRange, Rect, RenderTile, Reply, Request, Scale,
    PDF_HEADER_PREFIX, TILE_DESCRIPTOR_SIZE,
};
use libfuzzer_sys::fuzz_target;
use std::io::Read;

fuzz_target!(|bytes: &[u8]| {
    let prefix = &bytes[..bytes.len().min(PDF_HEADER_PREFIX)];
    assert_eq!(has_pdf_header(bytes), has_pdf_header(prefix));
    let _ = Request::read(&mut &bytes[..]);
    let mut pipe = bytes;
    let Ok(header) = Header::read(&mut pipe) else {
        return;
    };
    let tile = RenderTile {
        page: 0,
        level_id: 1,
        scale: Scale {
            numerator: 1,
            denominator: 1,
        },
        rotation: 0,
        rect: Rect {
            x: 0,
            y: 0,
            width: 1024,
            height: 1024,
        },
        full_width: 1024,
        full_height: 1024,
    };
    for request in [
        Request::Hello,
        Request::Open,
        Request::PageInfo(PageRange { first: 0, count: 2 }),
        Request::RenderTile(tile.clone()),
        Request::Close,
    ] {
        let expected = Id {
            request: 1,
            document: 2,
            generation: 3,
        };
        let _ = header.require_reply(expected, &request);
        let _ = Reply::read(header, &request, &mut &pipe[..]);
    }
    let mut descriptor = [0; TILE_DESCRIPTOR_SIZE];
    if pipe.read_exact(&mut descriptor).is_ok() {
        let _ = tile.require_descriptor(header, &descriptor);
    }
});
