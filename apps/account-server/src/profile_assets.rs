//! Persistent, normalized profile image storage.
use std::{
    io::Cursor,
    path::{Path, PathBuf},
};

use image::{ImageFormat, ImageReader, Limits};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

const MAX_PIXELS: u64 = 40_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetKind {
    Avatar,
    Banner,
}

impl AssetKind {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "avatar" => Some(Self::Avatar),
            "banner" => Some(Self::Banner),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Avatar => "avatar",
            Self::Banner => "banner",
        }
    }

    pub fn max_upload_bytes(self) -> usize {
        match self {
            Self::Avatar => 8 * 1024 * 1024,
            Self::Banner => 16 * 1024 * 1024,
        }
    }

    fn max_dimensions(self) -> (u32, u32) {
        match self {
            Self::Avatar => (1024, 1024),
            Self::Banner => (2560, 1024),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProfileAssetStore {
    root: PathBuf,
}

impl ProfileAssetStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub async fn put(
        &self,
        kind: AssetKind,
        input: Vec<u8>,
        declared_content_type: &str,
    ) -> std::io::Result<String> {
        if input.is_empty() || input.len() > kind.max_upload_bytes() {
            return Err(invalid_data("image payload size is invalid"));
        }
        let max_dimensions = kind.max_dimensions();
        let declared_content_type = declared_content_type.to_owned();
        let normalized = tokio::task::spawn_blocking(move || {
            normalize_image(input, max_dimensions, &declared_content_type)
        })
        .await
        .map_err(std::io::Error::other)??;

        tokio::fs::create_dir_all(&self.root).await?;
        reject_symlink_directory(&self.root).await?;
        let directory = self.root.join(kind.as_str());
        tokio::fs::create_dir_all(&directory).await?;
        reject_symlink_directory(&directory).await?;

        let id = Uuid::new_v4();
        let key = format!("{}/{}.png", kind.as_str(), id);
        let target = directory.join(format!("{id}.png"));
        let temporary = directory.join(format!(".{id}.tmp"));
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .await?;
        if let Err(error) = file.write_all(&normalized).await {
            drop(file);
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error);
        }
        if let Err(error) = file.sync_all().await {
            drop(file);
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error);
        }
        drop(file);
        if let Err(error) = tokio::fs::rename(&temporary, &target).await {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error);
        }
        Ok(key)
    }

    pub async fn read(&self, kind: AssetKind, key: &str) -> std::io::Result<Vec<u8>> {
        let path = self.resolve_key(kind, key)?;
        let metadata = tokio::fs::symlink_metadata(&path).await?;
        if metadata.file_type().is_symlink()
            || !metadata.is_file()
            || metadata.len() > 32 * 1024 * 1024
        {
            return Err(invalid_data("profile asset is not a regular bounded file"));
        }
        tokio::fs::read(path).await
    }

    pub async fn remove(&self, kind: AssetKind, key: &str) -> std::io::Result<()> {
        let path = self.resolve_key(kind, key)?;
        match tokio::fs::remove_file(path).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn resolve_key(&self, kind: AssetKind, key: &str) -> std::io::Result<PathBuf> {
        let (prefix, filename) = key
            .split_once('/')
            .ok_or_else(|| invalid_data("invalid asset key"))?;
        if prefix != kind.as_str() || !filename.ends_with(".png") {
            return Err(invalid_data("invalid asset key"));
        }
        let id = filename
            .strip_suffix(".png")
            .ok_or_else(|| invalid_data("invalid asset key"))?;
        let uuid = Uuid::parse_str(id).map_err(|_| invalid_data("invalid asset key"))?;
        Ok(self.root.join(prefix).join(format!("{uuid}.png")))
    }
}

async fn reject_symlink_directory(path: &Path) -> std::io::Result<()> {
    let metadata = tokio::fs::symlink_metadata(path).await?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(invalid_data(
            "profile asset directory must be a real directory",
        ));
    }
    Ok(())
}

fn normalize_image(
    input: Vec<u8>,
    max_dimensions: (u32, u32),
    declared_content_type: &str,
) -> std::io::Result<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(input))
        .with_guessed_format()
        .map_err(|_| invalid_data("invalid image format"))?;
    let format = reader
        .format()
        .ok_or_else(|| invalid_data("unknown image format"))?;
    let expected_type = match format {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        _ => return Err(invalid_data("only PNG and JPEG images are accepted")),
    };
    if declared_content_type.split(';').next().unwrap_or("").trim() != expected_type {
        return Err(invalid_data(
            "declared image MIME type does not match content",
        ));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| invalid_data("image decoding failed"))?;
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(invalid_data("image dimensions exceed limits"));
    }
    let thumbnail = image.thumbnail(max_dimensions.0, max_dimensions.1);
    let mut output = Cursor::new(Vec::new());
    thumbnail
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|_| invalid_data("image normalization failed"))?;
    Ok(output.into_inner())
}

fn invalid_data(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_fixture(width: u32, height: u32) -> Vec<u8> {
        let image = image::DynamicImage::new_rgb8(width, height);
        let mut output = Cursor::new(Vec::new());
        image
            .write_to(&mut output, ImageFormat::Png)
            .expect("encode fixture");
        output.into_inner()
    }

    #[test]
    fn normalizes_png_and_bounds_avatar_dimensions() {
        let bytes =
            normalize_image(png_fixture(1800, 1200), (1024, 1024), "image/png").expect("valid PNG");
        let decoded = image::load_from_memory(&bytes).expect("normalized PNG");
        assert_eq!(decoded.width(), 1024);
        assert!(decoded.height() <= 1024);
    }

    #[tokio::test]
    async fn stored_assets_are_unique_readable_and_removable() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-profile-assets-{}-{nonce}",
            std::process::id()
        ));
        let store = ProfileAssetStore::new(root.clone());
        let first = store
            .put(AssetKind::Avatar, png_fixture(64, 64), "image/png")
            .await
            .expect("store avatar");
        let second = store
            .put(AssetKind::Avatar, png_fixture(32, 32), "image/png")
            .await
            .expect("replace avatar with a distinct asset");
        assert_ne!(first, second);
        assert!(
            !store
                .read(AssetKind::Avatar, &first)
                .await
                .expect("read first")
                .is_empty()
        );
        assert!(store.read(AssetKind::Banner, &first).await.is_err());
        store
            .remove(AssetKind::Avatar, &first)
            .await
            .expect("remove first");
        assert!(store.read(AssetKind::Avatar, &first).await.is_err());
        assert!(
            !store
                .read(AssetKind::Avatar, &second)
                .await
                .expect("read second")
                .is_empty()
        );
        tokio::fs::remove_dir_all(root)
            .await
            .expect("remove test directory");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rejects_symlink_asset_subdirectory() {
        use std::os::unix::fs::symlink;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-profile-assets-link-{}-{nonce}",
            std::process::id()
        ));
        let outside = root.with_extension("outside");
        tokio::fs::create_dir_all(&root).await.expect("test root");
        tokio::fs::create_dir_all(&outside)
            .await
            .expect("outside directory");
        symlink(&outside, root.join("avatar")).expect("create avatar symlink");
        let store = ProfileAssetStore::new(root.clone());
        assert!(
            store
                .put(AssetKind::Avatar, png_fixture(32, 32), "image/png")
                .await
                .is_err()
        );
        let mut entries = tokio::fs::read_dir(&outside)
            .await
            .expect("outside contents");
        assert!(entries.next_entry().await.expect("read entry").is_none());
        tokio::fs::remove_dir_all(root)
            .await
            .expect("remove test root");
        tokio::fs::remove_dir_all(outside)
            .await
            .expect("remove outside directory");
    }

    #[test]
    fn rejects_mime_spoofing_svg_and_oversized_pixel_count() {
        assert!(normalize_image(b"<svg/>".to_vec(), (1024, 1024), "image/png").is_err());
        assert!(normalize_image(png_fixture(8, 8), (1024, 1024), "image/jpeg").is_err());
        assert!(normalize_image(png_fixture(1, 1), (1024, 1024), "image/svg+xml").is_err());
        assert!(normalize_image(png_fixture(12_001, 1), (1024, 1024), "image/png").is_err());
    }
}
