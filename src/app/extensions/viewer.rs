//! The closed first-party viewer manifest. Installation authority lives in the catalog.
use hedit_broker::tool::format::{Architecture, Header, Platform, MAX_IMAGE_BYTES};
use serde::Deserialize;
use std::collections::BTreeMap;

pub(super) const API_VERSION: u32 = 6;
pub(super) const PACKAGE: &str = "hedit.pdf";
pub(super) const PROTOCOL_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Target {
    #[serde(rename = "linux-x86_64")]
    LinuxX86_64,
    LinuxAarch64,
    MacosAarch64,
    MacosUniversal,
    #[serde(rename = "windows-x86_64")]
    WindowsX86_64,
}

impl Target {
    pub(super) fn host() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Some(Self::LinuxX86_64),
            ("linux", "aarch64") => Some(Self::LinuxAarch64),
            ("macos", "aarch64") => Some(Self::MacosAarch64),
            ("windows", "x86_64") => Some(Self::WindowsX86_64),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "linux-x86_64",
            Self::LinuxAarch64 => "linux-aarch64",
            Self::MacosAarch64 => "macos-aarch64",
            Self::MacosUniversal => "macos-universal",
            Self::WindowsX86_64 => "windows-x86_64",
        }
    }

    fn file_name(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "hedit-pdf-worker.exe",
            _ => "hedit-pdf-worker",
        }
    }

    pub(super) fn matches(self, header: &Header) -> bool {
        use Architecture::{Aarch64, X86_64};
        let (platform, architectures): (_, &[_]) = match self {
            Self::LinuxX86_64 => (Platform::Linux, &[X86_64]),
            Self::LinuxAarch64 => (Platform::Linux, &[Aarch64]),
            Self::MacosAarch64 => (Platform::Macos, &[Aarch64]),
            Self::MacosUniversal => (Platform::Macos, &[X86_64, Aarch64]),
            Self::WindowsX86_64 => (Platform::Windows, &[X86_64]),
        };
        header.platform == platform
            && header
                .architectures
                .iter()
                .copied()
                .eq(architectures.iter().copied())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Artifact {
    pub(super) file_name: String,
    pub(super) sha256: String,
    pub(super) size_bytes: u64,
}

#[derive(Clone, Debug)]
pub(super) struct Definition {
    pub(super) title: String,
    artifacts: BTreeMap<Target, Artifact>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    api_version: u32,
    id: String,
    viewer: Viewer,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Viewer {
    id: String,
    title: String,
    extensions: [String; 1],
    media_type: String,
    presentation: String,
    protocol_version: u16,
    permissions: [String; 2],
    #[serde(deserialize_with = "artifacts")]
    artifacts: BTreeMap<Target, Artifact>,
}

fn artifacts<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<BTreeMap<Target, Artifact>, D::Error> {
    use serde::de::{Error, MapAccess, Visitor};
    struct Unique;
    impl<'de> Visitor<'de> for Unique {
        type Value = BTreeMap<Target, Artifact>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a map of distinct viewer targets")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut artifacts = BTreeMap::new();
            while let Some((target, artifact)) = map.next_entry()? {
                if artifacts.insert(target, artifact).is_some() {
                    return Err(A::Error::custom("Duplicate viewer artifact target."));
                }
            }
            Ok(artifacts)
        }
    }
    input.deserialize_map(Unique)
}

impl Definition {
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let Manifest {
            api_version,
            id,
            viewer,
        } = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let mut permissions = viewer.permissions;
        permissions.sort_unstable();
        if api_version != API_VERSION
            || id != PACKAGE
            || viewer.id != "pdf"
            || viewer.extensions != ["pdf"]
            || viewer.media_type != "application/pdf"
            || viewer.presentation != "paged_raster_v1"
            || viewer.protocol_version != PROTOCOL_VERSION
            || permissions != ["viewer.document.read", "viewer.render"]
        {
            return Err(
                "API 6 requires the PDF viewer identity, permissions and protocol 1.".into(),
            );
        }
        if viewer.title.is_empty()
            || viewer.title.len() > 128
            || viewer.title.trim() != viewer.title
            || viewer.title.chars().any(|ch| {
                ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        {
            return Err("Choose a viewer title of 1–128 bytes without surrounding whitespace or control characters.".into());
        }
        if viewer.artifacts.is_empty()
            || viewer.artifacts.iter().any(|(target, artifact)| {
                artifact.file_name != target.file_name()
                    || !(32..=MAX_IMAGE_BYTES).contains(&artifact.size_bytes)
                    || artifact.sha256.len() != 64
                    || !artifact
                        .sha256
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
        {
            return Err(
                "Declare exact native viewer filenames, lengths and lowercase SHA-256 digests."
                    .into(),
            );
        }
        Ok(Self {
            title: viewer.title,
            artifacts: viewer.artifacts,
        })
    }

    pub(super) fn artifact(&self, target: Target) -> Option<(Target, &Artifact)> {
        if let Some(artifact) = self.artifacts.get(&target) {
            return Some((target, artifact));
        }
        // Previously installed signed bundles describe the original universal image.
        if target == Target::MacosAarch64 {
            return self
                .artifacts
                .get(&Target::MacosUniversal)
                .map(|artifact| (Target::MacosUniversal, artifact));
        }
        None
    }
}
