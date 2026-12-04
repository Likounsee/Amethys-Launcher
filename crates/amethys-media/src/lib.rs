//! Local media layout for Amethys.
//!
//! This crate deliberately does not download remote artwork. It provides safe,
//! deterministic locations for user-library media and provider catalogue cache.

use std::{
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

/// Maximum size for a user-selected image copied into the local media cache.
const MAX_LIBRARY_ASSET_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Icon,
    Logo,
    Cover,
    Banner,
}

impl MediaKind {
    pub const ALL: [Self; 4] = [Self::Icon, Self::Logo, Self::Cover, Self::Banner];

    pub const fn file_stem(self) -> &'static str {
        match self {
            Self::Icon => "icon",
            Self::Logo => "logo",
            Self::Cover => "cover",
            Self::Banner => "banner",
        }
    }
}

/// A provider namespace; it is never used as the Amethys Game ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderKey(String);

impl ProviderKey {
    pub fn new(value: impl Into<String>) -> Result<Self, MediaPathError> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 48
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(MediaPathError::InvalidProvider);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MediaPathError {
    #[error("provider key or game ID is invalid")]
    InvalidProvider,
    #[error("media extension must be png, jpg, jpeg or bmp")]
    InvalidExtension,
    #[error("source media file does not exist or is not a regular file")]
    InvalidSource,
    #[error("source media file exceeds the 32 MiB size limit")]
    TooLarge,
    #[error("media directory could not be prepared: {0}")]
    Io(#[from] io::Error),
}

/// Resolves media paths beneath the per-user Amethys data directory.
#[derive(Debug, Clone)]
pub struct MediaStore {
    root: PathBuf,
}

impl MediaStore {
    /// data_root is normally returned by amethys_config::data_directory().
    pub fn new(data_root: impl Into<PathBuf>) -> Self {
        Self {
            root: data_root.into().join("media"),
        }
    }

    /// Creates the library and remote-cache roots.
    pub fn prepare(&self) -> Result<(), MediaPathError> {
        ensure_media_root(&self.root)?;
        ensure_real_directory(&self.library_root())?;
        ensure_real_directory(&self.catalogue_cache_root())?;
        Ok(())
    }

    /// Root directory containing all local Amethys media.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn library_root(&self) -> PathBuf {
        self.root.join("library")
    }

    pub fn catalogue_cache_root(&self) -> PathBuf {
        self.root.join("catalogue-cache")
    }

    /// Path for an image owned by the user's local library entry.
    pub fn library_asset(
        &self,
        game_id: &str,
        kind: MediaKind,
        extension: &str,
    ) -> Result<PathBuf, MediaPathError> {
        validate_game_id(game_id)?;
        Ok(self.library_root().join(game_id).join(format!(
            "{}.{}",
            kind.file_stem(),
            valid_extension(extension)?
        )))
    }

    /// Path for a remote catalogue image cached for a provider item.
    /// External IDs are hex-encoded so arbitrary provider IDs remain one safe component.
    pub fn catalogue_asset(
        &self,
        provider: &ProviderKey,
        external_id: &str,
        kind: MediaKind,
        extension: &str,
    ) -> Result<PathBuf, MediaPathError> {
        if external_id.is_empty() || external_id.len() > 256 {
            return Err(MediaPathError::InvalidProvider);
        }
        let encoded_id = external_id
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();

        // Hex encoding doubles the input size. Keep every path component
        // below common filesystem limits even for the maximum accepted ID.
        let mut item_directory = self.catalogue_cache_root().join(provider.as_str());
        for chunk in encoded_id.as_bytes().chunks(128) {
            let component =
                String::from_utf8(chunk.to_vec()).map_err(|_| MediaPathError::InvalidProvider)?;
            item_directory.push(component);
        }

        Ok(item_directory.join(format!(
            "{}.{}",
            kind.file_stem(),
            valid_extension(extension)?
        )))
    }

    /// Imports a user-selected image into the local library media store.
    ///
    /// The source is copied through a temporary file in the destination directory so
    /// an interrupted copy cannot leave a partially written cover at its final path.
    /// The returned path is deterministic and uses the source image extension.
    pub fn import_library_asset(
        &self,
        game_id: &str,
        kind: MediaKind,
        source: &Path,
    ) -> Result<PathBuf, MediaPathError> {
        if !source.is_file() {
            return Err(MediaPathError::InvalidSource);
        }
        if fs::metadata(source)?.len() > MAX_LIBRARY_ASSET_BYTES {
            return Err(MediaPathError::TooLarge);
        }
        let extension = source
            .extension()
            .and_then(|value| value.to_str())
            .ok_or(MediaPathError::InvalidExtension)?;
        let destination = self.library_asset(game_id, kind, extension)?;
        self.prepare_asset_path(&destination)?;

        let parent = destination
            .parent()
            .ok_or(MediaPathError::InvalidProvider)?;
        let temporary = parent.join(format!(
            ".{}.import-{}-{}.{}",
            kind.file_stem(),
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            extension.trim_start_matches('.').to_ascii_lowercase(),
        ));
        let copy_result = (|| {
            let input = fs::File::open(source)?;
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            let copied = io::copy(&mut input.take(MAX_LIBRARY_ASSET_BYTES + 1), &mut output)?;
            if copied > MAX_LIBRARY_ASSET_BYTES {
                return Err(MediaPathError::TooLarge);
            }
            output.sync_all()?;
            Ok(())
        })();
        if let Err(error) = copy_result {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        let result = replace_file(&temporary, &destination);
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result?;

        // Persist the directory entry as well as the file contents so a
        // successful import survives a sudden shutdown on filesystems that
        // support syncing directory metadata.
        #[cfg(unix)]
        fs::File::open(parent)?.sync_all()?;

        // A game has exactly one active local asset per media kind. Remove stale
        // extensions only after the new file has been installed successfully.
        let active_extension = extension.trim_start_matches('.').to_ascii_lowercase();
        for stale_extension in ["png", "jpg", "jpeg", "bmp"] {
            if stale_extension != active_extension {
                if let Ok(stale_path) = self.library_asset(game_id, kind, stale_extension) {
                    let _ = fs::remove_file(stale_path);
                }
            }
        }
        Ok(destination)
    }

    /// Creates parent directories for a path returned by this store.
    ///
    /// Every directory below the media root is checked with symlink_metadata
    /// before it is used. A symlink in the library/cache hierarchy must not
    /// redirect an import outside the Amethys data directory.
    pub fn prepare_asset_path(&self, path: &Path) -> Result<(), MediaPathError> {
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| MediaPathError::InvalidProvider)?;
        let mut components = relative.components().peekable();
        if components
            .clone()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(MediaPathError::InvalidProvider);
        }

        ensure_media_root(&self.root)?;
        let mut directory = self.root.clone();
        while let Some(component) = components.next() {
            if components.peek().is_none() {
                break;
            }
            let Component::Normal(name) = component else {
                return Err(MediaPathError::InvalidProvider);
            };
            directory.push(name);
            ensure_real_directory(&directory)?;
        }
        Ok(())
    }
}

/// Rejects symlinked or non-directory ancestors before recursive creation.
fn is_link_or_reparse_point(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        metadata.file_type().is_symlink()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn reject_symlink_ancestors(path: &Path) -> Result<(), MediaPathError> {
    for ancestor in path
        .ancestors()
        .filter(|ancestor| !ancestor.as_os_str().is_empty())
    {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if is_link_or_reparse_point(&metadata) || !metadata.is_dir() => {
                return Err(MediaPathError::InvalidProvider);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn ensure_media_root(root: &Path) -> Result<(), MediaPathError> {
    if let Some(parent) = root.parent() {
        // Validate the entire existing ancestry before and after recursive creation.
        // Checking only the final media directory would allow an earlier symlink to redirect it.
        reject_symlink_ancestors(parent)?;
        fs::create_dir_all(parent)?;
        reject_symlink_ancestors(parent)?;
    }
    ensure_real_directory(root)
}

fn ensure_real_directory(path: &Path) -> Result<(), MediaPathError> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(MediaPathError::InvalidProvider);
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace_file(source: &Path, destination: &Path) -> Result<(), MediaPathError> {
    // The temporary file is created beside the destination, so rename stays
    // on the same volume and atomically replaces the previous file.
    fs::rename(source, destination)?;
    Ok(())
}

#[cfg(windows)]
fn replace_file(source: &Path, destination: &Path) -> Result<(), MediaPathError> {
    // std::fs::rename cannot replace an existing file on Windows. Move the
    // old asset aside only after the new copy is complete, then restore it if
    // installing the replacement fails.
    let backup = source.with_extension("previous");
    let had_destination = match fs::rename(destination, &backup) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };

    if let Err(error) = fs::rename(source, destination) {
        if had_destination {
            fs::rename(&backup, destination)?;
        }
        return Err(error.into());
    }

    if had_destination {
        let _ = fs::remove_file(backup);
    }
    Ok(())
}

fn validate_game_id(value: &str) -> Result<(), MediaPathError> {
    // A single dot or parent component is technically a valid filename on
    // common filesystems, but must never be accepted as a library directory ID.
    if value.is_empty()
        || matches!(value, "." | "..")
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(MediaPathError::InvalidProvider);
    }
    Ok(())
}

fn valid_extension(extension: &str) -> Result<&str, MediaPathError> {
    match extension
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Ok("png"),
        "jpg" => Ok("jpg"),
        "jpeg" => Ok("jpeg"),
        "bmp" => Ok("bmp"),
        _ => Err(MediaPathError::InvalidExtension),
    }
}

#[cfg(test)]
mod tests {
    use super::{MediaKind, MediaPathError, MediaStore, ProviderKey};
    use std::path::PathBuf;

    #[test]
    fn library_assets_are_independent_of_install_paths_and_provider_ids() {
        let store = MediaStore::new("amethys-data");
        assert_eq!(
            store
                .library_asset("game-3000", MediaKind::Cover, "png")
                .expect("valid path"),
            PathBuf::from("amethys-data/media/library/game-3000/cover.png")
        );
    }

    #[test]
    fn library_game_ids_are_safe_path_components() {
        let store = MediaStore::new("amethys-data");
        assert!(store.library_asset(".", MediaKind::Cover, "png").is_err());
        assert!(store.library_asset("..", MediaKind::Cover, "png").is_err());
        assert!(
            store
                .library_asset("../escape", MediaKind::Cover, "png")
                .is_err()
        );
        assert!(
            store
                .library_asset("game/42", MediaKind::Cover, "png")
                .is_err()
        );
        assert!(
            store
                .library_asset("game-42", MediaKind::Cover, "png")
                .is_ok()
        );
    }

    #[test]
    fn catalogue_external_ids_are_encoded_as_one_safe_component() {
        let store = MediaStore::new("amethys-data");
        let provider = ProviderKey::new("steam").expect("valid provider");
        let path = store
            .catalogue_asset(&provider, "../../game/42", MediaKind::Banner, "png")
            .expect("external IDs are encoded");
        assert!(
            path.to_string_lossy()
                .contains("2e2e2f2e2e2f67616d652f3432")
        );
        assert!(!path.to_string_lossy().contains("../../game"));
    }

    #[test]
    fn maximum_catalogue_external_ids_fit_in_safe_path_components() {
        let store = MediaStore::new("amethys-data");
        let provider = ProviderKey::new("steam").expect("valid provider");
        let external_id = "x".repeat(256);
        let path = store
            .catalogue_asset(&provider, &external_id, MediaKind::Cover, "png")
            .expect("maximum external ID is supported");
        let relative = path
            .strip_prefix(store.catalogue_cache_root())
            .expect("catalogue path stays under its root");
        let components = relative
            .components()
            .filter_map(|component| match component {
                std::path::Component::Normal(value) => Some(value.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(components.first().map(String::as_str), Some("steam"));
        assert_eq!(components.last().map(String::as_str), Some("cover.png"));
        let id_components = &components[1..components.len() - 1];
        assert_eq!(id_components.len(), 4);
        assert!(id_components.iter().all(|component| component.len() <= 128));
        assert_eq!(id_components.concat(), "78".repeat(256));
    }

    #[test]
    fn invalid_provider_and_extension_are_rejected() {
        assert!(matches!(
            ProviderKey::new("../steam"),
            Err(MediaPathError::InvalidProvider)
        ));
        let store = MediaStore::new("amethys-data");
        let provider = ProviderKey::new("steam").expect("valid provider");
        assert!(matches!(
            store.catalogue_asset(&provider, "123", MediaKind::Cover, "exe"),
            Err(MediaPathError::InvalidExtension)
        ));
    }

    #[test]
    fn importing_library_asset_copies_supported_image_to_game_directory() {
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-media-import-{}-{unique}",
            std::process::id()
        ));
        let source = root.join("picked-cover.PNG");
        let store = MediaStore::new(root.join("data"));
        fs::create_dir_all(&root).unwrap();
        fs::write(&source, b"image bytes").unwrap();

        let imported = store
            .import_library_asset("3000", MediaKind::Cover, &source)
            .unwrap();
        assert_eq!(imported, root.join("data/media/library/3000/cover.png"));
        assert_eq!(fs::read(&imported).unwrap(), b"image bytes");

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn importing_same_cover_format_replaces_existing_file() {
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-media-same-format-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let first_source = root.join("first.png");
        let second_source = root.join("second.png");
        fs::write(&first_source, b"old cover").unwrap();
        fs::write(&second_source, b"new cover").unwrap();
        let store = MediaStore::new(root.join("data"));

        let destination = store
            .import_library_asset("3000", MediaKind::Cover, &first_source)
            .unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"old cover");

        let replaced = store
            .import_library_asset("3000", MediaKind::Cover, &second_source)
            .unwrap();
        assert_eq!(replaced, destination);
        assert_eq!(fs::read(&replaced).unwrap(), b"new cover");

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn importing_new_cover_format_removes_stale_extensions() {
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-media-replace-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let old_source = root.join("old.jpg");
        let new_source = root.join("new.png");
        fs::write(&old_source, b"old").unwrap();
        fs::write(&new_source, b"new").unwrap();
        let store = MediaStore::new(root.join("data"));

        let old_path = store
            .import_library_asset("3000", MediaKind::Cover, &old_source)
            .unwrap();
        assert!(old_path.is_file());
        let new_path = store
            .import_library_asset("3000", MediaKind::Cover, &new_source)
            .unwrap();

        assert_eq!(fs::read(&new_path).unwrap(), b"new");
        assert!(!old_path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_oversized_replacement_preserves_the_previous_cover() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-preserve-cover-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let original = root.join("original.png");
        let oversized = root.join("oversized.png");
        std::fs::write(&original, b"known-good-cover").unwrap();
        let file = std::fs::File::create(&oversized).unwrap();
        file.set_len(super::MAX_LIBRARY_ASSET_BYTES + 1).unwrap();
        drop(file);

        let store = MediaStore::new(root.join("data"));
        let destination = store
            .import_library_asset("3000", MediaKind::Cover, &original)
            .unwrap();
        assert!(matches!(
            store.import_library_asset("3000", MediaKind::Cover, &oversized),
            Err(MediaPathError::TooLarge)
        ));
        assert_eq!(std::fs::read(&destination).unwrap(), b"known-good-cover");

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn importing_oversized_media_is_rejected_without_creating_a_destination() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-oversized-media-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("large.png");
        let file = std::fs::File::create(&source).unwrap();
        file.set_len(super::MAX_LIBRARY_ASSET_BYTES + 1).unwrap();
        drop(file);

        let store = MediaStore::new(root.join("data"));
        assert!(matches!(
            store.import_library_asset("3000", MediaKind::Cover, &source),
            Err(MediaPathError::TooLarge)
        ));
        assert!(
            !store
                .library_asset("3000", MediaKind::Cover, "png")
                .unwrap()
                .exists()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn importing_library_asset_rejects_unsupported_extensions_and_missing_sources() {
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-media-invalid-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let store = MediaStore::new(root.join("data"));
        let unsupported = root.join("cover.exe");
        fs::write(&unsupported, b"not an image").unwrap();

        assert!(matches!(
            store.import_library_asset("3000", MediaKind::Cover, &unsupported),
            Err(MediaPathError::InvalidExtension)
        ));
        assert!(matches!(
            store.import_library_asset("3000", MediaKind::Cover, &root.join("missing.png")),
            Err(MediaPathError::InvalidSource)
        ));

        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn asset_import_refuses_symlinked_game_directories() {
        use std::{
            fs,
            os::unix::fs::symlink,
            time::{SystemTime, UNIX_EPOCH},
        };

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-media-symlink-{}-{nonce}",
            std::process::id()
        ));
        let data = root.join("data");
        let outside = root.join("outside");
        fs::create_dir_all(data.join("media/library")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        symlink(&outside, data.join("media/library/3000")).unwrap();

        let store = MediaStore::new(&data);
        let destination = store
            .library_asset("3000", MediaKind::Cover, "png")
            .unwrap();
        let result = store.prepare_asset_path(&destination);

        assert!(
            result.is_err(),
            "a symlinked game directory must be rejected"
        );
        assert!(!outside.join("cover.png").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn media_root_creation_rejects_symlinked_ancestor() {
        use std::{
            fs,
            os::unix::fs::symlink,
            time::{SystemTime, UNIX_EPOCH},
        };

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-media-root-symlink-{}-{nonce}",
            std::process::id()
        ));
        let data = root.join("data");
        let outside = root.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        symlink(&outside, &data).unwrap();

        let store = MediaStore::new(&data);
        let destination = store
            .library_asset("3000", MediaKind::Cover, "png")
            .unwrap();
        assert!(store.prepare_asset_path(&destination).is_err());
        assert!(
            !outside.join("media").exists(),
            "recursive creation must not escape through a symlink ancestor"
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn asset_path_preparation_rejects_paths_outside_media_root() {
        let store = MediaStore::new("amethys-data");
        let outside = PathBuf::from("other/cover.png");
        assert!(store.prepare_asset_path(&outside).is_err());
    }

    #[test]
    fn media_kinds_have_stable_file_names() {
        assert_eq!(
            MediaKind::ALL.map(MediaKind::file_stem),
            ["icon", "logo", "cover", "banner"]
        );
    }
}
