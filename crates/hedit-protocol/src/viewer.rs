//! Version 1 of the private, bounded paged raster protocol.
use serde::{
    de::{value::MapAccessDeserializer, DeserializeOwned, MapAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use std::{
    fmt,
    io::{self, Read, Write},
    marker::PhantomData,
};

pub const VERSION: u16 = 1;
pub const DOCUMENT: &str = "document.pdf";
pub const MAX_DOCUMENT: u64 = 128 * 1024 * 1024;
pub const PDF_HEADER_PREFIX: usize = 2000;

pub fn has_pdf_header(bytes: &[u8]) -> bool {
    let prefix = &bytes[..bytes.len().min(PDF_HEADER_PREFIX)];
    prefix.windows(8).enumerate().any(|(offset, header)| {
        header.starts_with(b"%PDF-")
            && header[5].is_ascii_digit()
            && header[6] == b'.'
            && header[7].is_ascii_digit()
            && (offset == 0 || matches!(prefix[offset - 1], b'\r' | b'\n'))
            && prefix
                .get(offset + 8)
                .is_none_or(|byte| matches!(byte, b'\r' | b'\n' | b' ' | b'\t'))
    })
}
pub const MAX_CONTROL: usize = 64 * 1024;
pub const MAX_PIXELS: usize = 4 * 1024 * 1024;
pub const MAX_PAGES: u32 = 10_000;
pub const MAX_ROWS: u32 = 128;
pub const MAX_TILE_SIDE: u32 = 1024;
pub const MAX_DEVICE_SIDE: u32 = 32768;
pub const HEADER_SIZE: usize = 40;
pub const TILE_DESCRIPTOR_SIZE: usize = 32;
pub const RGBA8: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Id {
    pub request: u64,
    pub document: u64,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub enum Kind {
    Hello = 1,
    Open = 2,
    PageInfo = 3,
    RenderTile = 4,
    Close = 5,
    HelloAck = 129,
    Opened = 130,
    PageInfoResult = 131,
    Tile = 132,
    Closed = 133,
    Error = 255,
}

impl Kind {
    fn parse(value: u16) -> io::Result<Self> {
        Ok(match value {
            1 => Self::Hello,
            2 => Self::Open,
            3 => Self::PageInfo,
            4 => Self::RenderTile,
            5 => Self::Close,
            129 => Self::HelloAck,
            130 => Self::Opened,
            131 => Self::PageInfoResult,
            132 => Self::Tile,
            133 => Self::Closed,
            255 => Self::Error,
            _ => return Err(invalid()),
        })
    }

    fn max_body(self) -> usize {
        match self {
            Self::Tile => MAX_PIXELS + TILE_DESCRIPTOR_SIZE,
            Self::PageInfoResult => MAX_CONTROL,
            Self::HelloAck | Self::RenderTile => 512,
            _ => 128,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Header {
    pub kind: Kind,
    pub id: Id,
    pub body_len: usize,
}

impl Header {
    pub fn decode(bytes: &[u8; HEADER_SIZE]) -> io::Result<Self> {
        if &bytes[..4] != b"HVP1" || bytes[12..16] != [0; 4] {
            return Err(invalid());
        }
        if u16::from_le_bytes([bytes[4], bytes[5]]) != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Unsupported viewer protocol.",
            ));
        }
        let header = Self {
            kind: Kind::parse(u16::from_le_bytes([bytes[6], bytes[7]]))?,
            body_len: u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize,
            id: Id {
                request: u64::from_le_bytes(bytes[16..24].try_into().unwrap()),
                document: u64::from_le_bytes(bytes[24..32].try_into().unwrap()),
                generation: u64::from_le_bytes(bytes[32..40].try_into().unwrap()),
            },
        };
        header.validate()?;
        Ok(header)
    }

    pub fn encode(self) -> io::Result<[u8; HEADER_SIZE]> {
        self.validate()?;
        let mut bytes = [0; HEADER_SIZE];
        bytes[..4].copy_from_slice(b"HVP1");
        bytes[4..6].copy_from_slice(&VERSION.to_le_bytes());
        bytes[6..8].copy_from_slice(&(self.kind as u16).to_le_bytes());
        bytes[8..12].copy_from_slice(&(self.body_len as u32).to_le_bytes());
        bytes[16..24].copy_from_slice(&self.id.request.to_le_bytes());
        bytes[24..32].copy_from_slice(&self.id.document.to_le_bytes());
        bytes[32..40].copy_from_slice(&self.id.generation.to_le_bytes());
        Ok(bytes)
    }

    pub fn read(input: &mut impl Read) -> io::Result<Self> {
        let mut bytes = [0; HEADER_SIZE];
        input.read_exact(&mut bytes)?;
        Self::decode(&bytes)
    }

    fn validate(self) -> io::Result<()> {
        let handshake = self.id.document == 0 && self.id.generation == 0;
        if self.id.request == 0
            || (self.id.document == 0) != (self.id.generation == 0)
            || (self.kind != Kind::Error
                && handshake != matches!(self.kind, Kind::Hello | Kind::HelloAck))
            || self.body_len > self.kind.max_body()
            || self.body_len
                < if self.kind == Kind::Tile {
                    TILE_DESCRIPTOR_SIZE + 4
                } else {
                    2
                }
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn require_reply(self, id: Id, request: &Request) -> io::Result<()> {
        if self.id != id || (self.kind != request.reply_kind() && self.kind != Kind::Error) {
            return Err(invalid());
        }
        Ok(())
    }
}

pub fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid viewer protocol message.",
    )
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PageRange {
    pub first: u32,
    pub count: u32,
}

impl PageRange {
    pub fn validate(&self, pages: u32) -> io::Result<()> {
        if !(1..=MAX_ROWS).contains(&self.count)
            || self
                .first
                .checked_add(self.count)
                .is_none_or(|end| end > pages.min(MAX_PAGES))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PageSize {
    pub page: u32,
    pub width: f64,
    pub height: f64,
}

impl PageSize {
    pub fn device_size(self, scale: Scale, rotation: u16) -> io::Result<[u32; 2]> {
        self.validate()?;
        let scale = scale.factor()?;
        let axes = match rotation {
            0 | 180 => [self.width, self.height],
            90 | 270 => [self.height, self.width],
            _ => return Err(invalid()),
        };
        let mut dimensions = [0; 2];
        for (points, pixels) in axes.into_iter().zip(&mut dimensions) {
            let value = (points * scale).ceil();
            if !(1.0..=f64::from(MAX_DEVICE_SIDE)).contains(&value) {
                return Err(invalid());
            }
            *pixels = value as u32;
        }
        Ok(dimensions)
    }

    fn validate(self) -> io::Result<()> {
        if self.page >= MAX_PAGES
            || [self.width, self.height]
                .iter()
                .any(|side| !side.is_finite() || *side <= 0.0 || *side > 100_000.0)
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scale {
    pub numerator: u32,
    pub denominator: u32,
}

impl Scale {
    fn factor(self) -> io::Result<f64> {
        if !(1..=65_536).contains(&self.numerator) || !(1..=65_536).contains(&self.denominator) {
            return Err(invalid());
        }
        Ok(f64::from(self.numerator) / f64::from(self.denominator))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RenderTile {
    pub page: u32,
    pub level_id: u32,
    #[serde(deserialize_with = "object")]
    pub scale: Scale,
    pub rotation: u16,
    #[serde(deserialize_with = "object")]
    pub rect: Rect,
    pub full_width: u32,
    pub full_height: u32,
}

impl RenderTile {
    pub fn pixel_len(&self) -> io::Result<usize> {
        let Rect {
            x,
            y,
            width,
            height,
        } = self.rect;
        self.scale.factor()?;
        if self.page >= MAX_PAGES
            || !matches!(self.rotation, 0 | 90 | 180 | 270)
            || !(1..=MAX_TILE_SIDE).contains(&width)
            || !(1..=MAX_TILE_SIDE).contains(&height)
            || self.full_width > MAX_DEVICE_SIDE
            || self.full_height > MAX_DEVICE_SIDE
            || x.checked_add(width)
                .is_none_or(|right| right > self.full_width)
            || y.checked_add(height)
                .is_none_or(|bottom| bottom > self.full_height)
        {
            return Err(invalid());
        }
        Ok((width * height * 4) as usize)
    }

    pub fn descriptor(&self) -> io::Result<[u8; TILE_DESCRIPTOR_SIZE]> {
        self.pixel_len()?;
        let Rect {
            x,
            y,
            width,
            height,
        } = self.rect;
        let mut descriptor = [0; TILE_DESCRIPTOR_SIZE];
        for (bytes, value) in descriptor.as_chunks_mut::<4>().0.iter_mut().zip([
            self.page,
            self.level_id,
            x,
            y,
            width,
            height,
            width * 4,
            RGBA8,
        ]) {
            bytes.copy_from_slice(&value.to_le_bytes());
        }
        Ok(descriptor)
    }

    /// The caller reserves this many bytes before reading any pixel payload.
    pub fn require_descriptor(
        &self,
        header: Header,
        descriptor: &[u8; TILE_DESCRIPTOR_SIZE],
    ) -> io::Result<usize> {
        let bytes = self.pixel_len()?;
        if header.kind != Kind::Tile
            || header.body_len != TILE_DESCRIPTOR_SIZE + bytes
            || self.descriptor()? != *descriptor
        {
            return Err(invalid());
        }
        Ok(bytes)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Hello,
    Open,
    PageInfo(PageRange),
    RenderTile(RenderTile),
    Close,
}

impl Request {
    pub fn reply_kind(&self) -> Kind {
        match self {
            Self::Hello => Kind::HelloAck,
            Self::Open => Kind::Opened,
            Self::PageInfo(_) => Kind::PageInfoResult,
            Self::RenderTile(_) => Kind::Tile,
            Self::Close => Kind::Closed,
        }
    }

    pub fn encode(&self, id: Id) -> io::Result<Vec<u8>> {
        match self {
            Self::Hello => encode(Kind::Hello, id, &Handshake::default()),
            Self::Open => encode(Kind::Open, id, &Empty {}),
            Self::PageInfo(range) => {
                range.validate(MAX_PAGES)?;
                encode(Kind::PageInfo, id, range)
            }
            Self::RenderTile(tile) => {
                tile.pixel_len()?;
                encode(Kind::RenderTile, id, tile)
            }
            Self::Close => encode(Kind::Close, id, &Empty {}),
        }
    }

    pub fn read(input: &mut impl Read) -> io::Result<(Id, Self)> {
        let header = Header::read(input)?;
        let request = match header.kind {
            Kind::Hello => {
                let hello: Handshake = control(header, input)?;
                hello.validate()?;
                Self::Hello
            }
            Kind::Open => {
                let _: Empty = control(header, input)?;
                Self::Open
            }
            Kind::PageInfo => {
                let range: PageRange = control(header, input)?;
                range.validate(MAX_PAGES)?;
                Self::PageInfo(range)
            }
            Kind::RenderTile => {
                let tile: RenderTile = control(header, input)?;
                tile.pixel_len()?;
                Self::RenderTile(tile)
            }
            Kind::Close => {
                let _: Empty = control(header, input)?;
                Self::Close
            }
            _ => return Err(invalid()),
        };
        Ok((header.id, request))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Handshake {
    pub protocol: u16,
    pub pixel_format: u32,
    pub max_tile_side: u32,
}

impl Default for Handshake {
    fn default() -> Self {
        Self {
            protocol: VERSION,
            pixel_format: RGBA8,
            max_tile_side: MAX_TILE_SIDE,
        }
    }
}

impl Handshake {
    fn validate(self) -> io::Result<()> {
        if self != Self::default() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Incompatible viewer handshake.",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Opened {
    pages: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rows {
    #[serde(deserialize_with = "bounded_rows")]
    rows: Vec<PageSize>,
}

fn bounded_rows<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<PageSize>, D::Error> {
    use serde::de::{Error, IgnoredAny, SeqAccess};
    struct Bounded;
    impl<'de> Visitor<'de> for Bounded {
        type Value = Vec<PageSize>;

        fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(out, "at most {MAX_ROWS} page sizes")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut values: A) -> Result<Self::Value, A::Error> {
            let mut rows = Vec::new();
            for _ in 0..MAX_ROWS {
                let Some(Object(row)) = values.next_element()? else {
                    return Ok(rows);
                };
                rows.push(row);
            }
            if values.next_element::<IgnoredAny>()?.is_some() {
                return Err(A::Error::custom("Too many viewer page rows."));
            }
            Ok(rows)
        }
    }
    input.deserialize_seq(Bounded)
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub enum WorkerError {
    InvalidPdf,
    EncryptedUnsupported,
    UnsupportedFeature,
    GeometryLimit,
    InputLimit,
    PageOutOfRange,
    RenderFailed,
    ResourceLimit,
    ProtocolMismatch,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub code: WorkerError,
    pub page: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    HelloAck,
    Opened(u32),
    PageInfo(Vec<PageSize>),
    Closed,
    Error(Failure),
}

impl Reply {
    pub fn read(header: Header, request: &Request, input: &mut impl Read) -> io::Result<Self> {
        if header.kind != request.reply_kind() && header.kind != Kind::Error {
            return Err(invalid());
        }
        match header.kind {
            Kind::HelloAck => {
                let hello: Handshake = control(header, input)?;
                hello.validate()?;
                Ok(Self::HelloAck)
            }
            Kind::Opened => {
                let opened: Opened = control(header, input)?;
                valid_count(opened.pages)?;
                Ok(Self::Opened(opened.pages))
            }
            Kind::PageInfoResult => {
                let Request::PageInfo(range) = request else {
                    return Err(invalid());
                };
                range.validate(MAX_PAGES)?;
                let rows: Rows = control(header, input)?;
                if rows.rows.len() != range.count as usize {
                    return Err(invalid());
                }
                for (page, row) in (range.first..).zip(&rows.rows) {
                    if row.page != page {
                        return Err(invalid());
                    }
                    row.validate()?;
                }
                Ok(Self::PageInfo(rows.rows))
            }
            Kind::Closed => {
                let _: Empty = control(header, input)?;
                Ok(Self::Closed)
            }
            Kind::Error => {
                let failure: Failure = control(header, input)?;
                let valid_page = failure.page.is_none_or(|page| match request {
                    Request::PageInfo(range) => {
                        range.validate(MAX_PAGES).is_ok()
                            && (range.first..range.first + range.count).contains(&page)
                    }
                    Request::RenderTile(tile) => tile.page == page && page < MAX_PAGES,
                    _ => false,
                });
                if !valid_page {
                    return Err(invalid());
                }
                Ok(Self::Error(failure))
            }
            _ => Err(invalid()),
        }
    }

    pub fn encode(&self, id: Id) -> io::Result<Vec<u8>> {
        match self {
            Self::HelloAck => encode(Kind::HelloAck, id, &Handshake::default()),
            Self::Opened(pages) => {
                valid_count(*pages)?;
                encode(Kind::Opened, id, &Opened { pages: *pages })
            }
            Self::PageInfo(rows) => {
                if rows.is_empty() || rows.len() > MAX_ROWS as usize {
                    return Err(invalid());
                }
                for row in rows {
                    row.validate()?;
                }
                #[derive(Serialize)]
                struct BorrowedRows<'a> {
                    rows: &'a [PageSize],
                }
                encode(Kind::PageInfoResult, id, &BorrowedRows { rows })
            }
            Self::Closed => encode(Kind::Closed, id, &Empty {}),
            Self::Error(failure) => encode(Kind::Error, id, failure),
        }
    }
}

pub struct TileReply<'a> {
    header: [u8; HEADER_SIZE],
    descriptor: [u8; TILE_DESCRIPTOR_SIZE],
    rgba: &'a [u8],
}

impl<'a> TileReply<'a> {
    pub fn new(id: Id, tile: &RenderTile, rgba: &'a [u8]) -> io::Result<Self> {
        let descriptor = tile.descriptor()?;
        if rgba.len() != tile.pixel_len()? || !opaque(rgba) {
            return Err(invalid());
        }
        let header = Header {
            id,
            kind: Kind::Tile,
            body_len: descriptor.len() + rgba.len(),
        }
        .encode()?;
        Ok(Self {
            header,
            descriptor,
            rgba,
        })
    }

    pub fn write(self, output: &mut impl Write) -> io::Result<()> {
        output.write_all(&self.header)?;
        output.write_all(&self.descriptor)?;
        output.write_all(self.rgba)
    }
}

pub fn opaque(bytes: &[u8]) -> bool {
    let (pixels, remainder) = bytes.as_chunks::<4>();
    remainder.is_empty() && pixels.iter().all(|pixel| pixel[3] == 255)
}

fn valid_count(pages: u32) -> io::Result<()> {
    if (1..=MAX_PAGES).contains(&pages) {
        Ok(())
    } else {
        Err(invalid())
    }
}

fn encode(kind: Kind, id: Id, value: &impl Serialize) -> io::Result<Vec<u8>> {
    let body = serde_json::to_vec(value).map_err(|_| invalid())?;
    let header = Header {
        kind,
        id,
        body_len: body.len(),
    }
    .encode()?;
    let mut bytes = Vec::with_capacity(HEADER_SIZE + body.len());
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&body);
    Ok(bytes)
}

fn control<T: DeserializeOwned>(header: Header, input: &mut impl Read) -> io::Result<T> {
    header.validate()?;
    if header.kind == Kind::Tile {
        return Err(invalid());
    }
    let mut body = vec![0; header.body_len];
    input.read_exact(&mut body)?;
    let Object(value) = serde_json::from_slice(&body).map_err(|_| invalid())?;
    Ok(value)
}

// Derived Deserialize also accepts positional arrays for structs. The wire
// schema requires named fields in an object, including in nested controls.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        object(input).map(Self)
    }
}

fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(input: D) -> Result<T, D::Error> {
    struct NamedFields<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for NamedFields<T> {
        type Value = T;

        fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
            out.write_str("a viewer control object")
        }

        fn visit_map<A: MapAccess<'de>>(self, fields: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(fields))
        }
    }

    input.deserialize_map(NamedFields(PhantomData))
}

#[cfg(test)]
mod tests;
