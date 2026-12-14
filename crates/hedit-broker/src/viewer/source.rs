//! Host-only selection and revalidation of a local PDF source.
use crate::workspace::{identity, Stamp};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub struct Source {
    path: PathBuf,
    file: File,
    stamp: Stamp,
}

impl Source {
    /// Inspect only the bounded PDF signature prefix before dispatch.
    pub fn pdf_path(path: &Path) -> io::Result<Option<PathBuf>> {
        let source = Self::select(path)?;
        let mut prefix = [0; super::wire::PDF_HEADER_PREFIX];
        let bytes = source.stamp.bytes.min(prefix.len() as u64) as usize;
        (&source.file).read_exact(&mut prefix[..bytes])?;
        source.verify()?;
        if !super::wire::has_pdf_header(&prefix[..bytes]) {
            return Ok(None);
        }
        let canonical = path.canonicalize()?;
        if identity::regular_descriptor(&open_selected(&canonical)?)? != (source.stamp, 1) {
            return Err(changed());
        }
        Ok(Some(canonical))
    }

    /// Call on the background host after explicit selection or an authorized
    /// reload of that selection. The path never travels to the worker.
    pub fn select(path: &Path) -> io::Result<Self> {
        let file = open_selected(path)?;
        let (stamp, links) = identity::regular_descriptor(&file)?;
        if links != 1 {
            return Err(changed());
        }
        let source = Self {
            path: path.to_owned(),
            file,
            stamp,
        };
        source.verify()?;
        Ok(source)
    }

    pub fn stamp(&self) -> &Stamp {
        &self.stamp
    }

    pub(crate) fn file(&self) -> io::Result<File> {
        self.file.try_clone()
    }

    pub(crate) fn verify(&self) -> io::Result<()> {
        let named = open_selected(&self.path)?;
        let expected = (self.stamp.clone(), 1);
        if identity::regular_descriptor(&named)? != expected
            || identity::regular_descriptor(&self.file)? != expected
        {
            return Err(changed());
        }
        Ok(())
    }
}

fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The selected PDF changed during snapshotting.",
    )
}

fn open_selected(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(changed());
    }
    #[cfg(windows)]
    return hedit_core::file_io::open_local_regular(path);
    #[cfg(unix)]
    {
        use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
        use cap_std::{
            ambient_authority,
            fs::{Dir, OpenOptions},
        };
        use std::path::Component;

        // Walk from a pinned root. Capabilities and no-follow opens prevent
        // links in any component from silently retargeting the selection.
        let mut directories = vec![Dir::open_ambient_dir("/", ambient_authority())?];
        let mut parts = path.components().peekable();
        while let Some(part) = parts.next() {
            match part {
                Component::RootDir | Component::CurDir => {}
                Component::ParentDir => {
                    if directories.len() > 1 {
                        directories.pop();
                    }
                }
                Component::Normal(name) if parts.peek().is_none() => {
                    use cap_std::fs::OpenOptionsExt as CapOpenOptionsExt;
                    let mut options = OpenOptions::new();
                    options.read(true).follow(FollowSymlinks::No);
                    CapOpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
                    let file = directories
                        .last()
                        .unwrap()
                        .open_with(name, &options)?
                        .into_std();
                    if !file.metadata()?.is_file() || !identity::local_viewer_file(&file)? {
                        return Err(changed());
                    }
                    return Ok(file);
                }
                Component::Normal(name) => {
                    let child =
                        cap_fs_ext::DirExt::open_dir_nofollow(directories.last().unwrap(), name)?;
                    directories.push(child);
                }
                _ => return Err(changed()),
            }
        }
        Err(changed())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn parent_components_resolve_without_allowing_a_redirected_directory() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().canonicalize().unwrap();
        std::fs::create_dir(directory.join("child")).unwrap();
        let path = directory.join("paper.pdf");
        std::fs::write(&path, b"%PDF-1.7\n").unwrap();
        assert_eq!(
            Source::pdf_path(&directory.join("child/../paper.pdf")).unwrap(),
            Some(path),
        );
        std::os::unix::fs::symlink(directory.join("child"), directory.join("alias")).unwrap();
        assert!(Source::pdf_path(&directory.join("alias/../paper.pdf")).is_err());
    }

    #[test]
    fn selection_survives_no_alias_or_replacement() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap().join("selected.pdf");
        std::fs::write(&path, b"selected").unwrap();
        let source = Source::select(&path).unwrap();
        let alias = path.with_extension("alias");
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        assert!(Source::select(&alias).is_err());
        std::fs::remove_file(&alias).unwrap();
        std::fs::hard_link(&path, &alias).unwrap();
        assert!(source.verify().is_err());
        std::fs::remove_file(&alias).unwrap();
        std::fs::rename(&path, &alias).unwrap();
        std::fs::write(&path, b"selected").unwrap();
        assert!(source.verify().is_err());
    }
}
