use super::*;
use crate::app::extensions::distribution::run_cli;
use ed25519_dalek::SigningKey;
use serde_json::{json, Value};
use std::fs;

fn manifest_value(target: Target, image: &[u8]) -> Value {
    let filename = if target == Target::WindowsX86_64 {
        "hedit-pdf-worker.exe"
    } else {
        "hedit-pdf-worker"
    };
    json!({
        "api_version": 6,
        "id": "hedit.pdf",
        "viewer": {
            "id": "pdf",
            "title": "PDF Viewer",
            "extensions": ["pdf"],
            "media_type": "application/pdf",
            "presentation": "paged_raster_v1",
            "protocol_version": 1,
            "permissions": ["viewer.document.read", "viewer.render"],
            "artifacts": {
                (target.name()): {
                    "file_name": filename,
                    "sha256": manifest::digest(image),
                    "size_bytes": image.len(),
                }
            },
        },
    })
}

fn image_bytes(target: Target, content: u8) -> Vec<u8> {
    // The import reads executable metadata. These fixtures contain no program.
    let mut image = vec![0; 512];
    match target {
        Target::LinuxX86_64 | Target::LinuxAarch64 => {
            let machine = if target == Target::LinuxX86_64 {
                62u16
            } else {
                183
            };
            image[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
            image[16..18].copy_from_slice(&3u16.to_le_bytes());
            image[18..20].copy_from_slice(&machine.to_le_bytes());
            image[20..24].copy_from_slice(&1u32.to_le_bytes());
            image[24..32].copy_from_slice(&4096u64.to_le_bytes());
            image[52..54].copy_from_slice(&64u16.to_le_bytes());
        }
        Target::MacosAarch64 => {
            image[..4].copy_from_slice(&0xfeed_facfu32.to_le_bytes());
            image[4..8].copy_from_slice(&0x0100_000cu32.to_le_bytes());
            image[12..16].copy_from_slice(&2u32.to_le_bytes());
        }
        Target::MacosUniversal => {
            image[..4].copy_from_slice(&[0xca, 0xfe, 0xba, 0xbe]);
            image[4..8].copy_from_slice(&2u32.to_be_bytes());
            for (index, (cpu, offset)) in [(0x0100_0007u32, 256u32), (0x0100_000c, 384)]
                .into_iter()
                .enumerate()
            {
                let base = 8 + index * 20;
                image[base..base + 4].copy_from_slice(&cpu.to_be_bytes());
                image[base + 8..base + 12].copy_from_slice(&offset.to_be_bytes());
                image[base + 12..base + 16].copy_from_slice(&64u32.to_be_bytes());
                image[base + 16..base + 20].copy_from_slice(&4u32.to_be_bytes());
                let start = offset as usize;
                image[start..start + 4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
                image[start + 4..start + 8].copy_from_slice(&cpu.to_le_bytes());
                image[start + 12..start + 16].copy_from_slice(&2u32.to_le_bytes());
            }
        }
        Target::WindowsX86_64 => {
            image[..2].copy_from_slice(b"MZ");
            image[60..64].copy_from_slice(&64u32.to_le_bytes());
            image[64..68].copy_from_slice(b"PE\0\0");
            image[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
            image[84..86].copy_from_slice(&112u16.to_le_bytes());
            image[86..88].copy_from_slice(&2u16.to_le_bytes());
            image[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        }
    }
    image[511] = content;
    image
}

fn write_image(root: &Path, image: &[u8]) -> PathBuf {
    let path = root.join("selected-worker");
    fs::write(&path, image).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    path.canonicalize().unwrap()
}

fn package(root: &Path, version: &str, data: Value, signing_byte: u8) -> (PathBuf, String) {
    let source = root.join(format!("manifest-{version}.json"));
    let bundle = root.join(format!("viewer-{version}.hedit-plugin"));
    let key = root.join(format!("key-{version}"));
    let signing = SigningKey::from_bytes(&[signing_byte; 32]);
    fs::write(&source, data.to_string()).unwrap();
    fs::write(&key, signing.to_bytes()).unwrap();
    let pack_args: Vec<std::ffi::OsString> = vec![
        "pack".into(),
        source.into_os_string(),
        bundle.clone().into_os_string(),
        "--version".into(),
        version.into(),
        "--publisher".into(),
        "Hedit Test Publisher".into(),
        "--sign-key".into(),
        key.into_os_string(),
    ];
    run_cli(&pack_args).unwrap();
    (bundle, manifest::digest(signing.verifying_key().as_bytes()))
}

fn review(config: &Path, bundle: &Path, trust: &str) -> Review {
    Review::review_bundle(
        config,
        fs::read_to_string(bundle).unwrap(),
        Some(bundle.to_owned()),
        Some(trust),
    )
    .unwrap()
}

fn loaded(config: &Path, trust: &str) -> Status {
    status_with_trust(config, Some(trust)).unwrap().unwrap()
}

#[cfg(unix)]
pub(in crate::app::extensions) fn approve_fixture_pdf(config: &Path, worker: &Path) -> String {
    let target = Target::host().expect("viewer fixture requires a supported platform");
    let bytes = fs::read(worker).unwrap();
    let selected = write_image(config, &bytes);
    let (bundle, trust) = package(config, "1.0.0", manifest_value(target, &bytes), 7);
    review(config, &bundle, &trust).install(config).unwrap();
    let status = loaded(config, &trust);
    Review::review_installed(config, status.generation, Some(&trust))
        .unwrap()
        .select_image(&selected)
        .unwrap()
        .approve(config, &AtomicBool::new(false))
        .unwrap();
    trust
}

#[test]
fn api_six_is_closed_and_checks_all_artifact_targets() {
    let source = manifest_value(Target::LinuxX86_64, &[1; 64]);
    let parsed = manifest::parse_manifest(&source.to_string()).unwrap();
    assert!(parsed.command_labels().is_empty());
    assert!(!parsed.sdk && parsed.lua_digest.is_none());
    let mut full = source.clone();
    for target in [
        Target::LinuxAarch64,
        Target::MacosAarch64,
        Target::MacosUniversal,
        Target::WindowsX86_64,
    ] {
        full["viewer"]["artifacts"][target.name()] =
            manifest_value(target, &[1; 64])["viewer"]["artifacts"][target.name()].clone();
    }
    assert!(manifest::parse_manifest(&full.to_string()).is_ok());

    for (field, value) in [
        ("id", json!("another-viewer")),
        ("protocol_version", json!(2)),
        ("permissions", json!(["viewer.render", "viewer.render"])),
        ("permissions", json!(["viewer.render", "tools.run"])),
        ("extensions", json!(["pdf", "txt"])),
        ("artifacts", json!({})),
    ] {
        let mut invalid = source.clone();
        invalid["viewer"][field] = value;
        assert!(
            manifest::parse_manifest(&invalid.to_string()).is_err(),
            "{field}"
        );
    }
    for (field, value) in [
        ("sha256", json!("a".repeat(63))),
        ("sha256", json!("A".repeat(64))),
        ("file_name", json!("../hedit-pdf-worker")),
        ("size_bytes", json!(67_108_865)),
    ] {
        let mut invalid = source.clone();
        invalid["viewer"]["artifacts"]["linux-x86_64"][field] = value;
        assert!(
            manifest::parse_manifest(&invalid.to_string()).is_err(),
            "{field}"
        );
    }
    let text = source.to_string();
    let key = r#""linux-x86_64":"#;
    let artifact = &source["viewer"]["artifacts"]["linux-x86_64"];
    let duplicate = text.replacen(key, &format!("{key}{artifact},{key}"), 1);
    assert!(manifest::parse_manifest(&duplicate).is_err());

    let mut invalid = source;
    invalid["commands"] = json!([]);
    assert!(manifest::parse_manifest(&invalid.to_string()).is_err());
}

#[test]
fn apple_silicon_prefers_native_artifacts_and_keeps_legacy_approvals_valid() {
    let arm = Target::MacosAarch64;
    let legacy = Target::MacosUniversal;
    let mut definition = manifest_value(legacy, &image_bytes(legacy, 1));
    let parsed = Definition::parse(&definition.to_string()).unwrap();
    assert_eq!(parsed.artifact(arm).unwrap().0, legacy);
    assert!(parsed.artifact(Target::LinuxAarch64).is_none());

    let image = image_bytes(arm, 2);
    definition["viewer"]["artifacts"][arm.name()] =
        manifest_value(arm, &image)["viewer"]["artifacts"][arm.name()].clone();
    let parsed = Definition::parse(&definition.to_string()).unwrap();
    let (selected, artifact) = parsed.artifact(arm).unwrap();
    assert_eq!(selected, arm);
    assert_eq!(artifact.sha256, manifest::digest(&image));
}

#[test]
fn authoring_does_not_confer_publisher_or_discovery_authority() {
    let root = tempfile::tempdir().unwrap();
    let bytes = [1; 64];
    let manifest = manifest_value(Target::LinuxX86_64, &bytes);
    let source = root.path().join("unsigned.json");
    fs::write(&source, manifest.to_string()).unwrap();
    let preview = ImportPreview::open(source).unwrap();
    assert!(Review::bundle(root.path(), preview).is_err());

    let (signed, trust) = package(root.path(), "1.0.0", manifest, 7);
    let preview = ImportPreview::open(signed.clone()).unwrap();
    assert!(preview.clone().review(root.path()).is_err());
    assert!(Review::bundle(root.path(), preview).is_err());
    let original = fs::read_to_string(signed).unwrap();
    assert!(
        Review::review_bundle(root.path(), original.clone(), None, Some(&"f".repeat(64))).is_err()
    );
    let altered = original.replace("PDF Viewer", "PDF False");
    assert_ne!(original, altered);
    assert!(Review::review_bundle(root.path(), altered, None, Some(&trust)).is_err());

    let directory = root.path().join("extensions");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("viewer.json"), original).unwrap();
    let catalog = super::super::read_for_settings(root.path());
    assert!(catalog.contributions.is_empty());
    let listing = catalog.view.viewer.unwrap();
    assert!(first_party::entries()
        .iter()
        .any(|entry| entry.title == "PDF Viewer"));
    assert_eq!(listing.available.is_ok(), first_party::PDF.is_some());
    assert!(listing.installed.unwrap().is_none());
    assert!(catalog.view.files[0].details.is_err());
}

#[test]
fn resetting_a_damaged_record_backs_it_up_and_refuses_a_healthy_record() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path();
    let state = open(config).unwrap();
    let broken = b"{broken";
    state.replace_viewer_record(broken).unwrap();
    assert!(status(config).is_err());
    reset_unreadable(config).unwrap();
    assert!(status(config).unwrap().is_none());
    assert!(
        read(&state).unwrap().is_some(),
        "reset writes a new generation"
    );

    let backups: Vec<_> = fs::read_dir(config.join("extensions-broker"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("pdf-viewer-backup-")
        })
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read(&backups[0]).unwrap(), broken);
    assert!(reset_unreadable(config).is_err());
}

#[test]
fn bundled_worker_requires_review_and_a_current_descriptor() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path();
    if first_party::PDF.is_none() {
        assert!(Review::bundled(config).is_err());
        return;
    }

    let review = Review::bundled(config).unwrap();
    let stale = Review::bundled(config).unwrap();
    assert!(status(config).unwrap().is_none());
    let cancel = AtomicBool::new(false);
    review.approve_bundled(config, &cancel).unwrap();
    let installed = status(config).unwrap().unwrap();
    assert!(installed.bundled && installed.enabled);
    assert!(installed.approved_image().is_some());
    assert!(stale.approve_bundled(config, &cancel).is_err());

    let state = open(config).unwrap();
    let mut previous = read(&state).unwrap().unwrap().installed.unwrap();
    previous.bundle.push('\n');
    let changed = Handle::fresh().unwrap();
    write(&state, changed, Some(previous)).unwrap();
    let outdated = status(config).unwrap().unwrap();
    assert!(outdated.approved_image().is_none());
    assert!(outdated.unavailable.unwrap().contains("changed"));

    let update = Review::bundled(config).unwrap();
    assert!(update.update);
    update.approve_bundled(config, &cancel).unwrap();
    let installed = status(config).unwrap().unwrap();
    assert!(installed.approved_image().is_some());
    uninstall(config, installed.generation).unwrap();
    let listing = Listing::read(config);
    assert!(listing.available.is_ok());
    assert!(listing.installed.unwrap().is_none());
}

#[test]
fn installation_stages_approval_and_revocation_cannot_revive_old_reviews() {
    let Some(target) = Target::host() else { return };
    let root = tempfile::tempdir().unwrap();
    let config = root.path();
    let bytes = image_bytes(target, 1);
    let (bundle, trust) = package(config, "1.0.0", manifest_value(target, &bytes), 7);
    let selected = write_image(config, &bytes);
    review(config, &bundle, &trust).install(config).unwrap();
    let initial = loaded(config, &trust);
    assert!(!initial.enabled);
    assert!(initial.approved_image().is_none());

    let review = Review::review_installed(config, initial.generation, Some(&trust)).unwrap();
    let staged = review.select_image(&selected).unwrap();
    assert!(loaded(config, &trust).approved_image().is_none());
    staged.approve(config, &AtomicBool::new(false)).unwrap();
    let active = loaded(config, &trust);
    assert!(active.enabled);
    assert_eq!(
        active.approved_image().unwrap().sha256,
        manifest::digest(&bytes)
    );
    assert_ne!(active.generation, initial.generation);

    let stale = Review::review_installed(config, active.generation, Some(&trust))
        .unwrap()
        .select_image(&selected)
        .unwrap();
    let state = open(config).unwrap();
    let staging = state.lock_viewer_install().unwrap();
    revoke(config, active.generation, false).unwrap();
    let disabled = loaded(config, &trust);
    drop(staging);
    assert!(!disabled.enabled);
    let revoked = active
        .start_worker(config.to_owned(), 1, 1, selected.clone(), || {})
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(result) = revoked.finished() {
            assert_eq!(result, Err(hedit_broker::viewer::Error::Revoked));
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    revoke(config, disabled.generation, true).unwrap();
    assert!(stale.approve(config, &AtomicBool::new(false)).is_err());
    let reenabled = loaded(config, &trust);
    assert!(reenabled.enabled);
    assert!(reenabled.approved_image().is_none());
    uninstall(config, reenabled.generation).unwrap();
    assert!(status_with_trust(config, Some(&trust)).unwrap().is_none());
    assert!(open(config)
        .unwrap()
        .viewer_images()
        .unwrap()
        .records()
        .unwrap()
        .is_empty());
}

#[test]
fn interrupted_update_preserves_active_release_until_fresh_approval_commits() {
    let Some(target) = Target::host() else { return };
    let root = tempfile::tempdir().unwrap();
    let config = root.path();
    let v1 = image_bytes(target, 1);
    let v2 = image_bytes(target, 2);
    let (first, trust) = package(config, "1.0.0", manifest_value(target, &v1), 7);
    let (second, _) = package(config, "2.0.0", manifest_value(target, &v2), 7);
    review(config, &first, &trust).install(config).unwrap();
    let initial = loaded(config, &trust);
    let selected = write_image(config, &v1);
    Review::review_installed(config, initial.generation, Some(&trust))
        .unwrap()
        .select_image(&selected)
        .unwrap()
        .approve(config, &AtomicBool::new(false))
        .unwrap();
    let active = loaded(config, &trust);

    assert!(review(config, &second, &trust)
        .select_image(&selected)
        .is_err());
    let selected = write_image(config, &v2);
    let staged = review(config, &second, &trust)
        .select_image(&selected)
        .unwrap();
    assert!(staged.approve(config, &AtomicBool::new(true)).is_err());

    let blocked = review(config, &second, &trust)
        .select_image(&selected)
        .unwrap();
    let policy = change_lock(config).unwrap();
    assert!(blocked.approve(config, &AtomicBool::new(false)).is_err());
    drop(policy);
    assert_eq!(loaded(config, &trust).generation, active.generation);
    assert_eq!(
        loaded(config, &trust).approved_image().unwrap().sha256,
        manifest::digest(&v1)
    );

    review(config, &second, &trust)
        .select_image(&selected)
        .unwrap()
        .approve(config, &AtomicBool::new(false))
        .unwrap();
    let updated = loaded(config, &trust);
    assert_eq!(updated.release.unwrap().version.to_string(), "2.0.0");
    assert_eq!(updated.grant.unwrap().1.sha256, manifest::digest(&v2));
    assert!(Review::review_bundle(
        config,
        fs::read_to_string(first).unwrap(),
        None,
        Some(&trust)
    )
    .is_err());
}

#[test]
fn revoked_or_tampered_records_do_not_publish_a_grant() {
    let Some(target) = Target::host() else { return };
    let root = tempfile::tempdir().unwrap();
    let config = root.path();
    let bytes = image_bytes(target, 3);
    let (bundle, trust) = package(config, "1.0.0", manifest_value(target, &bytes), 7);
    let selected = write_image(config, &bytes);
    review(config, &bundle, &trust).install(config).unwrap();
    let generation = loaded(config, &trust).generation;
    Review::review_installed(config, generation, Some(&trust))
        .unwrap()
        .select_image(&selected)
        .unwrap()
        .approve(config, &AtomicBool::new(false))
        .unwrap();

    let state = open(config).unwrap();
    let mut record = read(&state).unwrap().unwrap();
    let installed = record.installed.as_mut().unwrap();
    let image = config
        .join("extensions-broker/viewer-images")
        .join(installed.image.unwrap().to_string())
        .join("image");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&image, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(&image, image_bytes(target, 7)).unwrap();
    assert!(loaded(config, &trust).approved_image().is_none());

    installed.image = Some(Handle::fresh().unwrap());
    write(&state, record.generation, record.installed).unwrap();
    let tampered = loaded(config, &trust);
    assert!(tampered.unavailable.is_some());
    assert!(tampered.approved_image().is_none());
    assert!(status(config).unwrap().unwrap().approved_image().is_none());
}
