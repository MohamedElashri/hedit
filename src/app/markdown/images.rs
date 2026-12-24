//! Bound local Markdown image reads, decoding, and retained pixels together.
use super::{local_image_path, PixelBudget, PixelReservation, PreviewImageError, IMAGE_SCHEME};
use eframe::egui;
use egui::load::{
    ImageLoadResult, ImageLoader, ImagePoll, LoadError, SizeHint, SizedTexture, TextureLoadResult,
    TextureLoader, TexturePoll,
};
use image::ImageDecoder as _;
use std::{
    collections::{HashMap, HashSet},
    io::Cursor,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    task::Poll,
    thread,
};

const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PIXELS: u64 = 8 * 1024 * 1024;
const MAX_IMAGES: usize = 128;
const MAX_WORKERS: usize = 2;

#[derive(Default)]
pub(super) struct Images {
    documents: Mutex<HashMap<u64, Document>>,
    cache: Arc<Mutex<Cache>>,
}

struct Document {
    root: PathBuf,
    last_pass: u64,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<String, Entry>,
    sequence: u64,
    working: usize,
    pixels: Arc<PixelBudget>,
}

struct Entry {
    request: u64,
    state: Poll<Result<Raster, PreviewImageError>>,
}

struct Raster {
    image: Arc<egui::ColorImage>,
    _reservation: PixelReservation,
    textures: HashMap<egui::TextureOptions, Texture>,
}

struct Texture {
    handle: egui::TextureHandle,
    _extra_reservation: Option<PixelReservation>,
}

impl Raster {
    fn texture(
        &mut self,
        ctx: &egui::Context,
        uri: &str,
        options: egui::TextureOptions,
        budget: &Arc<PixelBudget>,
    ) -> TextureLoadResult {
        // The raster's reservation also covers its first upload. Extra sampler
        // variants must each reserve their own pixels.
        let first = self.textures.is_empty();
        let texture = match self.textures.entry(options) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let extra = (!first)
                    .then(|| budget.reserve(self.image.pixels().len()))
                    .transpose()
                    .map_err(|error| {
                        LoadError::Loading(PreviewImageError::Capacity(error).message().to_owned())
                    })?;
                let handle = ctx.load_texture(uri, self.image.clone(), options);
                entry.insert(Texture {
                    handle,
                    _extra_reservation: extra,
                })
            }
        };
        Ok(TexturePoll::Ready {
            texture: SizedTexture::new(texture.handle.id(), self.image.source_size()),
        })
    }
}

impl Cache {
    fn byte_size(&self, textures: bool) -> usize {
        self.entries
            .values()
            .filter_map(|entry| match &entry.state {
                Poll::Ready(Ok(raster)) => {
                    let copies = if textures { raster.textures.len() } else { 1 };
                    Some(size_of_val(raster.image.pixels()) * copies)
                }
                _ => None,
            })
            .sum()
    }

    fn complete(&mut self, uri: &str, request: u64, result: Result<egui::ColorImage, String>) {
        self.working -= 1;
        if let Some(entry) = self
            .entries
            .get_mut(uri)
            .filter(|entry| entry.request == request)
        {
            entry.state =
                Poll::Ready(result.map_err(PreviewImageError::Render).and_then(|image| {
                    let reservation = self
                        .pixels
                        .reserve(image.pixels().len())
                        .map_err(PreviewImageError::Capacity)?;
                    Ok(Raster {
                        image: Arc::new(image),
                        _reservation: reservation,
                        textures: HashMap::new(),
                    })
                }));
        }
    }
}

impl Images {
    pub(super) fn with_budget(pixels: Arc<PixelBudget>) -> Self {
        Self {
            cache: Arc::new(Mutex::new(Cache {
                pixels,
                ..Cache::default()
            })),
            ..Self::default()
        }
    }

    pub(super) fn visit(&self, ctx: &egui::Context, id: u64, root: &Path) -> Vec<u64> {
        let pass = ctx.cumulative_pass_nr();
        let mut documents = self.documents.lock().unwrap();
        let mut evict = Vec::new();
        documents.retain(|&other, document| {
            let keep = other == id || document.last_pass >= pass.saturating_sub(1);
            if !keep {
                evict.push(other);
            }
            keep
        });
        let document = documents.entry(id).or_insert_with(|| Document {
            root: root.to_owned(),
            last_pass: pass,
        });
        if document.root != root {
            evict.push(id);
            document.root = root.to_owned();
        }
        document.last_pass = pass;
        drop(documents);
        for id in &evict {
            self.forget_document(*id);
        }
        evict
    }

    pub(super) fn retain(&self, keep: impl Fn(u64) -> bool) {
        let mut documents = self.documents.lock().unwrap();
        let evict: Vec<_> = documents.keys().copied().filter(|id| !keep(*id)).collect();
        for id in &evict {
            documents.remove(id);
        }
        drop(documents);
        for id in evict {
            self.forget_document(id);
        }
    }

    pub(super) fn forget_document(&self, id: u64) {
        self.evict(id, |_, _| true);
    }

    pub(super) fn retain_targets(&self, id: u64, targets: &HashSet<String>) {
        self.evict(id, |uri, target| {
            !targets.contains(uri) && !targets.contains(target)
        });
    }

    fn evict(&self, id: u64, remove: impl Fn(&str, &str) -> bool) {
        let prefix = format!("{IMAGE_SCHEME}{id}/");
        self.cache.lock().unwrap().entries.retain(|uri, _| {
            !uri.strip_prefix(&prefix)
                .is_some_and(|target| remove(uri, target))
        });
    }
}

fn read_image(root: &Path, relative: &Path) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    let file = {
        use super::{windows_image_alias, IMAGE_OUTSIDE_DOCUMENT};
        use hedit_core::file_io::{local_directory_path, open_local_regular};

        let relative = if relative.is_absolute() {
            let (alias, relative) =
                windows_image_alias(root, relative).ok_or(IMAGE_OUTSIDE_DOCUMENT)?;
            let folder = local_directory_path(root).map_err(|_| IMAGE_OUTSIDE_DOCUMENT)?;
            if !local_directory_path(alias).is_ok_and(|alias| alias == folder) {
                return Err(IMAGE_OUTSIDE_DOCUMENT.into());
            }
            relative
        } else {
            relative
        };
        open_local_regular(&root.join(relative)).map_err(|error| error.to_string())?
    };
    #[cfg(not(windows))]
    let file = {
        use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt, OpenOptionsSyncExt};
        let directory = cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())
            .map_err(|error| error.to_string())?;
        #[cfg(target_os = "macos")]
        let relative = if relative.is_absolute() {
            use super::{macos_image_alias, IMAGE_OUTSIDE_DOCUMENT};
            let (alias, relative) =
                macos_image_alias(root, relative).ok_or(IMAGE_OUTSIDE_DOCUMENT)?;
            // Confirm the folder alias before opening the original relative path.
            if !alias.canonicalize().is_ok_and(|folder| folder == root) {
                return Err(IMAGE_OUTSIDE_DOCUMENT.into());
            }
            relative
        } else {
            relative
        };
        let mut options = cap_std::fs::OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No).nonblock(true);
        let file = directory
            .open_with(relative, &options)
            .map_err(|error| error.to_string())?
            .into_std();
        hedit_broker::workspace::local_file_identity(&file).map_err(|error| error.to_string())?;
        file
    };
    hedit_core::file_io::read_bounded(file, MAX_FILE_BYTES).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidData {
            "The image exceeds 32 MiB.".into()
        } else {
            error.to_string()
        }
    })
}

fn decode(bytes: &[u8], side: u32) -> Result<egui::ColorImage, String> {
    decode_with(bytes, side, |_| Ok(())).map(|(image, ())| image)
}

pub(crate) fn decode_with<T>(
    bytes: &[u8],
    side: u32,
    reserve: impl FnOnce(usize) -> Result<T, String>,
) -> Result<(egui::ColorImage, T), String> {
    let error = |error: image::ImageError| error.to_string();
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| error.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(side);
    limits.max_image_height = Some(side);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(error)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err("The image exceeds the Markdown preview pixel limit.".into());
    }
    limits.reserve(decoder.total_bytes()).map_err(error)?;
    decoder.set_limits(limits).map_err(error)?;
    let reservation = reserve(width as usize * height as usize)?;
    let orientation = decoder.orientation().map_err(error)?;
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(error)?;
    image.apply_orientation(orientation);
    let image = image.into_rgba8();
    let dimensions = [image.width() as usize, image.height() as usize];
    Ok((
        egui::ColorImage::from_rgba_unmultiplied(dimensions, image.as_raw()),
        reservation,
    ))
}

impl ImageLoader for Images {
    fn id(&self) -> &str {
        IMAGE_SCHEME
    }

    fn load(&self, ctx: &egui::Context, uri: &str, _: SizeHint) -> ImageLoadResult {
        let decoded = uri
            .strip_prefix(IMAGE_SCHEME)
            .ok_or(LoadError::NotSupported)?;
        let (id, target) = decoded
            .split_once('/')
            .and_then(|(id, target)| Some((id.parse::<u64>().ok()?, target)))
            .ok_or_else(|| LoadError::Loading("Invalid image path".into()))?;
        let documents = self.documents.lock().unwrap();
        let document = documents
            .get(&id)
            .ok_or_else(|| LoadError::Loading("The Markdown file is no longer open".into()))?;
        let root = document.root.clone();
        let path = local_image_path(&root, target).map_err(LoadError::Loading)?;
        let mut cache = self.cache.lock().unwrap();
        if cache.entries.get(uri).is_some_and(|entry| {
            matches!(&entry.state, Poll::Ready(Err(error)) if error.can_retry(&cache.pixels))
        }) {
            cache.entries.remove(uri);
        }
        if let Some(entry) = cache.entries.get(uri) {
            return match &entry.state {
                Poll::Ready(Ok(raster)) => Ok(ImagePoll::Ready {
                    image: raster.image.clone(),
                }),
                Poll::Ready(Err(error)) => Err(LoadError::Loading(error.message().to_owned())),
                Poll::Pending => Ok(ImagePoll::Pending { size: None }),
            };
        }
        if cache.entries.len() >= MAX_IMAGES {
            return Err(LoadError::Loading(
                "The Markdown preview has reached its image count limit.".into(),
            ));
        }
        if cache.working >= MAX_WORKERS {
            return Ok(ImagePoll::Pending { size: None });
        }
        cache.working += 1;
        cache.sequence = cache.sequence.wrapping_add(1);
        let request = cache.sequence;
        cache.entries.insert(
            uri.to_owned(),
            Entry {
                request,
                state: Poll::Pending,
            },
        );
        drop(cache);
        drop(documents);

        let side = ctx.input(|input| input.max_texture_side).clamp(1, 8192) as u32;
        let shared = self.cache.clone();
        let worker_uri = uri.to_owned();
        let worker_context = ctx.clone();
        if let Err(error) = thread::Builder::new()
            .name("hedit-markdown-image".into())
            .spawn(move || {
                let result = super::super::jobs::run(|| decode(&read_image(&root, &path)?, side));
                shared
                    .lock()
                    .unwrap()
                    .complete(&worker_uri, request, result);
                worker_context.request_repaint();
            })
        {
            let error = error.to_string();
            self.cache
                .lock()
                .unwrap()
                .complete(uri, request, Err(error.clone()));
            return Err(LoadError::Loading(error));
        }
        Ok(ImagePoll::Pending { size: None })
    }

    fn forget(&self, uri: &str) {
        self.cache.lock().unwrap().entries.remove(uri);
    }

    fn forget_all(&self) {
        self.cache.lock().unwrap().entries.clear();
    }

    fn byte_size(&self) -> usize {
        self.cache.lock().unwrap().byte_size(false)
    }

    fn has_pending(&self) -> bool {
        self.cache.lock().unwrap().working != 0
    }
}

impl TextureLoader for Images {
    fn id(&self) -> &str {
        IMAGE_SCHEME
    }

    fn load(
        &self,
        ctx: &egui::Context,
        uri: &str,
        options: egui::TextureOptions,
        size_hint: SizeHint,
    ) -> TextureLoadResult {
        if let ImagePoll::Pending { size } = ImageLoader::load(self, ctx, uri, size_hint)? {
            return Ok(TexturePoll::Pending { size });
        }
        let Cache {
            entries, pixels, ..
        } = &mut *self.cache.lock().unwrap();
        match entries.get_mut(uri).map(|entry| &mut entry.state) {
            Some(Poll::Ready(Ok(raster))) => raster.texture(ctx, uri, options, pixels),
            _ => Ok(TexturePoll::Pending { size: None }),
        }
    }

    fn forget(&self, uri: &str) {
        ImageLoader::forget(self, uri);
    }

    fn forget_all(&self) {
        ImageLoader::forget_all(self);
    }

    fn byte_size(&self) -> usize {
        self.cache.lock().unwrap().byte_size(true)
    }
}

#[cfg(test)]
mod image_path_tests {
    use super::*;
    #[cfg(unix)]
    use std::time::Duration;

    #[test]
    fn image_pixels_must_fit_the_renderer_before_decoding() {
        use image::ImageEncoder as _;
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[255; 24], 3, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        assert_eq!(decode(&png, 3).unwrap().resolution(), [3, 2]);
        assert!(decode(&png, 2).is_err());
    }

    #[test]
    fn stale_image_completion_does_not_restore_evicted_pixels() {
        let mut cache = Cache::default();
        let uri = "hedit-markdown://1/sample.png";
        cache.entries.insert(
            uri.to_owned(),
            Entry {
                request: 2,
                state: Poll::Pending,
            },
        );
        cache.working = 2;
        let image = egui::ColorImage::filled([3, 2], egui::Color32::WHITE);
        cache.complete(uri, 1, Ok(image.clone()));
        assert_eq!(cache.byte_size(false), 0);
        assert!(cache.entries[uri].state.is_pending());
        cache.complete(uri, 2, Ok(image));
        assert_eq!(cache.byte_size(false), 24);
        assert_eq!(cache.working, 0);
    }

    #[test]
    fn texture_upload_keeps_its_budget_until_preview_eviction() {
        let pixels = Arc::new(PixelBudget::default());
        let images = Arc::new(Images::with_budget(pixels.clone()));
        let ctx = egui::Context::default();
        ctx.options_mut(|options| options.reduce_texture_memory = true);
        ctx.add_texture_loader(images.clone());
        let dir = tempfile::tempdir().unwrap();
        images.visit(&ctx, 1, dir.path());
        let uri = "hedit-markdown://1/sample.png";
        let held = pixels.reserve(super::super::RETAINED_PIXELS - 1).unwrap();
        let mut cache = images.cache.lock().unwrap();
        cache.entries.insert(
            uri.to_owned(),
            Entry {
                request: 1,
                state: Poll::Pending,
            },
        );
        cache.working = 1;
        let image = egui::ColorImage::filled([3, 2], egui::Color32::WHITE);
        cache.complete(uri, 1, Ok(image.clone()));
        let Poll::Ready(Err(error)) = &cache.entries[uri].state else {
            panic!("expected temporary capacity failure");
        };
        assert!(!error.can_retry(&pixels));
        drop(held);
        assert!(error.can_retry(&pixels));

        cache.working = 1;
        cache.complete(uri, 1, Ok(image));
        drop(cache);
        let Ok(TexturePoll::Ready { texture }) =
            ctx.try_load_texture(uri, egui::TextureOptions::LINEAR, SizeHint::default())
        else {
            panic!("expected uploaded texture");
        };
        assert!(ctx.tex_manager().read().meta(texture.id).is_some());
        assert!(pixels.reserve(super::super::RETAINED_PIXELS).is_err());
        images.forget_document(1);
        assert!(ctx.tex_manager().read().meta(texture.id).is_none());
        assert!(images.cache.lock().unwrap().entries.is_empty());
        assert!(pixels.reserve(super::super::RETAINED_PIXELS).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn network_and_device_images_are_rejected_before_starting_io() {
        let images = Images::default();
        let ctx = egui::Context::default();
        let _ = images.visit(&ctx, 1, Path::new(r"C:\notes"));
        for target in [
            "%5C%5Cserver.invalid%5Cshare%5Cimage.png",
            "//server.invalid/share/image.png",
            "%5C%5C%3F%5CUNC%5Cserver.invalid%5Cshare%5Cimage.png",
            "%5C%5C.%5Cpipe%5Cimage.png",
            "%5C%5C%3F%5CGLOBALROOT%5CDevice%5Cimage.png",
        ] {
            let uri = format!("{IMAGE_SCHEME}1/{target}");
            let error = ImageLoader::load(&images, &ctx, &uri, SizeHint::default())
                .err()
                .expect("network and device images must be rejected")
                .to_string();
            assert!(error.contains("Network shares and device paths"), "{error}");
            assert_eq!(images.cache.lock().unwrap().working, 0);
            assert!(images.cache.lock().unwrap().entries.is_empty());
        }
        for target in ["image.png", "assets/a.png"] {
            assert!(local_image_path(Path::new(r"C:\notes"), target).is_ok());
        }
        for target in ["../image.png", "D:/images/a.png", r"\\?\D:\images\a.png"] {
            assert!(local_image_path(Path::new(r"C:\notes"), target).is_err());
        }
        assert!(local_image_path(Path::new(r"\\server.invalid\share"), "a.png").is_err());

        let canonical_root = Path::new(r"\\?\C:\Users\runneradmin\notes");
        let short_target = r"C:\Users\RUNNER~1\notes\image.png";
        assert_eq!(
            local_image_path(canonical_root, short_target).unwrap(),
            Path::new(short_target)
        );
        for target in [
            r"D:\Users\runneradmin\notes\image.png",
            r"C:Users\runneradmin\notes\image.png",
            r"C:\Users\RUNNER~1\notes\..\image.png",
            r"C:\Users\RUNNER~1\..\runneradmin\notes\image.png",
            "assets/../image.png",
        ] {
            assert!(
                local_image_path(canonical_root, target).is_err(),
                "{target}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn absolute_windows_images_verify_the_folder_before_reading() {
        use super::super::IMAGE_OUTSIDE_DOCUMENT;

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("notes");
        let other = directory.path().join("notes-other");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&other).unwrap();
        let inside = root.join("image.png");
        let outside = other.join("image.png");
        std::fs::write(&inside, b"local bytes").unwrap();
        std::fs::write(&outside, b"outside bytes").unwrap();

        let root = root.canonicalize().unwrap();
        let inside = local_image_path(&root, inside.to_str().unwrap()).unwrap();
        assert_eq!(read_image(&root, &inside).unwrap(), b"local bytes");
        let outside = local_image_path(&root, outside.to_str().unwrap()).unwrap();
        assert_eq!(
            read_image(&root, &outside).unwrap_err(),
            IMAGE_OUTSIDE_DOCUMENT
        );
    }

    #[cfg(unix)]
    #[test]
    fn automatic_images_reject_parent_paths_and_links_outside_the_document() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("notes");
        let images = root.join("images");
        std::fs::create_dir_all(&images).unwrap();
        let outside = directory.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(images.join("diagram.png"), b"local bytes").unwrap();
        std::fs::write(outside.join("diagram.png"), b"outside bytes").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();

        assert!(local_image_path(&root, "%2e%2e/outside/diagram.png").is_err());
        assert!(local_image_path(&root, outside.join("diagram.png").to_str().unwrap()).is_err());
        let inside = local_image_path(&root, "images/diagram.png").unwrap();
        assert_eq!(read_image(&root, &inside).unwrap(), b"local bytes");
        let linked = local_image_path(&root, "linked/diagram.png").unwrap();
        assert!(read_image(&root, &linked).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn fifo_images_are_rejected_without_waiting_for_a_writer() {
        use std::{fs, os::unix::fs::OpenOptionsExt, process::Command, sync::mpsc};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("image.png");
        assert!(Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let root = directory.path().to_owned();
        let (tx, rx) = mpsc::channel();
        let worker =
            thread::spawn(move || tx.send(read_image(&root, Path::new("image.png"))).unwrap());
        let result = rx.recv_timeout(Duration::from_secs(2));
        // Release an unfixed reader before asserting, so a failing regression
        // test never leaves a blocked thread behind.
        let _ = fs::OpenOptions::new()
            .write(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
            .open(&path);
        worker.join().unwrap();
        assert!(result
            .expect("opening a FIFO blocked the image worker")
            .is_err());
    }
}
