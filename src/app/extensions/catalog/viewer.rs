//! Private installation and approval of the official PDF viewer.
use super::{change_lock, permissions::disclosure_lock, ImportPreview};
use crate::app::extensions::{
    distribution::{parse_installable, Release},
    manifest,
    viewer::{Artifact, Definition, Target},
};
use hedit_broker::{
    state::State,
    tool::{Binding, Image, Info, Source, Store},
    Handle,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    time::{Duration, Instant},
};

// Release builds can pin a reviewed public fingerprint here. CLI authoring and
// tests do not alter the trust root used by installation or discovery.
const OFFICIAL_PUBLISHER: Option<&str> = None;
const UNTRUSTED: &str = "The PDF viewer bundle is not signed by the pinned first-party publisher.";
const CHANGED: &str = "The PDF viewer installation changed. Review it again.";
const NO_ARTIFACT: &str = "This release has no native PDF worker for this platform.";
const BAD_IMAGE: &str = "The native PDF worker does not match the reviewed release.";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    generation: Handle,
    installed: Option<Installed>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Installed {
    bundle: String,
    enabled: bool,
    image: Option<Handle>,
}

struct Descriptor {
    definition: Definition,
    release: Release,
    bundle: String,
}

impl Descriptor {
    fn open(bundle: String, trusted: Option<&str>) -> Result<Self, String> {
        let (manifest, release) = parse_installable(&bundle)?;
        let definition = manifest.viewer.ok_or("Choose a PDF viewer bundle.")?;
        let release = release.ok_or("Choose a signed PDF viewer bundle.")?;
        let publisher = release.publisher.as_ref().ok_or(UNTRUSTED)?;
        let fingerprint =
            trusted.ok_or("This build has no first-party PDF viewer publisher key.")?;
        if publisher.fingerprint != fingerprint {
            return Err(UNTRUSTED.into());
        }
        Ok(Self {
            definition,
            release,
            bundle,
        })
    }

    fn target(&self) -> Result<(Target, &Artifact), String> {
        let target = Target::host().ok_or(NO_ARTIFACT)?;
        self.definition
            .artifact(target)
            .map(|artifact| (target, artifact))
            .ok_or_else(|| NO_ARTIFACT.into())
    }

    fn binding(&self, generation: Handle) -> Result<Binding, String> {
        Binding::for_pdf_viewer(generation, &manifest::digest(&self.bundle)).map_err(message)
    }
}

/// A verified catalog entry carries the exact selected artifact and release.
/// A future worker must resolve it under current policy and reverify its bytes.
struct Grant {
    generation: Handle,
    image: Handle,
    binding: Binding,
    target: Target,
    artifact: Artifact,
}

impl Grant {
    fn new(descriptor: &Descriptor, generation: Handle, image: Handle) -> Result<Self, String> {
        let (target, artifact) = descriptor.target()?;
        Ok(Self {
            generation,
            image,
            binding: descriptor.binding(generation)?,
            target,
            artifact: artifact.clone(),
        })
    }

    fn inspect(&self, images: &Store) -> Result<Info, String> {
        let info = images.info(self.image, &self.binding).map_err(message)?;
        self.verify_info(info.bytes, &info.sha256, &info.header)?;
        Ok(info)
    }

    fn verify_info(
        &self,
        bytes: u64,
        sha256: &str,
        header: &hedit_broker::tool::format::Header,
    ) -> Result<(), String> {
        if bytes != self.artifact.size_bytes
            || sha256 != self.artifact.sha256
            || !self.target.matches(header)
        {
            return Err(BAD_IMAGE.into());
        }
        Ok(())
    }

    fn pin(&self, images: &Store, cancel: &AtomicBool) -> Result<Image, String> {
        let image = images
            .resolve(self.image, &self.binding, cancel)
            .map_err(message)?;
        self.verify_info(image.bytes(), image.sha256(), image.header())?;
        Ok(image)
    }

    fn is_current(&self, state: &State) -> bool {
        current(state, Some(self.generation))
            .ok()
            .flatten()
            .and_then(|record| record.installed)
            .is_some_and(|installed| {
                installed.enabled
                    && installed.image == Some(self.image)
                    && Binding::for_pdf_viewer(self.generation, &manifest::digest(installed.bundle))
                        .is_ok_and(|binding| binding == self.binding)
            })
    }
}

pub(in crate::app::extensions) struct Status {
    pub(in crate::app::extensions) generation: Handle,
    pub(in crate::app::extensions) title: String,
    pub(in crate::app::extensions) release: Option<Release>,
    pub(in crate::app::extensions) enabled: bool,
    pub(in crate::app::extensions) target: Option<(Target, Artifact)>,
    pub(in crate::app::extensions) unavailable: Option<String>,
    grant: Option<(Grant, Info)>,
}

impl Status {
    pub(in crate::app::extensions) fn approved_image(&self) -> Option<&Info> {
        self.grant
            .as_ref()
            .filter(|(grant, _)| grant.generation == self.generation)
            .map(|(_, info)| info)
    }

    /// Start with the grant captured by catalog discovery and an explicitly
    /// selected local PDF. The supervisor pins and snapshots it off-thread.
    pub(in crate::app::extensions) fn start_worker(
        self,
        config: PathBuf,
        document: u64,
        generation: u64,
        source: PathBuf,
        wake: impl Fn() + Send + 'static,
    ) -> Result<hedit_broker::viewer::Viewer, hedit_broker::viewer::Error> {
        use hedit_broker::viewer::{Error, Viewer};
        let (grant, _) = self.grant.ok_or(Error::Revoked)?;
        let grant = Arc::new(grant);
        let gate = grant.clone();
        let state = Arc::new(OnceLock::new());
        let background = state.clone();
        let launch_config = config.clone();
        Viewer::start(
            document,
            generation,
            move |cancel| {
                let source = hedit_broker::viewer::Source::select(&source)
                    .map_err(|_| Error::Preparation)?;
                let state: &State = background
                    .get()
                    .and_then(Option::as_ref)
                    .ok_or(Error::Preparation)?;
                let _install = state.lock_viewer_install().map_err(|_| Error::Busy)?;
                if !grant.is_current(state) {
                    return Err(Error::Revoked);
                }
                let images = state.viewer_images().map_err(|_| Error::Preparation)?;
                let image = grant.pin(&images, cancel).map_err(|_| Error::Preparation)?;
                let run = state
                    .viewer_runs()
                    .map_err(|_| Error::Preparation)?
                    .prepare_selected_viewer(
                        image,
                        source,
                        cancel,
                        Instant::now() + Duration::from_secs(10),
                    )
                    .map_err(|error| match error.kind() {
                        std::io::ErrorKind::TimedOut => Error::TimedOut,
                        std::io::ErrorKind::Interrupted => Error::Cancelled,
                        std::io::ErrorKind::WouldBlock => Error::Busy,
                        _ => Error::Preparation,
                    })?;
                // This lock serializes the final generation check and the
                // point when the confined process gains projection access.
                let policy = disclosure_lock(&launch_config).map_err(|_| Error::Busy)?;
                Ok((run, policy))
            },
            move || {
                state
                    .get_or_init(|| open(&config).ok())
                    .as_ref()
                    .is_some_and(|state| gate.is_current(state))
            },
            wake,
        )
    }
}

pub(in crate::app::extensions) struct Review {
    expected: Option<Handle>,
    descriptor: Descriptor,
    pub(in crate::app::extensions) source: Option<PathBuf>,
    pub(in crate::app::extensions) update: bool,
}

impl Review {
    pub(in crate::app::extensions) fn bundle(
        config: &Path,
        preview: ImportPreview,
    ) -> Result<Self, String> {
        Self::review_bundle(
            config,
            preview.text,
            Some(preview.source),
            OFFICIAL_PUBLISHER,
        )
    }

    fn review_bundle(
        config: &Path,
        bundle: String,
        source: Option<PathBuf>,
        trusted: Option<&str>,
    ) -> Result<Self, String> {
        let descriptor = Descriptor::open(bundle, trusted)?;
        let current = read_if_present(config)?;
        let expected = generation(&current);
        let old = current.and_then(|record| record.installed);
        if let Some(old) = &old {
            let previous = Descriptor::open(old.bundle.clone(), trusted)?;
            descriptor.release.check_update(&previous.release)?;
            descriptor.target()?;
        }
        Ok(Self {
            expected,
            descriptor,
            source,
            update: old.is_some(),
        })
    }

    pub(in crate::app::extensions) fn installed(
        config: &Path,
        expected: Handle,
    ) -> Result<Self, String> {
        Self::review_installed(config, expected, OFFICIAL_PUBLISHER)
    }

    fn review_installed(
        config: &Path,
        expected: Handle,
        trusted: Option<&str>,
    ) -> Result<Self, String> {
        let record = read_if_present(config)?
            .filter(|record| record.generation == expected)
            .ok_or(CHANGED)?;
        let installed = record.installed.ok_or(CHANGED)?;
        let descriptor = Descriptor::open(installed.bundle, trusted)?;
        descriptor.target()?;
        Ok(Self {
            expected: Some(expected),
            descriptor,
            source: None,
            update: false,
        })
    }

    pub(in crate::app::extensions) fn title(&self) -> &str {
        &self.descriptor.definition.title
    }

    pub(in crate::app::extensions) fn release(&self) -> &Release {
        &self.descriptor.release
    }

    pub(in crate::app::extensions) fn target(&self) -> Result<(Target, &Artifact), String> {
        self.descriptor.target()
    }

    pub(in crate::app::extensions) fn install(self, config: &Path) -> Result<(), String> {
        // Only a first install writes an unapproved descriptor. Updates stay staged.
        if self.update || self.source.is_none() {
            return Err(CHANGED.into());
        }
        change(config, self.expected, |_| {
            Ok(Some(Installed {
                bundle: self.descriptor.bundle,
                enabled: false,
                image: None,
            }))
        })
    }

    pub(in crate::app::extensions) fn select_image(
        self,
        path: &Path,
    ) -> Result<ImageReview, String> {
        let (target, artifact) = self.target()?;
        let source =
            Source::select_viewer(path, artifact.size_bytes, &artifact.sha256).map_err(message)?;
        if !target.matches(source.header()) {
            return Err(BAD_IMAGE.into());
        }
        Ok(ImageReview {
            review: self,
            source,
        })
    }
}

/// Choosing an image verifies its identity and holds a descriptor for review.
pub(in crate::app::extensions) struct ImageReview {
    pub(in crate::app::extensions) review: Review,
    source: Source,
}

impl ImageReview {
    pub(in crate::app::extensions) fn selected(&self) -> &Path {
        self.source.selected_path()
    }

    pub(in crate::app::extensions) fn approve(
        self,
        config: &Path,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let descriptor = self.review.descriptor;
        let state = open(config)?;
        let _install = state.lock_viewer_install().map_err(message)?;
        let old = current(&state, self.review.expected)?;
        let images = state.viewer_images().map_err(message)?;
        state.sync_viewer_records().map_err(message)?;
        reclaim(&images, old.as_ref());
        let next = Handle::fresh().map_err(message)?;
        let binding = descriptor.binding(next)?;
        let image = images
            .import(self.source, binding.clone(), cancel)
            .map_err(message)?;
        let prepare = (|| {
            let grant = Grant::new(&descriptor, next, image)?;
            grant.pin(&images, cancel)?;
            let policy = change_lock(config)?;
            current(&state, self.review.expected)?;
            grant.inspect(&images)?;
            if cancel.load(Ordering::Acquire) {
                return Err("Viewer approval cancelled.".into());
            }
            Ok(policy)
        })();
        let policy = match prepare {
            Ok(policy) => policy,
            Err(error) => {
                let _ = images.remove(image, &binding);
                return Err(error);
            }
        };
        let activate = write(
            &state,
            next,
            Some(Installed {
                bundle: descriptor.bundle,
                enabled: true,
                image: Some(image),
            }),
        );
        drop(policy);
        // A directory sync error can follow the rename. Retain both images
        // until a subsequent operation can sync the record before reclaiming.
        if activate.is_ok() {
            if let Ok(record) = read(&state) {
                reclaim(&images, record.as_ref());
            }
        }
        activate
    }
}

pub(in crate::app::extensions) fn revoke(
    config: &Path,
    expected: Handle,
    enabled: bool,
) -> Result<(), String> {
    change(config, Some(expected), |installed| {
        let mut installed = installed.ok_or(CHANGED)?;
        installed.enabled = enabled;
        installed.image = None;
        Ok(Some(installed))
    })
}

pub(in crate::app::extensions) fn uninstall(config: &Path, expected: Handle) -> Result<(), String> {
    change(config, Some(expected), |installed| {
        installed.ok_or(CHANGED)?;
        Ok(None)
    })
}

fn change(
    config: &Path,
    expected: Option<Handle>,
    update: impl FnOnce(Option<Installed>) -> Result<Option<Installed>, String>,
) -> Result<(), String> {
    let state = open(config)?;
    {
        let _policy = change_lock(config)?;
        let record = current(&state, expected)?;
        let old = record.and_then(|record| record.installed);
        write(&state, Handle::fresh().map_err(message)?, update(old)?)?;
    }
    // A revocation changes authority even while another window stages an
    // image. Reclamation waits for that staging owner or the next mutation.
    let _ = reclaim_after_change(&state);
    Ok(())
}

fn reclaim_after_change(state: &State) -> Result<(), String> {
    let Some(images) = state.existing_viewer_images().map_err(message)? else {
        return Ok(());
    };
    let _install = state.lock_viewer_install().map_err(message)?;
    let record = read(state)?;
    state.sync_viewer_records().map_err(message)?;
    reclaim(&images, record.as_ref());
    Ok(())
}

pub(in crate::app::extensions) fn status(config: &Path) -> Result<Option<Status>, String> {
    status_with_trust(config, OFFICIAL_PUBLISHER)
}

pub(in crate::app::extensions) fn status_with_trust(
    config: &Path,
    trusted: Option<&str>,
) -> Result<Option<Status>, String> {
    let Some(record) = read_if_present(config)? else {
        return Ok(None);
    };
    let Some(installed) = record.installed else {
        return Ok(None);
    };
    let mut status = Status {
        generation: record.generation,
        title: "PDF Viewer".into(),
        enabled: installed.enabled,
        release: None,
        target: None,
        unavailable: None,
        grant: None,
    };
    let result = (|| {
        let descriptor = Descriptor::open(installed.bundle, trusted)?;
        status.title.clone_from(&descriptor.definition.title);
        status.release = Some(descriptor.release.clone());
        let (target, artifact) = descriptor.target()?;
        status.target = Some((target, artifact.clone()));
        if let Some(image) = installed.image.filter(|_| installed.enabled) {
            let grant = Grant::new(&descriptor, record.generation, image)?;
            let info = grant.inspect(&open(config)?.viewer_images().map_err(message)?)?;
            status.grant = Some((grant, info));
        }
        Ok(())
    })();
    status.unavailable = result.err();
    Ok(Some(status))
}

fn reclaim(images: &Store, record: Option<&Record>) {
    let retained = record
        .and_then(|record| record.installed.as_ref())
        .and_then(|installed| installed.image);
    let _ = images.remove_unused(&BTreeSet::from_iter(retained));
}

fn message(error: std::io::Error) -> String {
    error.to_string()
}

fn open(config: &Path) -> Result<State, String> {
    std::fs::create_dir_all(config).map_err(message)?;
    State::open(config, []).map_err(message)
}

fn read_if_present(config: &Path) -> Result<Option<Record>, String> {
    if !State::viewer_present(config) {
        return Ok(None);
    }
    read(&open(config)?)
}

fn read(state: &State) -> Result<Option<Record>, String> {
    let Some(bytes) = state.viewer_record().map_err(message)? else {
        return Ok(None);
    };
    let record: Record = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if record.version != 1
        || record.installed.as_ref().is_some_and(|installed| {
            installed.bundle.len() as u64 > super::super::distribution::MAX_INSTALL_BYTES
                || (!installed.enabled && installed.image.is_some())
        })
    {
        return Err("The PDF viewer installation record is invalid.".into());
    }
    Ok(Some(record))
}

fn generation(record: &Option<Record>) -> Option<Handle> {
    record.as_ref().map(|record| record.generation)
}

fn current(state: &State, expected: Option<Handle>) -> Result<Option<Record>, String> {
    let record = read(state)?;
    if generation(&record) != expected {
        return Err(CHANGED.into());
    }
    Ok(record)
}

fn write(state: &State, generation: Handle, installed: Option<Installed>) -> Result<(), String> {
    let bytes = serde_json::to_vec(&Record {
        version: 1,
        generation,
        installed,
    })
    .map_err(|error| error.to_string())?;
    state.replace_viewer_record(&bytes).map_err(message)
}

#[cfg(test)]
mod tests;
#[cfg(all(test, unix))]
pub(in crate::app::extensions) use tests::approve_fixture_pdf;
