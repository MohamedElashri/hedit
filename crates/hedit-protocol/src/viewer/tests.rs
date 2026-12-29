use super::*;

#[test]
fn pdf_probe_distinguishes_signatures_from_text() {
    assert!(has_pdf_header(b"%PDF-1.7\n"));
    assert!(has_pdf_header(b"leading bytes\r\n%PDF-2.0\n"));
    assert!(!has_pdf_header(b"Text mentioning %PDF-1.7\n"));
    assert!(!has_pdf_header(b"%PDF-guide\n"));
    assert!(!has_pdf_header(b"%PDF-1.70\n"));
    assert!(!has_pdf_header(&vec![b'\n'; PDF_HEADER_PREFIX + 1]));
}

const DOC: Id = Id {
    request: 7,
    document: 9,
    generation: 11,
};

fn tile() -> RenderTile {
    RenderTile {
        page: 1,
        level_id: 8,
        scale: Scale {
            numerator: 5,
            denominator: 4,
        },
        rotation: 90,
        rect: Rect {
            x: 100,
            y: 200,
            width: 1024,
            height: 1024,
        },
        full_width: 2048,
        full_height: 2048,
    }
}

#[test]
fn golden_header_and_fixed_tile_descriptor() {
    let header = Header {
        kind: Kind::Tile,
        id: DOC,
        body_len: MAX_PIXELS + TILE_DESCRIPTOR_SIZE,
    };
    let golden = [
        b'H', b'V', b'P', b'1', 1, 0, 132, 0, 32, 0, 64, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 9,
        0, 0, 0, 0, 0, 0, 0, 11, 0, 0, 0, 0, 0, 0, 0,
    ];
    assert_eq!(header.encode().unwrap(), golden);
    assert_eq!(Header::decode(&golden).unwrap(), header);
    let tile = tile();
    let golden = [
        1, 0, 0, 0, 8, 0, 0, 0, 100, 0, 0, 0, 200, 0, 0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0, 16, 0, 0, 1,
        0, 0, 0,
    ];
    assert_eq!(tile.descriptor().unwrap(), golden);
    assert_eq!(
        tile.require_descriptor(header, &golden).unwrap(),
        MAX_PIXELS
    );

    for index in 0..TILE_DESCRIPTOR_SIZE {
        let mut wrong = golden;
        wrong[index] ^= 0x80;
        assert!(tile.require_descriptor(header, &wrong).is_err());
    }
}

#[test]
fn tile_reply_validates_pixels_before_writing() {
    let mut tile = tile();
    tile.rect.width = 2;
    tile.rect.height = 1;
    let mut rgba = [1, 2, 3, 255, 4, 5, 6, 255];
    assert!(TileReply::new(DOC, &tile, &rgba[..4]).is_err());
    rgba[3] = 128;
    assert!(TileReply::new(DOC, &tile, &rgba).is_err());
    rgba[3] = 255;

    let mut frame = Vec::new();
    TileReply::new(DOC, &tile, &rgba)
        .unwrap()
        .write(&mut frame)
        .unwrap();
    let mut body = frame.as_slice();
    let header = Header::read(&mut body).unwrap();
    header
        .require_reply(DOC, &Request::RenderTile(tile.clone()))
        .unwrap();
    let (descriptor, pixels) = body.split_at(TILE_DESCRIPTOR_SIZE);
    assert_eq!(
        tile.require_descriptor(header, descriptor.try_into().unwrap())
            .unwrap(),
        8
    );
    assert_eq!(pixels, rgba);
}

#[test]
fn mismatched_ids_lengths_and_control_extensions_fail_closed() {
    let request = Request::PageInfo(PageRange { first: 3, count: 1 });
    let packet = request.encode(DOC).unwrap();
    assert_eq!(
        Request::read(&mut &packet[..]).unwrap(),
        (DOC, request.clone())
    );
    let response = Reply::PageInfo(vec![PageSize {
        page: 3,
        width: 612.,
        height: 792.,
    }])
    .encode(DOC)
    .unwrap();
    let mut pipe = &response[..];
    let header = Header::read(&mut pipe).unwrap();
    assert!(header
        .require_reply(
            Id {
                generation: 12,
                ..DOC
            },
            &request
        )
        .is_err());
    assert!(header.require_reply(DOC, &Request::Open).is_err());
    assert!(Reply::read(
        header,
        &Request::PageInfo(PageRange { first: 2, count: 1 }),
        &mut pipe
    )
    .is_err());
    for bytes in [
        br#"{"pages":1,"pages":2}"#.as_slice(),
        br#"{"pages":1,"path":"/tmp/input"}"#,
        br#"{"pages":10001}"#,
        br#"{"pages":1}{}"#,
        br#"[1]"#,
    ] {
        let header = Header {
            kind: Kind::Opened,
            id: DOC,
            body_len: bytes.len(),
        };
        assert!(Reply::read(header, &Request::Open, &mut &bytes[..]).is_err());
    }
    let mut bad = packet[..HEADER_SIZE].try_into().unwrap();
    let bad: &mut [u8; HEADER_SIZE] = &mut bad;
    bad[12] = 1;
    assert!(Header::decode(bad).is_err());
}

#[test]
fn nested_controls_require_named_fields_and_bounded_rows() {
    let body = br#"{"page":1,"level_id":8,"scale":[5,4],"rotation":90,"rect":{"x":100,"y":200,"width":1024,"height":1024},"full_width":2048,"full_height":2048}"#;
    let mut packet = Header {
        kind: Kind::RenderTile,
        id: DOC,
        body_len: body.len(),
    }
    .encode()
    .unwrap()
    .to_vec();
    packet.extend_from_slice(body);
    assert!(Request::read(&mut &packet[..]).is_err());

    let request = Request::PageInfo(PageRange { first: 3, count: 1 });
    for body in [
        r#"{"rows":[[3,612,792]]}"#.to_owned(),
        format!(
            r#"{{"rows":[{}]}}"#,
            r#"{"page":3,"width":612,"height":792},"#.repeat(128)
                + r#"{"page":3,"width":612,"height":792}"#
        ),
    ] {
        let header = Header {
            kind: Kind::PageInfoResult,
            id: DOC,
            body_len: body.len(),
        };
        assert!(Reply::read(header, &request, &mut body.as_bytes()).is_err());
    }
}

#[test]
fn device_arithmetic_handles_geometry_and_integer_boundaries() {
    let scale = Scale {
        numerator: 5,
        denominator: 4,
    };
    let page = PageSize {
        page: 1,
        width: 612.5,
        height: 792.,
    };
    assert_eq!(page.device_size(scale, 90).unwrap(), [990, 766]);
    assert!(PageSize {
        width: f64::NAN,
        ..page
    }
    .device_size(scale, 0)
    .is_err());
    assert!(PageSize {
        width: 60_000.,
        ..page
    }
    .device_size(scale, 0)
    .is_err());
    assert!(page
        .device_size(
            Scale {
                denominator: 0,
                ..scale
            },
            0
        )
        .is_err());
    assert!(tile().pixel_len().is_ok());
    for x in [u32::MAX, 2048, 1025] {
        let mut tile = tile();
        tile.rect.x = x;
        assert!(tile.pixel_len().is_err());
    }
    assert!(PageRange {
        first: u32::MAX,
        count: 2
    }
    .validate(MAX_PAGES)
    .is_err());
    assert!(!opaque(&[0, 0, 0, 254]));
}
