//! Cover art loaded from generated placeholders and user-owned local files.

use ghostengine::{
    decode_texture_with_options, ImageDecodeOptions, MipmapChain, TextureCache, TextureCacheStats,
};
use std::{collections::HashMap, io::Read, path::Path, time::Instant};

const MAX_COVER_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// Covers are rendered as small launcher tiles, but source artwork commonly
/// exceeds 512 px. Accept high-resolution covers while keeping decompression bounded.
const MAX_COVER_DIMENSION: u32 = 4096;
const MAX_COVER_DECODER_ALLOCATION: u64 = 32 * 1024 * 1024;
/// Mipmap chains are retained separately from TextureCache, so they need their
/// own aggregate budget rather than relying on the texture cache's LRU limit.
const MAX_MIPMAP_STORAGE_BYTES: usize = 256 * 1024 * 1024;
/// Total encoded image data read into one cover store during a load generation.
const MAX_TOTAL_COVER_SOURCE_BYTES: usize = 256 * 1024 * 1024;
const MAX_COVER_DIRECTORY_ENTRIES: usize = 4096;

fn decode_cover_texture(bytes: &[u8]) -> Result<ghostengine::Texture, String> {
    decode_texture_with_options(
        bytes,
        ImageDecodeOptions {
            max_image_width: Some(MAX_COVER_DIMENSION),
            max_image_height: Some(MAX_COVER_DIMENSION),
            max_decoder_allocation_bytes: Some(MAX_COVER_DECODER_ALLOCATION),
        },
    )
    .map_err(|error| format!("{error:?}"))
}

fn mipmap_chain_bytes(chain: &MipmapChain) -> Option<usize> {
    chain.levels().iter().try_fold(0usize, |total, level| {
        total.checked_add(std::mem::size_of_val(level.pixels()))
    })
}

fn projected_mipmap_bytes(current: usize, replaced: usize, incoming: usize) -> Option<usize> {
    current.saturating_sub(replaced).checked_add(incoming)
}

fn projected_source_bytes(current: usize, replaced: usize, incoming: usize) -> Option<usize> {
    current.saturating_sub(replaced).checked_add(incoming)
}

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

fn cover_source_size(path: &Path) -> Result<usize, String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if is_link_or_reparse_point(&metadata) || !metadata.is_file() {
        return Err(crate::locale::t("covers.le_fichier_image_doit_etre_un"));
    }
    let size = usize::try_from(metadata.len())
        .map_err(|_| crate::locale::t("covers.taille_de_fichier_image_non_representable"))?;
    if size > MAX_COVER_FILE_BYTES as usize {
        return Err("covers.image_trop_volumineuse_limite_32_mio".to_owned());
    }
    Ok(size)
}

/// Returns the deterministic gradient palette used by generated placeholder covers.
/// Kept in the cover subsystem so the generator does not depend on mock storefront data.
pub fn placeholder_cover_colors(title: &str) -> (&'static str, &'static str) {
    match title {
        "Cyberpunk 2077" => ("#6b1d7a", "#0a1f3d"),
        "The Witcher 3" => ("#2a3b2f", "#0f1a14"),
        "Elden Ring" => ("#4a3a14", "#14110a"),
        "Alan Wake 2" => ("#1f3a4a", "#0a0f14"),
        "Forza Horizon 5" => ("#1f5a7a", "#0c1a2a"),
        "Hades" => ("#7a1f2b", "#1d0a12"),
        "Baldur's Gate 3" => ("#5a2a1a", "#1a0f1f"),
        "Balatro" => ("#5a1f6b", "#1a0a2e"),
        "Celeste" => ("#1f4a6b", "#14122e"),
        "Stardew Valley" => ("#2f6b3a", "#10261a"),
        "Disco Elysium" => ("#6b4a1f", "#1a1410"),
        "VALORANT" => ("#9f2438", "#10080d"),
        _ => ("#7a2a3a", "#140a14"),
    }
}

fn is_regular_file(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata.is_file() && !is_link_or_reparse_point(&metadata),
        Err(_) => false,
    }
}

fn read_cover_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let _ = cover_source_size(path)?;
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    if size > MAX_COVER_FILE_BYTES {
        return Err("covers.image_trop_volumineuse_limite_32_mio".to_owned());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_COVER_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_COVER_FILE_BYTES {
        return Err("covers.image_trop_volumineuse_limite_32_mio".to_owned());
    }
    Ok(bytes)
}

/// "Baldur's Gate 3" -> "baldurs-gate-3"
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars().filter(|c| *c != '\'') {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

pub struct CoverStore {
    cache: TextureCache,
    mips: HashMap<String, MipmapChain>,
    mipmap_bytes: usize,
    source_bytes: usize,
    source_bytes_by_name: HashMap<String, usize>,
    pub decode_ms: f64,
    pub files: usize,
    pub failed: Vec<String>,
}

impl CoverStore {
    pub fn empty() -> Self {
        Self {
            cache: TextureCache::new(256 * 1024 * 1024),
            mips: HashMap::new(),
            mipmap_bytes: 0,
            source_bytes: 0,
            source_bytes_by_name: HashMap::new(),
            decode_ms: 0.0,
            files: 0,
            failed: Vec::new(),
        }
    }

    pub fn load(dir: &Path) -> Self {
        Self::load_with_library(dir, None)
    }

    /// Loads bundled placeholders and optional per-game local cover files.
    /// Local files live at media/library/<game-id>/cover.<extension>.
    pub fn load_with_library(catalogue_dir: &Path, library_dir: Option<&Path>) -> Self {
        let mut store = Self::empty();
        let start = Instant::now();
        store.load_directory(catalogue_dir, false);
        if let Some(library_dir) = library_dir {
            store.load_directory(library_dir, true);
        }
        store.decode_ms = start.elapsed().as_secs_f64() * 1000.0;
        store
    }

    fn load_directory(&mut self, dir: &Path, library_assets: bool) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.take(MAX_COVER_DIRECTORY_ENTRIES).flatten() {
            let path = entry.path();
            if library_assets {
                let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if !metadata.is_dir() || is_link_or_reparse_point(&metadata) {
                    continue;
                }
                let game_id = entry.file_name().to_string_lossy().into_owned();
                // Older versions could leave more than one extension behind.
                // Try each regular file until one actually decodes, rather than
                // letting a stale/corrupt PNG hide a valid JPEG or BMP.
                for extension in ["png", "jpg", "jpeg", "bmp"] {
                    let asset = path.join(format!("cover.{extension}"));
                    if is_regular_file(&asset) && self.load_image(&asset, game_id.clone()) {
                        break;
                    }
                }
            } else {
                let name = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or_default()
                    .to_owned();
                let _ = self.load_image(&path, name);
            }
        }
    }

    fn load_image(&mut self, path: &Path, name: String) -> bool {
        match self.load_decoded_image(path, &name) {
            Ok(()) => true,
            Err(error) => {
                self.failed.push(format!("{name}: {error}"));
                false
            }
        }
    }

    /// Validates an image before it is copied into the user's media directory.
    pub fn validate_image(&self, path: &Path) -> Result<(), String> {
        let ext = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if !matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "bmp"
        ) {
            return Err(crate::locale::t("covers.format_non_pris_en_charge_png"));
        }
        let bytes = read_cover_bytes(path)?;
        let texture = decode_cover_texture(&bytes).map_err(|error| {
            crate::locale::tf("covers.image_illisible", &[("error", &(error).to_string())])
        })?;
        MipmapChain::new(&texture).map_err(|error| {
            crate::locale::tf(
                "covers.image_invalide",
                &[("error", &(format!("{:?}", error)).to_string())],
            )
        })?;
        Ok(())
    }

    /// Loads or replaces a custom cover after it has been imported into local media.
    /// The texture and mipmap chain are refreshed immediately, without restarting the UI.
    pub fn load_library_cover(&mut self, game_id: &str, path: &Path) -> Result<(), String> {
        self.load_decoded_image(path, game_id)
    }

    /// Removes a user cover and restores the bundled/generated placeholder.
    /// Only the four known cover filenames inside this game's media directory are touched.
    pub fn reset_library_cover(
        &mut self,
        game_id: &str,
        library_dir: &Path,
    ) -> Result<bool, String> {
        if game_id.is_empty()
            || game_id.len() > 128
            || !game_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err("covers.identifiant_de_jeu_invalide".to_owned());
        }

        let game_dir = library_dir.join(game_id);
        match std::fs::symlink_metadata(&game_dir) {
            Ok(metadata) if metadata.is_dir() && !is_link_or_reparse_point(&metadata) => {}
            Ok(_) => {
                return Err(crate::locale::t("covers.le_dossier_des_jaquettes_ne_doit"));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(format!("{} : {error}", game_dir.display())),
        }

        let mut removed = false;
        for extension in ["png", "jpg", "jpeg", "bmp"] {
            let path = game_dir.join(format!("cover.{extension}"));
            match std::fs::remove_file(&path) {
                Ok(()) => removed = true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("{} : {error}", path.display())),
            }
        }

        if removed {
            if let Some(removed) = self.mips.remove(game_id) {
                self.mipmap_bytes = self
                    .mipmap_bytes
                    .saturating_sub(mipmap_chain_bytes(&removed).unwrap_or_default());
            }
            if let Some(removed_bytes) = self.source_bytes_by_name.remove(game_id) {
                self.source_bytes = self.source_bytes.saturating_sub(removed_bytes);
            }
            self.files = self.files.saturating_sub(1);
            if std::fs::read_dir(&game_dir)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(false)
            {
                let _ = std::fs::remove_dir(&game_dir);
            }
        }
        Ok(removed)
    }

    fn load_decoded_image(&mut self, path: &Path, name: &str) -> Result<(), String> {
        let ext = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "bmp") {
            return Err("covers.unsupported_image_extension".to_owned());
        }
        let previous_source_bytes = self
            .source_bytes_by_name
            .get(name)
            .copied()
            .unwrap_or_default();
        let declared_source_bytes = cover_source_size(path)?;
        let projected_declared_bytes = projected_source_bytes(
            self.source_bytes,
            previous_source_bytes,
            declared_source_bytes,
        )
        .ok_or_else(|| "covers.cover_source_storage_size_overflow".to_owned())?;
        if projected_declared_bytes > MAX_TOTAL_COVER_SOURCE_BYTES {
            return Err("covers.cover_source_budget_reached_256_mib".to_owned());
        }

        let bytes = read_cover_bytes(path)?;
        let actual_source_bytes = bytes.len();
        let projected_source_bytes = projected_source_bytes(
            self.source_bytes,
            previous_source_bytes,
            actual_source_bytes,
        )
        .ok_or_else(|| "covers.cover_source_storage_size_overflow".to_owned())?;
        if projected_source_bytes > MAX_TOTAL_COVER_SOURCE_BYTES {
            return Err("covers.cover_source_budget_reached_256_mib".to_owned());
        }
        let texture = decode_cover_texture(&bytes)?;
        let mips = MipmapChain::new(&texture).map_err(|error| format!("{error:?}"))?;
        let chain_bytes = mipmap_chain_bytes(&mips)
            .ok_or_else(|| "covers.mipmap_storage_size_overflow".to_owned())?;
        let previous_bytes = self
            .mips
            .get(name)
            .and_then(mipmap_chain_bytes)
            .unwrap_or_default();
        let projected_bytes =
            projected_mipmap_bytes(self.mipmap_bytes, previous_bytes, chain_bytes)
                .ok_or_else(|| "covers.mipmap_storage_size_overflow".to_owned())?;
        if projected_bytes > MAX_MIPMAP_STORAGE_BYTES {
            return Err("covers.cover_memory_budget_reached_256_mib".to_owned());
        }

        // The texture cache has its own 256 MiB eviction budget. Mipmap chains
        // are retained independently, and are accounted for above before insert.
        let _ = self.cache.insert(texture);
        if self.mips.insert(name.to_owned(), mips).is_none() {
            self.files += 1;
        }
        self.mipmap_bytes = projected_bytes;
        self.source_bytes = projected_source_bytes;
        self.source_bytes_by_name
            .insert(name.to_owned(), actual_source_bytes);
        Ok(())
    }

    pub fn get(&self, title: &str) -> Option<&MipmapChain> {
        self.mips.get(&slug(title))
    }

    pub fn get_for_game(
        &self,
        catalogue_game_id: &str,
        installation_id: &str,
        title: &str,
    ) -> Option<&MipmapChain> {
        self.mips
            .get(catalogue_game_id)
            .or_else(|| self.mips.get(installation_id))
            .or_else(|| self.get(title))
    }

    pub fn stats(&self) -> TextureCacheStats {
        self.cache.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        mipmap_chain_bytes, projected_mipmap_bytes, projected_source_bytes, slug, CoverStore,
        MAX_COVER_FILE_BYTES,
    };
    use std::{
        fs,
        path::Path,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn placeholder_palette_is_stable_and_has_a_fallback() {
        assert_eq!(
            super::placeholder_cover_colors("Cyberpunk 2077"),
            ("#6b1d7a", "#0a1f3d")
        );
        assert_eq!(
            super::placeholder_cover_colors("Unknown title"),
            ("#7a2a3a", "#140a14")
        );
    }

    #[test]
    fn valorant_has_a_loadable_bundled_default_cover() {
        let covers_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("covers");
        let store = CoverStore::load(&covers_dir);

        assert!(
            store
                .get_for_game("valorant", "valorant", "VALORANT")
                .is_some(),
            "the bundled Valorant cover must be available through every normal lookup key"
        );
    }

    #[test]
    fn title_slug_is_stable() {
        assert_eq!(slug("Baldur's Gate 3"), "baldurs-gate-3");
        assert_eq!(slug("Pokémon Violet"), "pok-mon-violet");
    }

    #[test]
    fn library_cover_lookup_rejects_symlinked_files() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-cover-file-type-{}-{nonce}",
            std::process::id()
        ));
        let library = root.join("library");
        let game = library.join("game-1");
        let outside = root.join("outside.png");
        fs::create_dir_all(&game).expect("game media directory is created");
        fs::write(&outside, b"outside file").expect("outside file is created");
        let regular = root.join("regular.jpg");
        fs::write(&regular, b"regular file").expect("regular file is created");

        assert!(super::is_regular_file(&regular));
        assert!(!super::is_regular_file(&game));
        assert!(!super::is_regular_file(&game.join("missing.png")));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let linked = game.join("cover.png");
            symlink(&outside, &linked).expect("cover symlink is created");
            assert!(
                !super::is_regular_file(&linked),
                "a symlink must not be followed as a local cover"
            );
        }

        let store = CoverStore::load_with_library(&root.join("catalogue"), Some(&library));
        assert!(
            store.failed.is_empty(),
            "a symlinked cover must be skipped instead of opened"
        );
        assert_eq!(store.files, 0, "no cover is loaded from the symlink");

        fs::remove_dir_all(root).expect("temporary cover files are cleaned up");
    }

    fn write_test_png(path: &Path, width: u32, height: u32) {
        let file = fs::File::create(path).expect("PNG file is created");
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("PNG header is written");
        let pixels = vec![0_u8; width as usize * height as usize * 4];
        writer
            .write_image_data(&pixels)
            .expect("PNG pixels are written");
    }

    #[test]
    fn library_cover_loader_skips_a_broken_extension_and_uses_a_valid_fallback() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-cover-fallback-{}-{nonce}",
            std::process::id()
        ));
        let library = root.join("library");
        let game = library.join("game-1");
        fs::create_dir_all(&game).expect("game media directory is created");
        fs::write(game.join("cover.png"), b"broken image").expect("stale PNG is written");
        // The decoder detects the image from its content, so this valid PNG
        // exercises the fallback path for a different supported extension.
        write_test_png(&game.join("cover.jpg"), 8, 8);

        let store = CoverStore::load_with_library(&root.join("catalogue"), Some(&library));
        assert_eq!(store.files, 1, "the valid fallback cover must be loaded");
        assert!(
            store.get_for_game("game-1", "game-1", "Unknown").is_some(),
            "a broken first extension must not hide a valid later image"
        );

        fs::remove_dir_all(root).expect("temporary cover files are cleaned up");
    }

    #[test]
    fn cover_validation_accepts_normal_high_resolution_box_art() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-cover-high-res-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("temporary directory is created");
        let path = root.join("cover.png");
        // Reproduces the user's Valorant artwork dimensions. Portrait covers
        // commonly exceed 2048 px in height while remaining reasonable to decode.
        write_test_png(&path, 1720, 2536);

        let store = CoverStore::empty();
        assert!(
            store.validate_image(&path).is_ok(),
            "1720x2536 portrait game artwork must be accepted"
        );

        fs::remove_dir_all(root).expect("temporary cover files are cleaned up");
    }

    #[test]
    fn cover_validation_rejects_dimensions_over_the_limit() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-cover-over-dimension-limit-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("temporary directory is created");
        let path = root.join("cover.png");
        write_test_png(&path, 4097, 1);

        let store = CoverStore::empty();
        assert!(
            store.validate_image(&path).is_err(),
            "artwork exceeding the 4096 px dimension limit must be rejected"
        );

        fs::remove_dir_all(root).expect("temporary directory is cleaned up");
    }

    #[test]
    fn mipmap_storage_accounting_includes_every_level() {
        let texture = ghostengine::Texture::new(2, 2, vec![ghostengine::Color::BLACK; 4])
            .expect("small texture is valid");
        let chain = ghostengine::MipmapChain::new(&texture).expect("mipmap chain is valid");
        let expected = 5 * std::mem::size_of::<ghostengine::Color>();
        assert_eq!(mipmap_chain_bytes(&chain), Some(expected));
    }

    #[test]
    fn aggregate_mipmap_budget_accounts_for_replacements() {
        assert_eq!(projected_mipmap_bytes(100, 40, 20), Some(80));
        assert_eq!(projected_mipmap_bytes(100, 0, 20), Some(120));
        assert_eq!(projected_mipmap_bytes(usize::MAX, 0, 1), None);
        assert_eq!(projected_source_bytes(100, 40, 20), Some(80));
        assert_eq!(projected_source_bytes(100, 0, 20), Some(120));
        assert_eq!(projected_source_bytes(usize::MAX, 0, 1), None);
    }

    #[test]
    fn oversized_cover_is_rejected_before_decode() {
        let root = std::env::temp_dir().join(format!(
            "amethys-cover-oversized-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("large.png");
        let file = fs::File::create(&path).unwrap();
        file.set_len(MAX_COVER_FILE_BYTES + 1).unwrap();
        drop(file);

        let store = CoverStore::empty();
        assert!(crate::locale::t(&store.validate_image(&path).unwrap_err()).contains("32 Mio"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reset_library_cover_refuses_a_non_directory_game_path() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("amethys-cover-file-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let game_path = root.join("3000");
        fs::write(&game_path, b"not a directory").unwrap();

        let mut store = CoverStore::empty();
        assert!(store.reset_library_cover("3000", &root).is_err());
        assert_eq!(fs::read(&game_path).unwrap(), b"not a directory");

        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn reset_library_cover_refuses_a_game_directory_symlink() {
        use std::os::unix::fs::symlink;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-cover-symlink-{}-{nonce}",
            std::process::id()
        ));
        let library = root.join("library");
        let outside = root.join("outside");
        fs::create_dir_all(&library).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let outside_cover = outside.join("cover.png");
        fs::write(&outside_cover, b"must survive").unwrap();
        symlink(&outside, library.join("3000")).unwrap();

        let mut store = CoverStore::empty();
        let error = store.reset_library_cover("3000", &library).unwrap_err();
        assert!(crate::locale::t(&error).contains("lien symbolique"));
        assert_eq!(fs::read(&outside_cover).unwrap(), b"must survive");

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reset_library_cover_removes_custom_file_and_cache_entry() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-cover-reset-{}-{nonce}",
            std::process::id()
        ));
        let game_dir = root.join("3000");
        fs::create_dir_all(&game_dir).unwrap();
        fs::write(game_dir.join("cover.png"), b"custom cover").unwrap();
        fs::write(game_dir.join("cover.jpg"), b"stale cover").unwrap();

        let mut store = CoverStore::empty();
        store.files = 1;
        assert!(store.reset_library_cover("3000", &root).unwrap());
        assert_eq!(store.files, 0);
        assert!(!game_dir.exists());
        assert!(!store.reset_library_cover("3000", &root).unwrap());
        assert!(store.reset_library_cover("../escape", &root).is_err());

        fs::remove_dir_all(root).unwrap();
    }
}
