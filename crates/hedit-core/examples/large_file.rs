//! Warm-file engine benchmark. See the Developer Guide for the desktop test.
use hedit_core::document::{Document, SnapshotSources};
use std::{fs::File, io::Write, path::Path, time::Instant};

fn measure<T>(operation: &str, run: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = run();
    println!(
        "{operation:24} {:9.3} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    result
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mib: u64 = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "100".into())
        .parse()?;
    if !(3..=4096).contains(&mib) {
        return Err("Use a file size between 3 and 4096 MiB".into());
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("log.txt");
    let mut block = format!("{}\n", "z".repeat(127)).repeat(8192).into_bytes();
    let marker = "UNIQUE";
    let last = block.len() - 128;
    let mut file = File::create(&path)?;
    for _ in 1..mib {
        file.write_all(&block)?;
    }
    block[last..last + marker.len()].copy_from_slice(marker.as_bytes());
    file.write_all(&block)?;
    file.sync_all()?;
    drop(file);

    println!("{mib} MiB, 128-byte records");
    let mut doc = Document::open(1, &path)?;
    let lines = mib * 8192;
    for (name, line) in [
        ("Last record", lines),
        ("Halfway back", lines / 2),
        ("Quarter", lines / 4),
        ("Last record again", lines),
    ] {
        let (page, cursor) = measure(name, || doc.page_at_location(line, 1))?;
        assert_eq!(page.start + cursor as u64, (line - 1) * 128);
    }
    let offset = (lines - 1) * 128;
    for previous in [false, true] {
        let name = if previous {
            "Find Previous (wrap)"
        } else {
            "Find Next"
        };
        let hit = measure(name, || doc.find_literal(marker, 0, previous, || false))?;
        assert_eq!(hit, Some((offset, 1)));
    }

    let end = offset + marker.len() as u64;
    doc.replace(offset, end, "edited".into(), doc.revision())?;
    let mut sources = SnapshotSources::default();
    let snapshot = measure("First draft snapshot", || {
        doc.snapshot(dir.path(), Path::new(""), &mut sources)
    })?;
    let mut draft = Document::recover(2, &snapshot, dir.path())?;
    assert!(draft.page(offset)?.text.starts_with("edited"));
    assert!(Document::open(3, &path)?
        .page(offset)?
        .text
        .starts_with(marker));
    sources.protect(&mut doc, dir.path())?;
    for at in end..end + 256 {
        doc.replace(at, at, "x".into(), doc.revision())?;
    }
    let next = Path::new("next");
    let stage = dir.path().join(next);
    std::fs::create_dir(&stage)?;
    let updated = measure("After 256 keystrokes", || {
        assert!(sources.revalidate(dir.path()));
        doc.snapshot(&stage, next, &mut sources)
    })?;
    println!(
        "New recovery files       {:9}",
        std::fs::read_dir(stage)?.count()
    );
    let expected = format!("edited{}", "x".repeat(256));
    let mut latest = Document::recover(4, &updated, dir.path())?;
    assert!(latest.page(offset)?.text.starts_with(&expected));
    assert!(draft.page(offset)?.text.starts_with("editedz"));
    measure("Save", || doc.save(None))?;
    assert!(Document::open(5, &path)?
        .page(offset)?
        .text
        .starts_with(&expected));
    Ok(())
}
