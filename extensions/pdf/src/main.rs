//! One confined, synchronous PDF session on the host's paged raster protocol.
mod raster;

use hayro::RenderCache;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hedit_protocol::viewer::{self as wire, Failure, Id, Reply, Request, WorkerError};
use std::io::{self, Read, Write};

const ENTRY: &str = "--hedit-paged-raster-v1";
const CACHE_RENDERS: usize = 32;

fn main() -> io::Result<()> {
    if std::env::args_os().skip(1).ne([ENTRY]) {
        return Err(wire::invalid());
    }
    serve(
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
        load_fixed,
    )
}

fn load_fixed() -> Result<Pdf, WorkerError> {
    let file = std::fs::File::open(wire::DOCUMENT).map_err(|_| WorkerError::InvalidPdf)?;
    let metadata = file.metadata().map_err(|_| WorkerError::InvalidPdf)?;
    if !metadata.is_file() || metadata.len() > wire::MAX_DOCUMENT {
        return Err(WorkerError::InputLimit);
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(metadata.len() as usize)
        .map_err(|_| WorkerError::ResourceLimit)?;
    file.take(wire::MAX_DOCUMENT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| WorkerError::InvalidPdf)?;
    if bytes.len() as u64 > wire::MAX_DOCUMENT {
        return Err(WorkerError::InputLimit);
    }
    parse(bytes)
}

fn parse(bytes: Vec<u8>) -> Result<Pdf, WorkerError> {
    if !wire::has_pdf_header(&bytes) {
        return Err(WorkerError::InvalidPdf);
    }
    Pdf::new_unencrypted(bytes).map_err(|error| match error {
        LoadPdfError::Decryption(_) | LoadPdfError::EncryptedUnsupported => {
            WorkerError::EncryptedUnsupported
        }
        LoadPdfError::Invalid => WorkerError::InvalidPdf,
    })
}

fn send(output: &mut impl Write, id: Id, reply: Reply) -> io::Result<()> {
    output.write_all(&reply.encode(id)?)?;
    output.flush()
}

fn reject(output: &mut impl Write, id: Id, code: WorkerError) -> io::Result<()> {
    send(output, id, Reply::Error(Failure { code, page: None }))
}

fn serve(
    input: &mut impl Read,
    output: &mut impl Write,
    load: impl FnOnce() -> Result<Pdf, WorkerError>,
) -> io::Result<()> {
    let (hello, request) = Request::read(input)?;
    if request != Request::Hello {
        return Err(wire::invalid());
    }
    send(output, hello, Reply::HelloAck)?;

    let (session, request) = Request::read(input)?;
    if session.request <= hello.request {
        return Err(wire::invalid());
    }
    match request {
        Request::Close => return send(output, session, Reply::Closed),
        Request::Open => {}
        _ => return Err(wire::invalid()),
    }
    let pdf = match load() {
        Ok(pdf) => pdf,
        Err(error) => return reject(output, session, error),
    };
    let Ok(pages) = u32::try_from(pdf.pages().len()) else {
        return reject(output, session, WorkerError::GeometryLimit);
    };
    if !(1..=wire::MAX_PAGES).contains(&pages) {
        return reject(output, session, WorkerError::GeometryLimit);
    }
    send(output, session, Reply::Opened(pages))?;
    let mut cache = RenderCache::new();
    let mut draws = 0;
    let mut last = session.request;
    loop {
        let (id, request) = Request::read(input)?;
        if id.document != session.document
            || id.generation != session.generation
            || id.request <= last
        {
            return Err(wire::invalid());
        }
        last = id.request;
        match request {
            Request::PageInfo(range) => {
                if range.validate(pages).is_err() {
                    reject(output, id, WorkerError::PageOutOfRange)?;
                    continue;
                }
                let rows = (range.first..range.first + range.count)
                    .map(|index| raster::size(&pdf.pages()[index as usize], index))
                    .collect::<Result<Vec<_>, _>>();
                match rows {
                    Ok(rows) => send(output, id, Reply::PageInfo(rows))?,
                    Err(error) => reject(output, id, error)?,
                }
            }
            Request::RenderTile(tile) => {
                let Some(page) = pdf.pages().get(tile.page as usize) else {
                    reject(output, id, WorkerError::PageOutOfRange)?;
                    continue;
                };
                if draws == CACHE_RENDERS {
                    cache = RenderCache::new();
                    draws = 0;
                }
                draws += 1;
                match raster::tile(page, &cache, &tile) {
                    Ok(rgba) => {
                        let Ok(reply) = wire::TileReply::new(id, &tile, &rgba) else {
                            reject(output, id, WorkerError::RenderFailed)?;
                            continue;
                        };
                        reply.write(output)?;
                        output.flush()?;
                    }
                    Err(error) => reject(output, id, error)?,
                }
            }
            Request::Close => return send(output, id, Reply::Closed),
            _ => return Err(wire::invalid()),
        }
    }
}

#[cfg(test)]
mod tests;
