//! Static master-catalogue client.
//!
//! The provider trait deliberately exposes only a base URL. Transport,
//! validation, caching and the published file format are handled here so a
//! future Amethys-hosted provider can replace GitHub Pages without changing
//! Store/Core consumers.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use url::Url;

const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
const MAX_COMPRESSED_FILE_BYTES: usize = 32 * 1024 * 1024;
const MAX_DECOMPRESSED_FILE_BYTES: usize = 128 * 1024 * 1024;
const MAX_SEARCH_RESULTS: usize = 500;
const MAX_CATALOG_SEARCH_SCAN_RESULTS: usize = 100_000;

#[derive(Debug, thiserror::Error)]
pub enum RemoteCatalogError {
    #[error("catalogue URL is invalid: {0}")]
    InvalidUrl(String),
    #[error("catalogue network request failed: {0}")]
    Network(String),
    #[error("catalogue server returned HTTP status {0}")]
    HttpStatus(u16),
    #[error("catalogue response is invalid: {0}")]
    InvalidData(String),
    #[error("catalogue cache I/O failed: {0}")]
    Cache(String),
}

pub type RemoteCatalogResult<T> = Result<T, RemoteCatalogError>;

/// Provider abstraction: consumers do not know which static host serves files.
pub trait CatalogProvider: Send + Sync {
    fn base_url(&self) -> &Url;
}

#[derive(Debug, Clone)]
pub struct StaticCatalogProvider {
    base_url: Url,
}

impl StaticCatalogProvider {
    pub fn new(base_url: &str) -> RemoteCatalogResult<Self> {
        let mut parsed = Url::parse(base_url)
            .map_err(|error| RemoteCatalogError::InvalidUrl(error.to_string()))?;
        if parsed.scheme() != "https"
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err(RemoteCatalogError::InvalidUrl(
                "provider base URL must be HTTPS and contain no credentials".into(),
            ));
        }
        if !parsed.path().ends_with('/') {
            let path = format!("{}/", parsed.path());
            parsed.set_path(&path);
        }
        Ok(Self { base_url: parsed })
    }
}

impl CatalogProvider for StaticCatalogProvider {
    fn base_url(&self) -> &Url {
        &self.base_url
    }
}

/// Initial deployment adapter. No GitHub-specific behavior exists outside this
/// default URL; the same client works with any HTTPS static file host.
pub type GitHubPagesCatalogProvider = StaticCatalogProvider;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CatalogManifest {
    pub manifest_schema_version: u32,
    pub catalog_schema_version: u32,
    pub catalog_version: String,
    pub generated_at: String,
    pub source: String,
    pub platform: String,
    pub game_count: u64,
    pub store_identity_count: u64,
    #[serde(default)]
    pub store_product_count: Option<u64>,
    #[serde(default)]
    pub source_identity_count: u64,
    #[serde(default)]
    pub price_count: u64,
    #[serde(default)]
    pub fresh_price_count: u64,
    #[serde(default)]
    pub price_freshness_window_seconds: Option<u64>,
    #[serde(default)]
    pub latest_price_checked_at: Option<String>,
    #[serde(default)]
    pub regional_prices_index: Option<CatalogPriceIndexDescriptor>,
    pub search_index: CatalogFileDescriptor,
    pub shards: CatalogShardSet,
    pub metadata: CatalogMetadataSet,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CatalogFileDescriptor {
    pub file: String,
    pub compressed_size: Option<u64>,
    pub compressed_sha256: Option<String>,
    pub sha256: Option<String>,
    pub size: Option<u64>,
    pub format: Option<String>,
}

/// Optional immutable sidecar carrying verified regional prices for search results.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CatalogPriceIndexDescriptor {
    #[serde(flatten)]
    pub file: CatalogFileDescriptor,
    pub records: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CatalogShardSet {
    pub scheme: String,
    pub bucket_size: u64,
    pub path_template: String,
    pub game_count: u64,
    pub files: Vec<CatalogShardDescriptor>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CatalogShardDescriptor {
    pub file: String,
    pub bucket: u64,
    pub game_count: u64,
    pub compressed_size: u64,
    pub compressed_sha256: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CatalogMetadataSet {
    pub genres: CatalogFileDescriptor,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CatalogSearchEntry {
    pub amethys_id: u64,
    pub name: String,
    pub slug: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    /// Optional artwork URL carried by newer public search indexes.
    #[serde(default)]
    pub cover_url: Option<String>,
    /// Verified, source-attributed offers currently attached to this game.
    #[serde(default)]
    pub promotions: Vec<CatalogPromotion>,
    /// Fresh, source-attributed regional price snapshots merged from the optional sidecar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prices: Vec<CatalogPrice>,
    /// Official store identities used to validate the regional price sidecar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stores: Vec<CatalogStoreIdentity>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CatalogPromotion {
    pub promotion_id: String,
    pub store: String,
    pub external_id: String,
    pub current_price_minor: u64,
    pub regular_price_minor: u64,
    pub currency: String,
    pub valid_from: String,
    pub valid_until: String,
    pub checked_at: String,
    pub source_url: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CatalogSourceIdentity {
    pub source: String,
    pub external_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CatalogStoreIdentity {
    pub store: String,
    pub external_id: Option<String>,
    pub name: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CatalogGameDetail {
    pub amethys_id: u64,
    /// Optional ingestion-source identity; never the canonical Amethys ID.
    #[serde(default)]
    pub igdb_id: Option<u64>,
    pub name: String,
    /// Optional developer and publisher metadata supplied by the catalogue pipeline.
    #[serde(default)]
    pub developer: Option<String>,
    #[serde(default)]
    pub publisher: Option<String>,
    pub slug: Option<String>,
    pub summary: Option<String>,
    pub release_date: Option<String>,
    pub cover_url: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub source_ids: Vec<CatalogSourceIdentity>,
    #[serde(default)]
    pub stores: Vec<CatalogStoreIdentity>,
    #[serde(default)]
    pub promotions: Vec<CatalogPromotion>,
    #[serde(default)]
    pub prices: Vec<CatalogPrice>,
}

impl CatalogGameDetail {
    /// Returns true only when at least one supported storefront identity has
    /// a non-empty external product ID and an HTTPS product URL on that
    /// storefront's official domain. Source IDs and display names never count.
    pub fn has_valid_storefront_identity(&self) -> bool {
        self.stores.iter().any(|identity| {
            let Some(external_id) = identity.external_id.as_deref() else {
                return false;
            };
            let Some(url) = identity.url.as_deref() else {
                return false;
            };
            !external_id.trim().is_empty() && is_valid_storefront_url(url, &identity.store)
        })
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CatalogPrice {
    pub price_id: String,
    pub store: String,
    pub external_id: String,
    pub region_country: String,
    pub currency: String,
    pub current_price_minor: u64,
    pub regular_price_minor: Option<u64>,
    pub minor_unit_exponent: u8,
    pub checked_at: String,
    pub source: String,
    pub source_url: String,
}

/// Normalizes punctuation and casing so minor title-format differences do not
/// prevent a local game from contributing to the player's taste profile.
fn normalize_game_title(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len());
    for character in value.chars().flat_map(char::to_lowercase) {
        match character {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => normalized.push('a'),
            'ç' | 'ć' | 'č' | 'ĉ' => normalized.push('c'),
            'ď' | 'đ' => normalized.push('d'),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => normalized.push('e'),
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => normalized.push('g'),
            'ĥ' => normalized.push('h'),
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'į' => normalized.push('i'),
            'ĵ' => normalized.push('j'),
            'ķ' => normalized.push('k'),
            'ĺ' | 'ļ' | 'ľ' | 'ł' => normalized.push('l'),
            'ñ' | 'ń' | 'ň' | 'ņ' => normalized.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => normalized.push('o'),
            'ŕ' | 'ř' | 'ŗ' => normalized.push('r'),
            'ś' | 'š' | 'ş' | 'ŝ' => normalized.push('s'),
            'ť' | 'ţ' | 'ŧ' => normalized.push('t'),
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ů' | 'ű' | 'ų' => normalized.push('u'),
            'ŵ' => normalized.push('w'),
            'ý' | 'ÿ' | 'ŷ' => normalized.push('y'),
            'ź' | 'ż' | 'ž' => normalized.push('z'),
            'æ' => normalized.push_str("ae"),
            'œ' => normalized.push_str("oe"),
            'ß' => normalized.push_str("ss"),
            '\u{0300}'..='\u{036f}' => {}
            character if character.is_alphanumeric() => normalized.push(character),
            _ => {}
        }
    }
    normalized
}

/// Accepts one insertion, deletion, substitution, or adjacent transposition.
fn within_one_edit(left: &str, right: &str) -> bool {
    let left = left.chars().collect::<Vec<_>>();
    let right = right.chars().collect::<Vec<_>>();
    if left.len().abs_diff(right.len()) > 1 {
        return false;
    }

    if left.len() == right.len() {
        let mismatches = left
            .iter()
            .zip(&right)
            .enumerate()
            .filter_map(|(index, (left, right))| (left != right).then_some(index))
            .collect::<Vec<_>>();
        return match mismatches.as_slice() {
            [] | [_] => true,
            [first, second] => {
                *second == *first + 1
                    && left[*first] == right[*second]
                    && left[*second] == right[*first]
            }
            _ => false,
        };
    }

    let (shorter, longer) = if left.len() < right.len() {
        (&left, &right)
    } else {
        (&right, &left)
    };
    let mut short_index = 0;
    let mut long_index = 0;
    let mut skipped = false;
    while short_index < shorter.len() && long_index < longer.len() {
        if shorter[short_index] == longer[long_index] {
            short_index += 1;
            long_index += 1;
        } else if skipped {
            return false;
        } else {
            skipped = true;
            long_index += 1;
        }
    }
    true
}

/// Expands well-known, unambiguous franchise abbreviations into canonical title terms.
fn expand_search_query_tokens(tokens: Vec<String>) -> Vec<String> {
    if tokens.len() >= 2 && tokens[0] == "gta" && matches!(tokens[1].as_str(), "v" | "5") {
        let mut expanded = vec![
            "grand".to_owned(),
            "theft".to_owned(),
            "auto".to_owned(),
            "v".to_owned(),
        ];
        expanded.extend(tokens.into_iter().skip(2));
        expanded
    } else {
        tokens
    }
}

/// Matches short query tokens as whole words to avoid accidental substring hits.
fn search_token_matches(query_token: &str, value: &str, normalized_value: &str) -> bool {
    if query_token.chars().count() <= 3 {
        value
            .split(|character: char| !character.is_alphanumeric())
            .any(|candidate| normalize_game_title(candidate).starts_with(query_token))
    } else {
        normalized_value.contains(query_token)
    }
}

/// Matches a misspelled whole word without making short or numeric queries fuzzy.
fn fuzzy_token_matches(query_token: &str, value: &str) -> bool {
    let query_length = query_token.chars().count();
    if !(5..=32).contains(&query_length) {
        return false;
    }
    value
        .split(|character: char| !character.is_alphanumeric())
        .any(|candidate| {
            let candidate = normalize_game_title(candidate);
            let candidate_length = candidate.chars().count();
            (5..=32).contains(&candidate_length) && within_one_edit(query_token, &candidate)
        })
}

/// Recognizes the conservative title variants that commonly occur between a
/// local launcher and the master catalogue. We only accept exact token sets or
/// a prefix/suffix extension when the shorter title contains a numeric
/// installment marker (for example "The Witcher 3" vs "The Witcher 3: Wild
/// Hunt"). This deliberately avoids treating broad franchise names such as
/// "Star Wars" or "Call of Duty" as proof that a particular game is owned.
fn is_owned_title_variant(catalogue_title: &str, owned_title: &str) -> bool {
    let catalogue_normalized = normalize_game_title(catalogue_title);
    let owned_normalized = normalize_game_title(owned_title);
    if catalogue_normalized.is_empty() || owned_normalized.is_empty() {
        return false;
    }
    if catalogue_normalized == owned_normalized {
        return true;
    }

    // GTA V is commonly reported by launchers as either "GTA V"/"GTA 5"
    // or the full "Grand Theft Auto V" title. Keep this explicit and exact:
    // broad aliases such as "GTA" must never mark every franchise entry owned.
    let gta_identity = |title: &str| match title {
        "gtav" | "gta5" | "grandtheftautov" | "grandtheftauto5" => Some("gta5"),
        _ => None,
    };
    if let (Some(catalogue), Some(owned)) = (
        gta_identity(&catalogue_normalized),
        gta_identity(&owned_normalized),
    ) {
        return catalogue == owned;
    }

    let tokens = |value: &str| {
        value
            .split(|character: char| !character.is_alphanumeric())
            .filter(|token| !token.is_empty())
            .map(str::to_lowercase)
            .collect::<std::collections::HashSet<_>>()
    };
    let catalogue_tokens = tokens(catalogue_title);
    let owned_tokens = tokens(owned_title);
    let (shorter, longer) = if catalogue_tokens.len() <= owned_tokens.len() {
        (&catalogue_tokens, &owned_tokens)
    } else {
        (&owned_tokens, &catalogue_tokens)
    };
    let has_installment_number = shorter
        .iter()
        .any(|token| token.chars().all(|character| character.is_ascii_digit()));
    has_installment_number && shorter.len() >= 2 && shorter.is_subset(longer)
}

#[derive(Clone)]
pub struct RemoteCatalogClient<P> {
    provider: P,
    http: reqwest::Client,
    cache_dir: PathBuf,
}

impl<P: CatalogProvider> RemoteCatalogClient<P> {
    pub fn new(provider: P, cache_dir: impl Into<PathBuf>) -> RemoteCatalogResult<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(45))
            // A redirect is accepted only when it stays on the original HTTPS
            // origin. Reject unsafe targets before reqwest sends another request.
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let Some(original) = attempt.previous().first() else {
                    return attempt.stop();
                };
                if attempt.previous().len() >= 10 || !is_same_https_origin(original, attempt.url())
                {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }))
            .user_agent(concat!("Amethys-Launcher/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| RemoteCatalogError::Network(error.to_string()))?;
        Ok(Self {
            provider,
            http,
            cache_dir: cache_dir.into(),
        })
    }

    pub fn provider(&self) -> &P {
        &self.provider
    }

    pub async fn fetch_manifest(&self) -> RemoteCatalogResult<CatalogManifest> {
        let url = self
            .provider
            .base_url()
            .join("manifest.json")
            .map_err(|error| RemoteCatalogError::InvalidUrl(error.to_string()))?;
        let bytes = self.fetch_bytes(&url, MAX_MANIFEST_BYTES, None).await?;
        let manifest: CatalogManifest = serde_json::from_slice(&bytes)
            .map_err(|error| RemoteCatalogError::InvalidData(format!("manifest JSON: {error}")))?;
        validate_manifest(&manifest)?;
        // Do not advance the offline manifest until its matching search index
        // has also been downloaded, verified and committed by synchronize_index.
        Ok(manifest)
    }

    /// Loads the last validated manifest when the catalogue host is unavailable.
    pub fn load_cached_manifest(&self) -> RemoteCatalogResult<CatalogManifest> {
        load_manifest_file(&self.cache_dir.join("manifest.json"), "cached manifest")
    }

    /// Loads the previous verified generation retained before the active
    /// manifest was atomically advanced. This lets detail pages recover when
    /// the new generation's index synced successfully but one of its shards
    /// later fails an integrity check.
    pub fn load_previous_cached_manifest(&self) -> RemoteCatalogResult<CatalogManifest> {
        load_manifest_file(
            &self.cache_dir.join("manifest.previous.json"),
            "previous cached manifest",
        )
    }

    /// Downloads and verifies the compact index, then persists its decoded JSON
    /// representation for fast offline search. Returns the parsed index.
    pub async fn synchronize_index(
        &self,
        manifest: &CatalogManifest,
    ) -> RemoteCatalogResult<Vec<CatalogSearchEntry>> {
        validate_manifest(manifest)?;
        let descriptor = &manifest.search_index;
        let url = self.file_url(&descriptor.file)?;
        let compressed = self
            .fetch_bytes(
                &url,
                MAX_COMPRESSED_FILE_BYTES,
                descriptor.compressed_sha256.as_deref(),
            )
            .await
            .map_err(|error| {
                with_catalog_file_context(error, &manifest.catalog_version, &descriptor.file)
            })?;
        verify_size(descriptor.compressed_size, compressed.len()).map_err(|error| {
            with_catalog_file_context(error, &manifest.catalog_version, &descriptor.file)
        })?;
        let decoded = decompress_bounded(&compressed).map_err(|error| {
            with_catalog_file_context(error, &manifest.catalog_version, &descriptor.file)
        })?;
        verify_uncompressed_descriptor(descriptor, &decoded).map_err(|error| {
            with_catalog_file_context(error, &manifest.catalog_version, &descriptor.file)
        })?;
        let mut entries = parse_search_index_rows(&decoded, search_index_expected_count(manifest))
            .map_err(|error| {
                with_catalog_file_context(error, &manifest.catalog_version, &descriptor.file)
            })?;
        if let Some(price_index) = manifest.regional_prices_index.as_ref() {
            let price_descriptor = &price_index.file;
            let price_url = self.file_url(&price_descriptor.file)?;
            let compressed_prices = self
                .fetch_bytes(
                    &price_url,
                    MAX_COMPRESSED_FILE_BYTES,
                    price_descriptor.compressed_sha256.as_deref(),
                )
                .await
                .map_err(|error| {
                    with_catalog_file_context(
                        error,
                        &manifest.catalog_version,
                        &price_descriptor.file,
                    )
                })?;
            verify_size(price_descriptor.compressed_size, compressed_prices.len()).map_err(
                |error| {
                    with_catalog_file_context(
                        error,
                        &manifest.catalog_version,
                        &price_descriptor.file,
                    )
                },
            )?;
            let decoded_prices = decompress_bounded(&compressed_prices).map_err(|error| {
                with_catalog_file_context(error, &manifest.catalog_version, &price_descriptor.file)
            })?;
            verify_uncompressed_descriptor(price_descriptor, &decoded_prices).map_err(|error| {
                with_catalog_file_context(error, &manifest.catalog_version, &price_descriptor.file)
            })?;
            let price_rows = parse_regional_price_index_rows(&decoded_prices, price_index.records)
                .map_err(|error| {
                    with_catalog_file_context(
                        error,
                        &manifest.catalog_version,
                        &price_descriptor.file,
                    )
                })?;
            merge_regional_price_rows(&mut entries, price_rows)?;
            validate_cached_search_entries(&entries)?;
        }
        let json = serde_json::to_vec(&entries)
            .map_err(|error| RemoteCatalogError::InvalidData(error.to_string()))?;
        let manifest_json = serde_json::to_vec(manifest)
            .map_err(|error| RemoteCatalogError::InvalidData(error.to_string()))?;
        // Each manifest gets an immutable index path. Writing a new generation
        // cannot overwrite the index referenced by the currently active
        // manifest, so an interrupted sync always leaves a usable offline pair.
        let cache_path = cached_index_path(&self.cache_dir, manifest)?;
        atomic_write(&cache_path, &json)?;

        // Preserve the currently active verified manifest before replacing
        // it. The index may be fully valid while an individual detail shard in
        // the new generation is unavailable or fails its checksum later.
        preserve_previous_manifest(&self.cache_dir, manifest)?;

        // Publish the manifest last: it is the single atomic pointer to the
        // fully written and validated index generation.
        atomic_write(&self.cache_dir.join("manifest.json"), &manifest_json)?;

        // Keep old generations briefly for recovery and avoid unbounded cache
        // growth when the public catalogue is updated frequently.
        prune_cached_index_generations(
            &self.cache_dir,
            &cache_path,
            std::time::Duration::from_secs(30 * 24 * 60 * 60),
        );
        // Persist the validated source rows unchanged. Freshness is a view
        // concern, so recompute it on every sync and every offline cache read.
        let mut visible_entries = entries;
        let now_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        filter_current_search_offers(&mut visible_entries, now_seconds);
        Ok(visible_entries)
    }

    /// Loads the offline search index if a previous verified sync exists.
    pub fn load_cached_index(&self) -> RemoteCatalogResult<Vec<CatalogSearchEntry>> {
        let manifest_path = self.cache_dir.join("manifest.json");
        let manifest = if manifest_path.exists() {
            let manifest_bytes =
                read_bounded_cache(&manifest_path, MAX_MANIFEST_BYTES, "cached manifest")?;
            let manifest: CatalogManifest =
                serde_json::from_slice(&manifest_bytes).map_err(|error| {
                    RemoteCatalogError::InvalidData(format!("cached manifest JSON: {error}"))
                })?;
            validate_manifest(&manifest)?;
            Some(manifest)
        } else {
            None
        };

        // New cache generations are immutable and selected by the active
        // manifest. Only schema-v1/v2 manifests without uncompressed integrity
        // metadata may use the pre-generation flat cache. A newer manifest must
        // never be paired with an unrelated stale legacy index just because the
        // generation directory is missing or was only partially written.
        let legacy_path = self.cache_dir.join("index").join("games-index.json");
        if manifest.is_none() && !legacy_path.is_file() {
            return Err(RemoteCatalogError::InvalidData(
                "catalogue cache is not initialized; synchronize the catalogue before searching"
                    .into(),
            ));
        }
        let path = if let Some(manifest) = manifest.as_ref() {
            let versioned_path = cached_index_path(&self.cache_dir, manifest)?;
            if versioned_path.is_file() {
                versioned_path
            } else if manifest.manifest_schema_version <= 2
                && manifest.search_index.size.is_none()
                && manifest.search_index.sha256.is_none()
                && legacy_path.is_file()
            {
                legacy_path
            } else {
                return Err(RemoteCatalogError::InvalidData(
                    "cached search index generation referenced by the manifest is missing".into(),
                ));
            }
        } else {
            legacy_path
        };
        let bytes = read_bounded_cache(&path, MAX_DECOMPRESSED_FILE_BYTES, "cached search index")?;
        if let Some(manifest) = manifest.as_ref() {
            verify_uncompressed_descriptor(&manifest.search_index, &bytes)?;
        }
        let entries: Vec<CatalogSearchEntry> = serde_json::from_slice(&bytes).map_err(|error| {
            RemoteCatalogError::InvalidData(format!("cached index JSON: {error}"))
        })?;
        validate_cached_search_entries(&entries)?;

        if let Some(manifest) = manifest {
            if entries.len() as u64 != search_index_expected_count(&manifest) {
                return Err(RemoteCatalogError::InvalidData(format!(
                    "cached search index contains {} games but cached manifest declares {}",
                    entries.len(),
                    search_index_expected_count(&manifest)
                )));
            }
        }
        let mut visible_entries = entries;
        let now_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        filter_current_search_offers(&mut visible_entries, now_seconds);
        Ok(visible_entries)
    }

    pub fn search_cached(
        &self,
        entries: &[CatalogSearchEntry],
        query: &str,
        limit: usize,
    ) -> RemoteCatalogResult<Vec<CatalogSearchEntry>> {
        self.search_cached_with_limit(entries, query, limit, MAX_SEARCH_RESULTS)
    }

    fn search_cached_with_limit(
        &self,
        entries: &[CatalogSearchEntry],
        query: &str,
        limit: usize,
        maximum_limit: usize,
    ) -> RemoteCatalogResult<Vec<CatalogSearchEntry>> {
        if query.len() > 256 || limit == 0 || limit > maximum_limit {
            return Err(RemoteCatalogError::InvalidData(
                "search query or result limit is outside allowed bounds".into(),
            ));
        }
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            let mut results = entries.to_vec();
            // Do not let stable internal IDs dictate the first page of the Store.
            results.sort_by_cached_key(|entry| entry.name.to_lowercase());
            results.truncate(limit);
            let now_seconds = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            filter_current_search_offers(&mut results, now_seconds);
            return Ok(results);
        }

        let normalized_needle = normalize_game_title(&needle);
        let query_tokens = expand_search_query_tokens(
            needle
                .split_whitespace()
                .map(normalize_game_title)
                .filter(|token| !token.is_empty())
                .collect::<Vec<_>>(),
        );
        let mut ranked = entries
            .iter()
            .filter_map(|entry| {
                let name = entry.name.to_lowercase();
                let normalized_name = normalize_game_title(&entry.name);
                let slug = entry.slug.as_deref().unwrap_or_default().to_lowercase();
                let normalized_slug = normalize_game_title(&slug);
                let normalized_genres = entry
                    .genres
                    .iter()
                    .map(|genre| normalize_game_title(genre))
                    .collect::<Vec<_>>();
                let short_single_token =
                    query_tokens.len() == 1 && query_tokens[0].chars().count() <= 3;
                let genre_match = entry.genres.iter().any(|genre| {
                    if short_single_token {
                        search_token_matches(&query_tokens[0], genre, &normalize_game_title(genre))
                    } else {
                        genre.to_lowercase().contains(&needle)
                            || (!normalized_needle.is_empty()
                                && normalize_game_title(genre).contains(&normalized_needle))
                    }
                });
                let title_contains_query = if short_single_token {
                    search_token_matches(&query_tokens[0], &entry.name, &normalized_name)
                } else {
                    name.contains(&needle)
                        || (!normalized_needle.is_empty()
                            && normalized_name.contains(&normalized_needle))
                };
                let slug_contains_query = if short_single_token {
                    search_token_matches(&query_tokens[0], &slug, &normalized_slug)
                } else {
                    slug.contains(&needle)
                        || (!normalized_needle.is_empty()
                            && normalized_slug.contains(&normalized_needle))
                };
                // A multi-word search should not depend on the exact order or
                // punctuation used in the title. Every meaningful term must
                // still match somewhere in the game's canonical metadata.
                let all_terms_match = !query_tokens.is_empty()
                    && query_tokens.iter().all(|token| {
                        search_token_matches(token, &entry.name, &normalized_name)
                            || search_token_matches(token, &slug, &normalized_slug)
                            || entry.genres.iter().zip(&normalized_genres).any(
                                |(raw, normalized)| search_token_matches(token, raw, normalized),
                            )
                    });
                let fuzzy_terms_match = !query_tokens.is_empty()
                    && query_tokens.iter().all(|token| {
                        search_token_matches(token, &entry.name, &normalized_name)
                            || search_token_matches(token, &slug, &normalized_slug)
                            || entry.genres.iter().zip(&normalized_genres).any(
                                |(raw, normalized)| search_token_matches(token, raw, normalized),
                            )
                            || fuzzy_token_matches(token, &entry.name)
                            || fuzzy_token_matches(token, &slug)
                            || entry
                                .genres
                                .iter()
                                .any(|genre| fuzzy_token_matches(token, genre))
                    });

                let rank = if name == needle || normalized_name == normalized_needle {
                    0
                } else if name.starts_with(&needle)
                    || (!normalized_needle.is_empty()
                        && normalized_name.starts_with(&normalized_needle))
                {
                    1
                } else if title_contains_query {
                    2
                } else if slug_contains_query {
                    3
                } else if genre_match {
                    4
                } else if all_terms_match {
                    5
                } else if fuzzy_terms_match {
                    6
                } else {
                    return None;
                };

                // When a query is split across words, prefer a complete match
                // in the canonical title over the same match in a slug or genre.
                // This keeps "33 expedition" ordered by the actual game title,
                // not alphabetically by an unrelated display name.
                let term_match_quality = if !query_tokens.is_empty()
                    && query_tokens
                        .iter()
                        .all(|token| search_token_matches(token, &entry.name, &normalized_name))
                {
                    0
                } else if !query_tokens.is_empty()
                    && query_tokens
                        .iter()
                        .all(|token| search_token_matches(token, &slug, &normalized_slug))
                {
                    1
                } else if !query_tokens.is_empty()
                    && query_tokens.iter().all(|token| {
                        entry
                            .genres
                            .iter()
                            .zip(&normalized_genres)
                            .any(|(raw, normalized)| search_token_matches(token, raw, normalized))
                    })
                {
                    2
                } else if fuzzy_terms_match {
                    4
                } else {
                    3
                };
                Some((rank, term_match_quality, name, entry.amethys_id, entry))
            })
            .collect::<Vec<_>>();
        ranked.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then_with(|| left.1.cmp(&right.1))
                .then_with(|| left.2.cmp(&right.2))
                .then_with(|| left.3.cmp(&right.3))
        });
        let mut results = ranked
            .into_iter()
            .take(limit)
            .map(|(_, _, _, _, entry)| entry.clone())
            .collect::<Vec<_>>();
        let now_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        filter_current_search_offers(&mut results, now_seconds);
        Ok(results)
    }

    /// Applies Store filters to the complete ranked result set before limiting it.
    ///
    /// The visible result limit remains small for IPC/UI responsiveness, but
    /// filters must not run against an already truncated first page.
    pub fn search_cached_filtered(
        &self,
        entries: &[CatalogSearchEntry],
        query: &str,
        genre: Option<&str>,
        sort_by_name: bool,
        limit: usize,
    ) -> RemoteCatalogResult<Vec<CatalogSearchEntry>> {
        if limit == 0 || limit > MAX_SEARCH_RESULTS {
            return Err(RemoteCatalogError::InvalidData(
                "search result limit is outside allowed bounds".into(),
            ));
        }
        let mut results = self.search_cached_with_limit(
            entries,
            query,
            MAX_CATALOG_SEARCH_SCAN_RESULTS,
            MAX_CATALOG_SEARCH_SCAN_RESULTS,
        )?;
        if let Some(genre) = genre {
            let genre = genre.trim();
            if genre.is_empty() || genre.len() > 128 {
                return Err(RemoteCatalogError::InvalidData(
                    "genre filter is outside allowed bounds".into(),
                ));
            }
            results.retain(|entry| {
                entry
                    .genres
                    .iter()
                    .any(|candidate| candidate.trim().eq_ignore_ascii_case(genre))
            });
        }
        if sort_by_name {
            // Cache each normalized key once: a large filtered catalogue can
            // contain tens of thousands of matches before the result limit.
            results.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.amethys_id));
        }
        results.truncate(limit);
        Ok(results)
    }

    /// Returns only promotions whose validity window is active and whose source
    /// verification is no older than 48 hours.
    pub fn search_promotions_cached(
        &self,
        entries: &[CatalogSearchEntry],
        limit: usize,
    ) -> RemoteCatalogResult<Vec<CatalogSearchEntry>> {
        // Take one clock snapshot so the active-window and freshness
        // boundaries cannot disagree if the wall clock ticks between reads.
        let now_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.search_promotions_cached_at(entries, limit, now_seconds)
    }

    fn search_promotions_cached_at(
        &self,
        entries: &[CatalogSearchEntry],
        limit: usize,
        now_seconds: u64,
    ) -> RemoteCatalogResult<Vec<CatalogSearchEntry>> {
        if limit == 0 || limit > MAX_SEARCH_RESULTS {
            return Err(RemoteCatalogError::InvalidData(
                "promotion result limit is outside allowed bounds".into(),
            ));
        }
        let now = utc_timestamp_at(now_seconds);
        let fresh_after = utc_timestamp_at(now_seconds.saturating_sub(48 * 60 * 60));
        let mut results = entries
            .iter()
            .filter_map(|entry| {
                let mut active = entry
                    .promotions
                    .iter()
                    .filter(|promotion| promotion_is_current(promotion, &now, &fresh_after))
                    .cloned()
                    .collect::<Vec<_>>();
                if active.is_empty() {
                    return None;
                }
                active.sort_by_cached_key(|promotion| {
                    (
                        std::cmp::Reverse(promotion_discount_basis_points(promotion)),
                        promotion.valid_until.clone(),
                        promotion.store.clone(),
                    )
                });
                let mut result = entry.clone();
                result.promotions = active;
                Some(result)
            })
            .collect::<Vec<_>>();
        results.sort_by_cached_key(|entry| {
            (
                std::cmp::Reverse(promotion_discount_basis_points(&entry.promotions[0])),
                entry.promotions[0].valid_until.clone(),
                entry.name.to_lowercase(),
                entry.amethys_id,
            )
        });
        results.truncate(limit);
        Ok(results)
    }

    /// Recommends games against the genres and ownership already known locally.
    /// The full cached index is ranked before truncation, so recommendations are
    /// not biased toward the first Amethys IDs in the catalogue.
    pub fn recommend_cached(
        &self,
        entries: &[CatalogSearchEntry],
        owned_genres: &[String],
        owned_ids: &[u64],
        owned_names: &[String],
        limit: usize,
    ) -> RemoteCatalogResult<Vec<CatalogSearchEntry>> {
        Ok(self
            .recommend_cached_with_reasons(entries, owned_genres, owned_ids, owned_names, limit)?
            .into_iter()
            .map(|(entry, _)| entry)
            .collect())
    }

    /// Returns personalized results together with the genres that contributed
    /// to each result's score. Reasons are derived from the same canonical
    /// genre weights used for ranking, so the UI never invents an explanation.
    pub fn recommend_cached_with_reasons(
        &self,
        entries: &[CatalogSearchEntry],
        owned_genres: &[String],
        owned_ids: &[u64],
        owned_names: &[String],
        limit: usize,
    ) -> RemoteCatalogResult<Vec<(CatalogSearchEntry, Vec<String>)>> {
        if limit == 0
            || limit > MAX_SEARCH_RESULTS
            || owned_genres.len() > 512
            || owned_ids.len() > 10_000
            || owned_names.len() > 10_000
            || owned_genres
                .iter()
                .any(|value| value.trim().is_empty() || value.len() > 128)
            || owned_names
                .iter()
                .any(|value| value.trim().is_empty() || value.len() > 512)
        {
            return Err(RemoteCatalogError::InvalidData(
                "recommendation profile or result limit is outside allowed bounds".into(),
            ));
        }

        let mut genre_weights = std::collections::HashMap::<String, usize>::new();
        for genre in owned_genres {
            let key = normalize_game_title(genre);
            if !key.is_empty() {
                *genre_weights.entry(key).or_default() += 1;
            }
        }
        let owned_ids = owned_ids
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        let owned_names = owned_names
            .iter()
            .map(|name| name.trim())
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>();

        let is_owned = |entry: &CatalogSearchEntry| {
            owned_ids.contains(&entry.amethys_id)
                || owned_names
                    .iter()
                    .any(|name| is_owned_title_variant(&entry.name, name))
        };

        // A locally installed game may not have been linked to an Amethys ID yet.
        // Conservative title-variant matching lets the catalogue supply its
        // genres without excluding unrelated games from the same franchise.
        // Local metadata can describe the same installation, so merge the two
        // sources by maximum per-genre count instead of counting it twice.
        let mut catalogue_genre_weights = std::collections::HashMap::<String, usize>::new();
        for entry in entries.iter().filter(|entry| is_owned(entry)) {
            let mut seen_genres = std::collections::HashSet::new();
            for genre in &entry.genres {
                let key = normalize_game_title(genre);
                if !key.is_empty() && seen_genres.insert(key.clone()) {
                    *catalogue_genre_weights.entry(key).or_default() += 1;
                }
            }
        }
        for (genre, catalogue_count) in catalogue_genre_weights {
            let weight = genre_weights.entry(genre).or_default();
            *weight = (*weight).max(catalogue_count);
        }

        let mut ranked = entries
            .iter()
            .filter(|entry| !is_owned(entry))
            .map(|entry| {
                let mut seen = std::collections::HashSet::new();
                let matched_genres = entry
                    .genres
                    .iter()
                    .map(|genre| genre.trim())
                    .filter(|genre| {
                        let key = normalize_game_title(genre);
                        !key.is_empty()
                            && seen.insert(key.clone())
                            && genre_weights.get(&key).copied().unwrap_or(0) > 0
                    })
                    .map(|genre| (*genre).to_owned())
                    .collect::<Vec<_>>();
                let score = matched_genres
                    .iter()
                    .map(|genre| {
                        genre_weights
                            .get(&normalize_game_title(genre))
                            .copied()
                            .unwrap_or(0)
                    })
                    .sum::<usize>();
                (score, matched_genres, entry)
            })
            .collect::<Vec<_>>();
        // Keep the ranking deterministic when multiple games share the same
        // genre score. A zero-score catalogue must not look personalized.
        // A zero-score catalogue is discovery content, not a personalized
        // recommendation. Do not present arbitrary alphabetical results as
        // recommendations when none of the player's genres match.
        ranked.retain(|(score, _, _)| *score > 0);
        ranked.sort_by_cached_key(|(score, _, entry)| {
            (
                std::cmp::Reverse(*score),
                entry.name.to_lowercase(),
                entry.amethys_id,
            )
        });
        let mut results = ranked
            .into_iter()
            .take(limit)
            .map(|(_, reasons, entry)| (entry.clone(), reasons))
            .collect::<Vec<_>>();
        let now_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        for (entry, _) in &mut results {
            filter_current_search_offers(std::slice::from_mut(entry), now_seconds);
        }
        Ok(results)
    }

    /// Downloads and caches a catalogue cover from the current IGDB image host.
    /// Only HTTPS images.igdb.com URLs and bounded JPEG/PNG payloads are accepted.
    pub async fn cache_cover(
        &self,
        amethys_id: u64,
        cover_url: &str,
    ) -> RemoteCatalogResult<Option<PathBuf>> {
        const MAX_COVER_BYTES: usize = 8 * 1024 * 1024;
        if amethys_id == 0 {
            return Err(RemoteCatalogError::InvalidData(
                "Amethys ID cannot be zero".into(),
            ));
        }
        let url = Url::parse(cover_url)
            .map_err(|error| RemoteCatalogError::InvalidUrl(error.to_string()))?;
        if !is_valid_cover_url(cover_url) {
            return Err(RemoteCatalogError::InvalidUrl(
                "cover URL must use the trusted HTTPS IGDB image origin".into(),
            ));
        }

        let directory = self.cache_dir.join("covers");
        let cache_stem = cover_cache_stem(amethys_id, cover_url);
        for extension in ["jpg", "png"] {
            let path = directory.join(format!("{cache_stem}.{extension}"));
            if path.is_file() && load_cached_cover(&path, MAX_COVER_BYTES)?.is_some() {
                return Ok(Some(path));
            }
        }

        let response = self
            .http
            .get(url.clone())
            .send()
            .await
            .map_err(|error| RemoteCatalogError::Network(error.to_string()))?;
        if response.status().is_redirection() {
            return Err(RemoteCatalogError::InvalidUrl(
                "catalogue cover redirect was rejected".into(),
            ));
        }
        if response.status().is_client_error() || response.status().is_server_error() {
            return Err(RemoteCatalogError::HttpStatus(response.status().as_u16()));
        }
        let mut response = response
            .error_for_status()
            .map_err(|error| RemoteCatalogError::Network(error.to_string()))?;
        if !is_valid_cover_url(response.url().as_str())
            || !is_same_https_origin(&url, response.url())
        {
            return Err(RemoteCatalogError::InvalidUrl(
                "cover redirects must remain on the trusted HTTPS image origin".into(),
            ));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_COVER_BYTES as u64)
        {
            return Err(RemoteCatalogError::InvalidData(
                "cover exceeds size limit".into(),
            ));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| RemoteCatalogError::Network(error.to_string()))?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_COVER_BYTES {
                return Err(RemoteCatalogError::InvalidData(
                    "cover exceeds size limit".into(),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        let extension = image_extension(&bytes).ok_or_else(|| {
            RemoteCatalogError::InvalidData("cover is not a supported JPEG or PNG image".into())
        })?;
        let path = directory.join(format!("{cache_stem}.{extension}"));
        atomic_write(&path, &bytes)?;
        Ok(Some(path))
    }

    /// Downloads a single ID-range shard, verifies its compressed checksum and
    /// caches the decoded details. Other shards are never fetched implicitly.
    pub async fn fetch_game(
        &self,
        manifest: &CatalogManifest,
        amethys_id: u64,
    ) -> RemoteCatalogResult<CatalogGameDetail> {
        validate_manifest(manifest)?;
        if amethys_id == 0 {
            return Err(RemoteCatalogError::InvalidData(
                "Amethys ID cannot be zero".into(),
            ));
        }
        let bucket = amethys_id / manifest.shards.bucket_size;
        let descriptor = manifest
            .shards
            .files
            .iter()
            .find(|item| item.bucket == bucket)
            .ok_or_else(|| {
                RemoteCatalogError::InvalidData(format!("no shard for Amethys ID {amethys_id}"))
            })?;
        let cache_path =
            detail_shard_cache_path(&self.cache_dir, bucket, &descriptor.compressed_sha256);
        let cached_records = load_cached_detail_shard(
            &cache_path,
            bucket,
            manifest.shards.bucket_size,
            descriptor.game_count,
        )?;

        let (records, cache_after_validation) = if let Some(records) = cached_records {
            (records, false)
        } else {
            let url = self.file_url(&descriptor.file)?;
            let compressed = self
                .fetch_bytes(
                    &url,
                    MAX_COMPRESSED_FILE_BYTES,
                    Some(&descriptor.compressed_sha256),
                )
                .await
                .map_err(|error| {
                    with_catalog_file_context(error, &manifest.catalog_version, &descriptor.file)
                })?;
            verify_size(Some(descriptor.compressed_size), compressed.len()).map_err(|error| {
                with_catalog_file_context(error, &manifest.catalog_version, &descriptor.file)
            })?;
            let decoded = decompress_bounded(&compressed).map_err(|error| {
                with_catalog_file_context(error, &manifest.catalog_version, &descriptor.file)
            })?;
            let records: Vec<CatalogGameDetail> =
                serde_json::from_slice(&decoded).map_err(|error| {
                    with_catalog_file_context(
                        RemoteCatalogError::InvalidData(format!("detail shard JSON: {error}")),
                        &manifest.catalog_version,
                        &descriptor.file,
                    )
                })?;
            (records, true)
        };

        validate_detail_shard(
            &records,
            bucket,
            manifest.shards.bucket_size,
            descriptor.game_count,
        )
        .map_err(|error| {
            with_catalog_file_context(error, &manifest.catalog_version, &descriptor.file)
        })?;

        // Never persist downloaded data until the entire shard has passed the
        // same validation used for offline cache reads.
        if cache_after_validation {
            let json = serde_json::to_vec(&records)
                .map_err(|error| RemoteCatalogError::InvalidData(error.to_string()))?;
            atomic_write(&cache_path, &json)?;
        }
        let mut game = records
            .into_iter()
            .find(|game| game.amethys_id == amethys_id)
            .ok_or_else(|| {
                RemoteCatalogError::InvalidData(format!(
                    "game {amethys_id} is absent from its shard"
                ))
            })?;
        let now_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        filter_current_catalog_offers(&mut game.promotions, &mut game.prices, now_seconds);
        Ok(game)
    }

    fn file_url(&self, relative: &str) -> RemoteCatalogResult<Url> {
        validate_relative_path(relative)?;
        self.provider
            .base_url()
            .join(relative)
            .map_err(|error| RemoteCatalogError::InvalidUrl(error.to_string()))
    }

    async fn fetch_bytes(
        &self,
        url: &Url,
        max_bytes: usize,
        expected_sha256: Option<&str>,
    ) -> RemoteCatalogResult<Vec<u8>> {
        if url.scheme() != "https" {
            return Err(RemoteCatalogError::InvalidUrl(
                "only HTTPS catalogue files are accepted".into(),
            ));
        }
        let mut request = self
            .http
            .get(url.clone())
            .header(reqwest::header::ACCEPT_ENCODING, "identity");
        // Revalidate the mutable manifest and checksum-protected assets. This
        // avoids accepting a stale intermediary response as if it belonged to
        // the immutable generation named by the manifest.
        if url.path().ends_with("/manifest.json") || expected_sha256.is_some() {
            request = request
                .header(reqwest::header::CACHE_CONTROL, "no-cache")
                .header(reqwest::header::PRAGMA, "no-cache");
        }
        let response = request
            .send()
            .await
            .map_err(|error| RemoteCatalogError::Network(error.to_string()))?;
        if response.status().is_redirection() {
            return Err(RemoteCatalogError::InvalidUrl(
                "catalogue redirect was rejected".into(),
            ));
        }
        if response.status().is_client_error() || response.status().is_server_error() {
            return Err(RemoteCatalogError::HttpStatus(response.status().as_u16()));
        }
        let mut response = response
            .error_for_status()
            .map_err(|error| RemoteCatalogError::Network(error.to_string()))?;
        let content_encoding = response
            .headers()
            .get(reqwest::header::CONTENT_ENCODING)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("identity")
            .to_owned();
        if !is_identity_content_encoding(&content_encoding) {
            return Err(RemoteCatalogError::InvalidData(format!(
                "unexpected HTTP content-encoding {content_encoding}; checksum-protected catalogue files require identity encoding"
            )));
        }
        if !is_same_https_origin(url, response.url()) {
            return Err(RemoteCatalogError::InvalidUrl(
                "catalogue redirects must remain on the configured HTTPS origin".into(),
            ));
        }
        if response
            .content_length()
            .is_some_and(|length| length > max_bytes as u64)
        {
            return Err(RemoteCatalogError::InvalidData(
                "catalogue response exceeds size limit".into(),
            ));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| RemoteCatalogError::Network(error.to_string()))?
        {
            if bytes.len().saturating_add(chunk.len()) > max_bytes {
                return Err(RemoteCatalogError::InvalidData(
                    "catalogue response exceeds size limit".into(),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        if let Some(expected) = expected_sha256 {
            let actual = sha256_hex(&bytes);
            if !constant_time_eq(expected, &actual) {
                return Err(RemoteCatalogError::InvalidData(format!(
                    "catalogue SHA-256 mismatch for {} (expected {}, received {}, {} bytes, content-encoding: {})",
                    url.path(),
                    expected,
                    actual,
                    bytes.len(),
                    content_encoding
                )));
            }
        }
        Ok(bytes)
    }
}

fn is_identity_content_encoding(value: &str) -> bool {
    value.trim().is_empty() || value.trim().eq_ignore_ascii_case("identity")
}

fn with_catalog_file_context(
    error: RemoteCatalogError,
    generation: &str,
    relative_path: &str,
) -> RemoteCatalogError {
    let context = format!("catalogue generation {generation}, file {relative_path}");
    match error {
        RemoteCatalogError::InvalidData(message) => {
            RemoteCatalogError::InvalidData(format!("{message} ({context})"))
        }
        RemoteCatalogError::Network(message) => {
            RemoteCatalogError::Network(format!("{message} ({context})"))
        }
        RemoteCatalogError::HttpStatus(status) => RemoteCatalogError::HttpStatus(status),
        RemoteCatalogError::InvalidUrl(message) => {
            RemoteCatalogError::InvalidUrl(format!("{message} ({context})"))
        }
        RemoteCatalogError::Cache(message) => {
            RemoteCatalogError::Cache(format!("{message} ({context})"))
        }
    }
}

fn load_manifest_file(path: &Path, label: &str) -> RemoteCatalogResult<CatalogManifest> {
    let bytes = read_bounded_cache(path, MAX_MANIFEST_BYTES, label)?;
    let manifest: CatalogManifest = serde_json::from_slice(&bytes)
        .map_err(|error| RemoteCatalogError::InvalidData(format!("{label} JSON: {error}")))?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

/// Retains one previous, validated manifest before activating a new generation.
/// A corrupt or absent current manifest is never promoted into the recovery slot.
fn preserve_previous_manifest(
    cache_dir: &Path,
    next_manifest: &CatalogManifest,
) -> RemoteCatalogResult<()> {
    let current_path = cache_dir.join("manifest.json");
    if !current_path.exists() {
        return Ok(());
    }

    let current_bytes = read_bounded_cache(&current_path, MAX_MANIFEST_BYTES, "cached manifest")?;
    let Ok(current) = serde_json::from_slice::<CatalogManifest>(&current_bytes) else {
        return Ok(());
    };
    if validate_manifest(&current).is_err()
        || (current.catalog_version == next_manifest.catalog_version
            && current.generated_at == next_manifest.generated_at)
    {
        return Ok(());
    }

    let previous_bytes = serde_json::to_vec(&current)
        .map_err(|error| RemoteCatalogError::InvalidData(error.to_string()))?;
    atomic_write(&cache_dir.join("manifest.previous.json"), &previous_bytes)
}

fn remove_invalid_cache_file(path: &Path) -> RemoteCatalogResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        // Another refresh may already have removed the same invalid entry.
        // Treat that race as successful cleanup and continue with a fresh fetch.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(RemoteCatalogError::Cache(error.to_string())),
    }
}

fn load_cached_cover(path: &Path, max_bytes: usize) -> RemoteCatalogResult<Option<Vec<u8>>> {
    let bytes = match read_bounded_cache(path, max_bytes, "cached cover") {
        Ok(bytes) => bytes,
        Err(RemoteCatalogError::InvalidData(_)) => {
            remove_invalid_cache_file(path)?;
            return Ok(None);
        }
        Err(error) => return Err(error),
    };

    if image_extension(&bytes).is_some() {
        Ok(Some(bytes))
    } else {
        remove_invalid_cache_file(path)?;
        Ok(None)
    }
}

fn read_bounded_cache(path: &Path, max_bytes: usize, label: &str) -> RemoteCatalogResult<Vec<u8>> {
    let file =
        fs::File::open(path).map_err(|error| RemoteCatalogError::Cache(error.to_string()))?;
    let metadata = file
        .metadata()
        .map_err(|error| RemoteCatalogError::Cache(error.to_string()))?;
    if metadata.len() > max_bytes as u64 {
        return Err(RemoteCatalogError::InvalidData(format!(
            "{label} exceeds size limit"
        )));
    }

    // Read at most max_bytes + 1 even if the file grows after metadata().
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| RemoteCatalogError::Cache(error.to_string()))?;
    if bytes.len() > max_bytes {
        return Err(RemoteCatalogError::InvalidData(format!(
            "{label} exceeds size limit"
        )));
    }
    Ok(bytes)
}

fn load_cached_detail_shard(
    path: &Path,
    bucket: u64,
    bucket_size: u64,
    expected_count: u64,
) -> RemoteCatalogResult<Option<Vec<CatalogGameDetail>>> {
    if !path.is_file() {
        return Ok(None);
    }

    let cached = read_bounded_cache(path, MAX_DECOMPRESSED_FILE_BYTES, "cached detail shard")
        .and_then(|bytes| {
            serde_json::from_slice::<Vec<CatalogGameDetail>>(&bytes).map_err(|error| {
                RemoteCatalogError::InvalidData(format!("cached shard JSON: {error}"))
            })
        });

    match cached {
        Ok(records)
            if validate_detail_shard(&records, bucket, bucket_size, expected_count).is_ok() =>
        {
            Ok(Some(records))
        }
        _ => {
            remove_invalid_cache_file(path)?;
            Ok(None)
        }
    }
}

fn validate_detail_shard(
    records: &[CatalogGameDetail],
    bucket: u64,
    bucket_size: u64,
    expected_count: u64,
) -> RemoteCatalogResult<()> {
    if bucket_size == 0 || records.len() as u64 != expected_count {
        return Err(RemoteCatalogError::InvalidData(
            "detail shard bucket size or record count is invalid".into(),
        ));
    }

    let mut previous_id = 0;
    let mut source_identities = std::collections::HashSet::new();
    for record in records {
        if record.amethys_id == 0
            || record.amethys_id / bucket_size != bucket
            || record.amethys_id <= previous_id
        {
            return Err(RemoteCatalogError::InvalidData(
                "detail shard contains an invalid or unordered game identity".into(),
            ));
        }
        if record.name.trim().is_empty()
            || record.name.len() > 512
            || record.name.contains('\0')
            || record.igdb_id == Some(0)
            || record
                .slug
                .as_ref()
                .is_some_and(|value| value.len() > 512 || value.contains('\0'))
            || record.developer.as_ref().is_some_and(|value| {
                value.trim().is_empty() || value.len() > 512 || value.contains('\0')
            })
            || record.publisher.as_ref().is_some_and(|value| {
                value.trim().is_empty() || value.len() > 512 || value.contains('\0')
            })
            || record
                .summary
                .as_ref()
                .is_some_and(|value| value.len() > 16_384 || value.contains('\0'))
            || record
                .release_date
                .as_ref()
                .is_some_and(|value| value.len() > 32 || value.contains('\0'))
            || record
                .cover_url
                .as_deref()
                .is_some_and(|value| !is_valid_cover_url(value))
            || record.genres.len() > 64
            || record
                .genres
                .iter()
                .any(|value| value.trim().is_empty() || value.len() > 128 || value.contains('\0'))
            || record.source_ids.len() > 64
            || record.stores.len() > 64
            || record.promotions.len() > 64
            || record.prices.len() > 128
        {
            return Err(RemoteCatalogError::InvalidData(
                "detail shard contains invalid game metadata".into(),
            ));
        }

        if let Some(igdb_id) = record.igdb_id {
            if record.source_ids.iter().any(|identity| {
                identity.source == "igdb" && identity.external_id != igdb_id.to_string()
            }) {
                return Err(RemoteCatalogError::InvalidData(
                    "detail shard IGDB identity does not match its source ID".into(),
                ));
            }
        }

        if !record.promotions.is_empty() && record.stores.is_empty() {
            return Err(RemoteCatalogError::InvalidData(
                "detail shard promotions require a matching official store identity".into(),
            ));
        }
        validate_promotion_records(&record.promotions, &record.stores)?;
        validate_price_records(&record.prices, &record.stores)?;

        for identity in &record.source_ids {
            if identity.source.is_empty()
                || identity.source.len() > 128
                || !identity.source.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
                })
                || identity.external_id.trim().is_empty()
                || identity.external_id.len() > 512
                || identity.external_id.contains('\0')
                || !source_identities
                    .insert((identity.source.as_str(), identity.external_id.as_str()))
            {
                return Err(RemoteCatalogError::InvalidData(
                    "detail shard contains an invalid or duplicated source identity".into(),
                ));
            }
        }

        for store in &record.stores {
            if store.store.is_empty()
                || store.store.len() > 128
                || !store.store.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
                })
                || store.external_id.as_ref().is_some_and(|value| {
                    value.trim().is_empty() || value.len() > 512 || value.contains('\0')
                })
                || store.name.as_ref().is_some_and(|value| {
                    value.trim().is_empty() || value.len() > 512 || value.contains('\0')
                })
                || store
                    .url
                    .as_deref()
                    .is_some_and(|value| !is_valid_storefront_url(value, &store.store))
            {
                return Err(RemoteCatalogError::InvalidData(
                    "detail shard contains invalid store identity metadata".into(),
                ));
            }
        }
        previous_id = record.amethys_id;
    }
    Ok(())
}

/// Canonicalizes the two UTC spellings accepted by the wire validator.
fn canonical_utc_timestamp(value: &str) -> String {
    value
        .strip_suffix("+00:00")
        .map_or_else(|| value.to_owned(), |prefix| format!("{prefix}Z"))
}

/// Compares promotions by relative discount, independent of currency and price scale.
fn promotion_is_current(promotion: &CatalogPromotion, now: &str, fresh_after: &str) -> bool {
    let valid_from = canonical_utc_timestamp(&promotion.valid_from);
    let valid_until = canonical_utc_timestamp(&promotion.valid_until);
    let checked_at = canonical_utc_timestamp(&promotion.checked_at);
    valid_from.as_str() <= now
        && valid_until.as_str() > now
        // A pre-sale price check cannot verify the price once the offer starts.
        // Require a source check at or after the start of the active window.
        && checked_at.as_str() >= valid_from.as_str()
        && checked_at.as_str() >= fresh_after
        && checked_at.as_str() <= now
}

/// A standard price is only a trustworthy snapshot for 48 hours. Future-dated
/// checks are rejected rather than being treated as fresh.
fn price_is_current(price: &CatalogPrice, now: &str, fresh_after: &str) -> bool {
    let checked_at = canonical_utc_timestamp(&price.checked_at);
    checked_at.as_str() >= fresh_after && checked_at.as_str() <= now
}

/// Applies the same freshness policy to product details used by the desktop UI
/// and CLI. Cached raw shards remain intact; only the returned view is filtered.
fn filter_current_promotions(promotions: &mut Vec<CatalogPromotion>, now_seconds: u64) {
    let now = utc_timestamp_at(now_seconds);
    let fresh_after = utc_timestamp_at(now_seconds.saturating_sub(48 * 60 * 60));
    promotions.retain(|promotion| promotion_is_current(promotion, &now, &fresh_after));
}

/// Search-index promotions must obey the same freshness rules as product
/// details. The cache keeps the unfiltered source rows; only this returned
/// view is filtered, so offline reads cannot resurrect expired offers.
fn filter_current_search_offers(entries: &mut [CatalogSearchEntry], now_seconds: u64) {
    for entry in entries {
        filter_current_catalog_offers(&mut entry.promotions, &mut entry.prices, now_seconds);
    }
}

fn filter_current_catalog_offers(
    promotions: &mut Vec<CatalogPromotion>,
    prices: &mut Vec<CatalogPrice>,
    now_seconds: u64,
) {
    filter_current_promotions(promotions, now_seconds);
    let now = utc_timestamp_at(now_seconds);
    let fresh_after = utc_timestamp_at(now_seconds.saturating_sub(48 * 60 * 60));
    prices.retain(|price| price_is_current(price, &now, &fresh_after));
}

fn promotion_discount_basis_points(promotion: &CatalogPromotion) -> u128 {
    if promotion.regular_price_minor == 0
        || promotion.current_price_minor >= promotion.regular_price_minor
    {
        return 0;
    }
    (u128::from(promotion.regular_price_minor - promotion.current_price_minor) * 10_000)
        / u128::from(promotion.regular_price_minor)
}

fn validate_promotion_records(
    promotions: &[CatalogPromotion],
    stores: &[CatalogStoreIdentity],
) -> RemoteCatalogResult<()> {
    if promotions.len() > 64 {
        return Err(RemoteCatalogError::InvalidData(
            "too many promotions for one game".into(),
        ));
    }
    let mut ids = std::collections::HashSet::new();
    for promotion in promotions {
        if promotion.promotion_id.trim().is_empty()
            || promotion.promotion_id.len() > 128
            || !ids.insert(&promotion.promotion_id)
            || promotion.external_id.trim().is_empty()
            || promotion.external_id.len() > 512
            || promotion.regular_price_minor <= promotion.current_price_minor
            || promotion.currency.len() != 3
            || !promotion
                .currency
                .bytes()
                .all(|byte| byte.is_ascii_uppercase())
            || iso_currency_minor_unit_exponent(&promotion.currency).is_none()
            || !matches!(
                promotion.store.as_str(),
                "steam"
                    | "gog"
                    | "epic"
                    | "ea"
                    | "ubisoft"
                    | "battle-net"
                    | "amazon-games"
                    | "humble"
            )
            || !is_valid_promotion_url(&promotion.source_url, &promotion.store)
            || !is_utc_timestamp(&promotion.valid_from)
            || !is_utc_timestamp(&promotion.valid_until)
            || !is_utc_timestamp(&promotion.checked_at)
            || promotion.valid_until <= promotion.valid_from
        {
            return Err(RemoteCatalogError::InvalidData(
                "catalogue contains an invalid promotion record".into(),
            ));
        }
        if !stores.is_empty()
            && !stores.iter().any(|store| {
                store.store == promotion.store
                    && store.external_id.as_deref() == Some(promotion.external_id.as_str())
                    && store.url.as_deref() == Some(promotion.source_url.as_str())
            })
        {
            return Err(RemoteCatalogError::InvalidData(
                "promotion does not match a known official store identity".into(),
            ));
        }
    }
    Ok(())
}

/// Returns the minor-unit scale for an active ISO 4217 currency/funds code.
///
/// The data comes from the SIX-maintained ISO 4217 List One snapshot bundled
/// by rust_iso4217. Historical, reserved, special and unknown codes must not
/// silently inherit the two-decimal default used by ordinary currencies.
fn iso_currency_minor_unit_exponent(currency: &str) -> Option<u8> {
    let entry = rust_iso4217::from_code(currency)?;
    // ISO List One includes monetary funds codes as well as active currencies.
    // XAD is a List Two code and must not be accepted for storefront prices.
    let is_list_one_code = rust_iso4217::ALL_ACTIVE_CODE.contains(&entry.code)
        || (entry.code != "XAD" && rust_iso4217::ALL_FUNDS_CODE.contains(&entry.code));
    if !is_list_one_code || !(0..=4).contains(&entry.unit) {
        return None;
    }
    Some(entry.unit as u8)
}

fn validate_price_records(
    prices: &[CatalogPrice],
    stores: &[CatalogStoreIdentity],
) -> RemoteCatalogResult<()> {
    if prices.len() > 128 {
        return Err(RemoteCatalogError::InvalidData(
            "too many regional prices for one game".into(),
        ));
    }
    let mut ids = std::collections::HashSet::new();
    let mut regions = std::collections::HashSet::new();
    for price in prices {
        let identity = (
            price.store.as_str(),
            price.external_id.as_str(),
            price.region_country.as_str(),
            price.currency.as_str(),
        );
        if price.price_id.trim().is_empty()
            || price.price_id.len() > 160
            || !ids.insert(price.price_id.as_str())
            || price.external_id.trim().is_empty()
            || price.external_id.len() > 512
            || !price.region_country.is_ascii()
            || price.region_country.len() != 2
            || !price
                .region_country
                .bytes()
                .all(|byte| byte.is_ascii_uppercase())
            || price.currency.len() != 3
            || !price.currency.bytes().all(|byte| byte.is_ascii_uppercase())
            || iso_currency_minor_unit_exponent(&price.currency) != Some(price.minor_unit_exponent)
            || price
                .regular_price_minor
                .is_some_and(|regular| regular < price.current_price_minor)
            || price.source.trim().is_empty()
            || price.source.len() > 128
            // The undocumented Steam Storefront collector is intentionally
            // experimental and must never cross the production trust boundary.
            || price.source == "steam-storefront-appdetails-experimental"
            || !matches!(
                price.store.as_str(),
                "steam"
                    | "gog"
                    | "epic"
                    | "ea"
                    | "ubisoft"
                    | "battle-net"
                    | "amazon-games"
                    | "humble"
            )
            || !is_valid_promotion_url(&price.source_url, &price.store)
            || !is_utc_timestamp(&price.checked_at)
            || !regions.insert(identity)
        {
            return Err(RemoteCatalogError::InvalidData(
                "catalogue contains an invalid or duplicated regional price record".into(),
            ));
        }
        if !stores.iter().any(|store| {
            store.store == price.store
                && store.external_id.as_deref() == Some(price.external_id.as_str())
                && store.url.as_deref() == Some(price.source_url.as_str())
        }) {
            return Err(RemoteCatalogError::InvalidData(
                "price does not match a known official store identity".into(),
            ));
        }
    }
    Ok(())
}

fn is_utc_timestamp(value: &str) -> bool {
    // Python's datetime.isoformat() emits +00:00 for UTC by default, while
    // Amethys' canonical wire format uses Z. Accept both exact UTC spellings
    // so a valid publisher manifest is not rejected by the Rust client.
    let normalized;
    let value = if let Some(prefix) = value.strip_suffix("+00:00") {
        normalized = format!("{prefix}Z");
        normalized.as_str()
    } else {
        value
    };
    if value.len() != 20 || !value.ends_with('Z') {
        return false;
    }
    let bytes = value.as_bytes();
    if !bytes.iter().enumerate().all(|(index, byte)| match index {
        4 | 7 => *byte == b'-',
        10 => *byte == b'T',
        13 | 16 => *byte == b':',
        19 => *byte == b'Z',
        _ => byte.is_ascii_digit(),
    }) {
        return false;
    }
    let parse =
        |range: std::ops::Range<usize>| value.get(range).and_then(|part| part.parse::<u32>().ok());
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (
        parse(0..4),
        parse(5..7),
        parse(8..10),
        parse(11..13),
        parse(14..16),
        parse(17..19),
    ) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day >= 1 && day <= days_in_month && hour <= 23 && minute <= 59 && second <= 59
}

fn is_valid_storefront_url(value: &str, store: &str) -> bool {
    if !is_valid_store_url(value) {
        return false;
    }
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    let host = url
        .host_str()
        .unwrap_or_default()
        .trim_start_matches("www.");
    let allowed = match store {
        "steam" => host == "steampowered.com" || host.ends_with(".steampowered.com"),
        "gog" => host == "gog.com" || host.ends_with(".gog.com"),
        "epic" => host == "epicgames.com" || host.ends_with(".epicgames.com"),
        "ea" => host == "ea.com" || host.ends_with(".ea.com"),
        "ubisoft" => host == "ubisoft.com" || host.ends_with(".ubisoft.com"),
        "battle-net" => {
            host == "battle.net"
                || host.ends_with(".battle.net")
                || host == "blizzard.com"
                || host.ends_with(".blizzard.com")
        }
        "amazon-games" => host == "amazon.com" || host.ends_with(".amazon.com"),
        "humble" => host == "humblebundle.com" || host.ends_with(".humblebundle.com"),
        _ => false,
    };
    allowed && url.path() != "/"
}

fn is_valid_promotion_url(value: &str, store: &str) -> bool {
    is_valid_storefront_url(value, store)
}

fn utc_timestamp_at(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let day_seconds = seconds % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += if month <= 2 { 1 } else { 0 };
    let hour = day_seconds / 3_600;
    let minute = day_seconds % 3_600 / 60;
    let second = day_seconds % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn validate_cached_search_entries(entries: &[CatalogSearchEntry]) -> RemoteCatalogResult<()> {
    let mut previous_id = 0;
    for entry in entries {
        if entry.amethys_id == 0
            || entry.amethys_id <= previous_id
            || entry.name.trim().is_empty()
            || entry.name.len() > 512
            || entry.name.contains('\0')
            || entry
                .slug
                .as_ref()
                .is_some_and(|slug| slug.len() > 512 || slug.contains('\0'))
            || entry.genres.len() > 128
            || entry
                .genres
                .iter()
                .any(|genre| genre.trim().is_empty() || genre.len() > 128 || genre.contains('\0'))
            || entry
                .cover_url
                .as_deref()
                .is_some_and(|url| !is_valid_cover_url(url))
            || validate_promotion_records(&entry.promotions, &[]).is_err()
            || validate_price_records(&entry.prices, &entry.stores).is_err()
        {
            return Err(RemoteCatalogError::InvalidData(
                "cached search index contains an invalid game entry".into(),
            ));
        }
        previous_id = entry.amethys_id;
    }
    Ok(())
}

type RegionalPriceIndexRow = (u64, Vec<CatalogPrice>, Vec<CatalogStoreIdentity>);

fn parse_regional_price_index_rows(
    bytes: &[u8],
    expected_count: u64,
) -> RemoteCatalogResult<Vec<RegionalPriceIndexRow>> {
    let rows: Vec<serde_json::Value> = serde_json::from_slice(bytes).map_err(|error| {
        RemoteCatalogError::InvalidData(format!("regional price index JSON: {error}"))
    })?;
    if rows.len() as u64 != expected_count {
        return Err(RemoteCatalogError::InvalidData(format!(
            "regional price index has {} rows; manifest declares {}",
            rows.len(),
            expected_count
        )));
    }

    let mut previous_id = 0;
    let mut parsed = Vec::with_capacity(rows.len());
    for row in rows {
        let fields = row.as_array().ok_or_else(|| {
            RemoteCatalogError::InvalidData("regional price index entry is not an array".into())
        })?;
        if fields.len() != 3 {
            return Err(RemoteCatalogError::InvalidData(
                "regional price index entry must contain three fields".into(),
            ));
        }
        let amethys_id = fields[0].as_u64().ok_or_else(|| {
            RemoteCatalogError::InvalidData(
                "regional price index contains an invalid Amethys ID".into(),
            )
        })?;
        if amethys_id == 0 || amethys_id <= previous_id {
            return Err(RemoteCatalogError::InvalidData(
                "regional price index IDs are not strictly increasing".into(),
            ));
        }
        let prices =
            serde_json::from_value::<Vec<CatalogPrice>>(fields[1].clone()).map_err(|error| {
                RemoteCatalogError::InvalidData(format!(
                    "regional price index snapshots are invalid: {error}"
                ))
            })?;
        let stores = serde_json::from_value::<Vec<CatalogStoreIdentity>>(fields[2].clone())
            .map_err(|error| {
                RemoteCatalogError::InvalidData(format!(
                    "regional price index store identities are invalid: {error}"
                ))
            })?;
        if prices.is_empty() || stores.is_empty() {
            return Err(RemoteCatalogError::InvalidData(
                "regional price index contains an empty price/store row".into(),
            ));
        }
        validate_price_records(&prices, &stores)?;
        previous_id = amethys_id;
        parsed.push((amethys_id, prices, stores));
    }
    Ok(parsed)
}

fn merge_regional_price_rows(
    entries: &mut [CatalogSearchEntry],
    price_rows: Vec<RegionalPriceIndexRow>,
) -> RemoteCatalogResult<()> {
    for (amethys_id, prices, stores) in price_rows {
        let index = entries
            .binary_search_by_key(&amethys_id, |entry| entry.amethys_id)
            .map_err(|_| {
                RemoteCatalogError::InvalidData(format!(
                    "regional price index references unknown Amethys ID {amethys_id}"
                ))
            })?;
        let entry = &mut entries[index];
        if !entry.prices.is_empty() || !entry.stores.is_empty() {
            return Err(RemoteCatalogError::InvalidData(format!(
                "regional price index duplicates price data for Amethys ID {amethys_id}"
            )));
        }
        entry.prices = prices;
        entry.stores = stores;
    }
    Ok(())
}

fn parse_search_index_rows(
    bytes: &[u8],
    expected_count: u64,
) -> RemoteCatalogResult<Vec<CatalogSearchEntry>> {
    // Keep published legacy indexes readable while validating each optional
    // field instead of silently discarding malformed genres or artwork URLs.
    let rows: Vec<serde_json::Value> = serde_json::from_slice(bytes)
        .map_err(|error| RemoteCatalogError::InvalidData(format!("search index JSON: {error}")))?;
    if rows.len() as u64 != expected_count {
        return Err(RemoteCatalogError::InvalidData(format!(
            "search index has {} rows; manifest declares {}",
            rows.len(),
            expected_count
        )));
    }

    let mut previous_id = 0;
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let fields = row.as_array().ok_or_else(|| {
            RemoteCatalogError::InvalidData("search index rows must be arrays".into())
        })?;
        if !(3..=6).contains(&fields.len()) {
            return Err(RemoteCatalogError::InvalidData(
                "search index row has an unsupported field count".into(),
            ));
        }
        let id = fields[0]
            .as_u64()
            .ok_or_else(|| RemoteCatalogError::InvalidData("search index ID is invalid".into()))?;
        let name = fields[1]
            .as_str()
            .ok_or_else(|| RemoteCatalogError::InvalidData("search index name is invalid".into()))?
            .to_owned();
        let slug = if fields[2].is_null() {
            None
        } else {
            Some(
                fields[2]
                    .as_str()
                    .ok_or_else(|| {
                        RemoteCatalogError::InvalidData("search index slug is invalid".into())
                    })?
                    .to_owned(),
            )
        };
        let genres = if let Some(value) = fields.get(3) {
            value
                .as_array()
                .ok_or_else(|| {
                    RemoteCatalogError::InvalidData("search index genres must be an array".into())
                })?
                .iter()
                .map(|genre| {
                    genre.as_str().map(str::to_owned).ok_or_else(|| {
                        RemoteCatalogError::InvalidData(
                            "search index genre values must be strings".into(),
                        )
                    })
                })
                .collect::<RemoteCatalogResult<Vec<_>>>()?
        } else {
            Vec::new()
        };
        let cover_url = match fields.get(4) {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => Some(
                value
                    .as_str()
                    .ok_or_else(|| {
                        RemoteCatalogError::InvalidData("search index cover URL is invalid".into())
                    })?
                    .trim()
                    .to_owned(),
            )
            .filter(|value| !value.is_empty()),
        };
        let promotions = match fields.get(5) {
            None => Vec::new(),
            Some(value) => {
                serde_json::from_value::<Vec<CatalogPromotion>>(value.clone()).map_err(|error| {
                    RemoteCatalogError::InvalidData(format!(
                        "search index promotions are invalid: {error}"
                    ))
                })?
            }
        };
        validate_promotion_records(&promotions, &[])?;
        let prices = Vec::new();
        let stores = Vec::new();
        if id == 0 || id <= previous_id || name.trim().is_empty() || name.len() > 512 {
            return Err(RemoteCatalogError::InvalidData(
                "search index IDs must be unique, ascending and nonzero; names must be valid"
                    .into(),
            ));
        }
        previous_id = id;
        entries.push(CatalogSearchEntry {
            amethys_id: id,
            name,
            slug,
            genres,
            cover_url,
            promotions,
            prices,
            stores,
        });
    }
    // Apply the same field limits to freshly downloaded data and offline
    // cache entries. Otherwise a malformed but correctly compressed index
    // could be reported as synchronized, written to disk, and only fail on
    // the next offline read.
    validate_cached_search_entries(&entries)?;
    Ok(entries)
}

fn image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else {
        None
    }
}

fn search_index_expected_count(manifest: &CatalogManifest) -> u64 {
    if manifest.catalog_schema_version >= 6 {
        manifest.store_product_count.unwrap_or_default()
    } else {
        manifest.game_count
    }
}

fn validate_manifest(manifest: &CatalogManifest) -> RemoteCatalogResult<()> {
    // Manifest schema 2 added source identities; schema 3 adds verified
    // promotions. Catalogue schema 4 adds developer/publisher metadata, schema
    // 5 adds regional prices to details, and schema 6 separates master metadata
    // from storefront-eligible products. The optional price sidecar is additive
    // and keeps the six-field search index compatible with older launchers.
    if !matches!(manifest.manifest_schema_version, 1..=3)
        || !matches!(manifest.catalog_schema_version, 1..=6)
    {
        return Err(RemoteCatalogError::InvalidData(
            "unsupported catalogue manifest/schema version".into(),
        ));
    }
    let version_prefix = if manifest.shards.path_template.starts_with("versions/") {
        let version = catalog_version_path_segment(&manifest.catalog_version).ok_or_else(|| {
            RemoteCatalogError::InvalidData(
                "manifest catalogue version is not a canonical UTC timestamp".into(),
            )
        })?;
        Some(format!("versions/{version}"))
    } else {
        None
    };
    let expected_template = version_prefix
        .as_ref()
        .map(|prefix| format!("{prefix}/shards/{{bucket:06d}}.json.zst"))
        .unwrap_or_else(|| "shards/{bucket:06d}.json.zst".into());
    if manifest.catalog_version.trim().is_empty()
        || manifest.generated_at.trim().is_empty()
        || !is_utc_timestamp(&manifest.generated_at)
        || manifest.source.trim().is_empty()
        || manifest.platform.trim().is_empty()
        || manifest.game_count == 0
        || manifest.shards.bucket_size == 0
        || manifest.shards.game_count != manifest.game_count
        || (manifest.catalog_schema_version >= 6
            && manifest
                .store_product_count
                .is_none_or(|count| count > manifest.game_count))
        || manifest.shards.scheme != "amethys-id-range-v1"
        || manifest.shards.path_template != expected_template
    {
        return Err(RemoteCatalogError::InvalidData(
            "manifest counters, version or shard layout are invalid".into(),
        ));
    }
    if manifest.fresh_price_count > manifest.price_count
        || manifest
            .price_freshness_window_seconds
            .is_some_and(|seconds| seconds != 48 * 60 * 60)
        || manifest
            .latest_price_checked_at
            .as_deref()
            .is_some_and(|timestamp| !is_utc_timestamp(timestamp))
    {
        return Err(RemoteCatalogError::InvalidData(
            "regional price freshness metadata is invalid".into(),
        ));
    }
    if manifest.fresh_price_count > 0
        && (manifest.price_freshness_window_seconds != Some(48 * 60 * 60)
            || manifest.latest_price_checked_at.is_none()
            || manifest.regional_prices_index.is_none())
    {
        return Err(RemoteCatalogError::InvalidData(
            "fresh regional prices are missing their index or freshness metadata".into(),
        ));
    }
    validate_relative_path(&manifest.search_index.file)?;
    if let Some(price_index) = manifest.regional_prices_index.as_ref() {
        let descriptor = &price_index.file;
        validate_relative_path(&descriptor.file)?;
        if price_index.records == 0
            || price_index.records > manifest.store_product_count.unwrap_or(manifest.game_count)
            || manifest.fresh_price_count == 0
            || descriptor.format.as_deref() != Some("json-array-zstd")
            || descriptor
                .compressed_size
                .is_none_or(|size| size == 0 || size > MAX_COMPRESSED_FILE_BYTES as u64)
            || descriptor
                .compressed_sha256
                .as_deref()
                .is_none_or(|hash| !valid_sha256(hash))
            || descriptor
                .size
                .is_none_or(|size| size == 0 || size > MAX_DECOMPRESSED_FILE_BYTES as u64)
            || descriptor
                .sha256
                .as_deref()
                .is_none_or(|hash| !valid_sha256(hash))
        {
            return Err(RemoteCatalogError::InvalidData(
                "regional price index descriptor is invalid".into(),
            ));
        }
        if let Some(prefix) = &version_prefix {
            if descriptor.file != format!("{prefix}/index/regional-prices-index.json.zst") {
                return Err(RemoteCatalogError::InvalidData(
                    "regional price index is outside its immutable generation".into(),
                ));
            }
        }
    }
    if let Some(prefix) = &version_prefix {
        if manifest.search_index.file != format!("{prefix}/index/games-index.json.zst") {
            return Err(RemoteCatalogError::InvalidData(
                "manifest search-index path is outside its immutable generation".into(),
            ));
        }
    }
    if manifest
        .search_index
        .compressed_size
        .is_some_and(|size| size == 0 || size > MAX_COMPRESSED_FILE_BYTES as u64)
        || manifest
            .search_index
            .compressed_sha256
            .as_deref()
            .is_none_or(|hash| !valid_sha256(hash))
        || manifest
            .search_index
            .size
            .is_some_and(|size| size == 0 || size > MAX_DECOMPRESSED_FILE_BYTES as u64)
        || manifest
            .search_index
            .sha256
            .as_deref()
            .is_some_and(|hash| !valid_sha256(hash))
        || manifest
            .search_index
            .format
            .as_deref()
            .is_some_and(|format| format != "json-array-zstd")
    {
        return Err(RemoteCatalogError::InvalidData(
            "search-index size, format or checksum is invalid".into(),
        ));
    }
    if manifest.shards.files.is_empty() || manifest.shards.files.len() > 100_000 {
        return Err(RemoteCatalogError::InvalidData(
            "manifest contains an invalid number of shards".into(),
        ));
    }

    let mut buckets = std::collections::BTreeSet::new();
    let mut paths = std::collections::HashSet::new();
    paths.insert(manifest.search_index.file.as_str());
    let mut shard_game_count = 0u64;
    for shard in &manifest.shards.files {
        validate_relative_path(&shard.file)?;
        let expected_path = version_prefix
            .as_ref()
            .map(|prefix| format!("{prefix}/shards/{:06}.json.zst", shard.bucket))
            .unwrap_or_else(|| format!("shards/{:06}.json.zst", shard.bucket));
        if !buckets.insert(shard.bucket)
            || !paths.insert(shard.file.as_str())
            || shard.file != expected_path
            || shard.game_count == 0
            || shard.compressed_size == 0
            || shard.compressed_size > MAX_COMPRESSED_FILE_BYTES as u64
            || !valid_sha256(&shard.compressed_sha256)
        {
            return Err(RemoteCatalogError::InvalidData(
                "manifest contains an invalid shard descriptor".into(),
            ));
        }
        shard_game_count = shard_game_count
            .checked_add(shard.game_count)
            .ok_or_else(|| {
                RemoteCatalogError::InvalidData("manifest shard game count overflows".into())
            })?;
    }
    if shard_game_count != manifest.game_count {
        return Err(RemoteCatalogError::InvalidData(
            "manifest shard counts do not match the catalogue game count".into(),
        ));
    }
    validate_relative_path(&manifest.metadata.genres.file)?;
    if let Some(prefix) = &version_prefix {
        if manifest.metadata.genres.file != format!("{prefix}/metadata/genres.json") {
            return Err(RemoteCatalogError::InvalidData(
                "manifest genres path is outside its immutable generation".into(),
            ));
        }
    }
    if manifest
        .metadata
        .genres
        .size
        .is_some_and(|size| size == 0 || size > MAX_DECOMPRESSED_FILE_BYTES as u64)
        || manifest
            .metadata
            .genres
            .sha256
            .as_deref()
            .is_some_and(|hash| !valid_sha256(hash))
        || !paths.insert(manifest.metadata.genres.file.as_str())
    {
        return Err(RemoteCatalogError::InvalidData(
            "genre metadata size, checksum or path is invalid".into(),
        ));
    }
    Ok(())
}

/// Restricts redirects to the configured HTTPS origin, including its effective port.
fn is_same_https_origin(expected: &Url, actual: &Url) -> bool {
    expected.scheme() == "https"
        && actual.scheme() == "https"
        && expected.origin() == actual.origin()
        && actual.username().is_empty()
        && actual.password().is_none()
}

/// Accepts only absolute HTTPS artwork URLs from the image host used by the catalogue.
fn is_valid_cover_url(value: &str) -> bool {
    if value.len() > 2048 || value.contains('\0') {
        return false;
    }
    Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("images.igdb.com")
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
    })
}

/// Store links are untrusted catalogue data. Never allow executable schemes,
/// credentials, malformed URLs or non-HTTPS destinations into desktop clients.
fn is_valid_store_url(value: &str) -> bool {
    if value.len() > 2048 || value.contains('\0') {
        return false;
    }
    Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
    })
}

fn catalog_version_path_segment(value: &str) -> Option<String> {
    if !is_utc_timestamp(value) {
        return None;
    }
    let segment = value.replace(['-', ':'], "");
    segment
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        .then_some(segment)
}

fn validate_relative_path(value: &str) -> RemoteCatalogResult<()> {
    let path = Path::new(value);
    // URL::join treats percent-encoded dot segments (for example %2e%2e)
    // as traversal components. Validate the URL representation as well as
    // the native path so a manifest cannot escape the configured base path.
    let segments_are_safe = value.split('/').all(|segment| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    });
    if value.is_empty()
        || value.len() > 512
        || path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        || !segments_are_safe
    {
        return Err(RemoteCatalogError::InvalidData(
            "catalogue file path is not a safe relative path".into(),
        ));
    }
    Ok(())
}

fn decompress_bounded(compressed: &[u8]) -> RemoteCatalogResult<Vec<u8>> {
    let decoder = zstd::stream::read::Decoder::new(compressed)
        .map_err(|error| RemoteCatalogError::InvalidData(format!("Zstandard stream: {error}")))?;
    let mut limited = decoder.take(MAX_DECOMPRESSED_FILE_BYTES as u64 + 1);
    let mut output = Vec::new();
    limited.read_to_end(&mut output).map_err(|error| {
        RemoteCatalogError::InvalidData(format!("Zstandard decompression: {error}"))
    })?;
    if output.len() > MAX_DECOMPRESSED_FILE_BYTES {
        return Err(RemoteCatalogError::InvalidData(
            "decompressed catalogue file exceeds size limit".into(),
        ));
    }
    Ok(output)
}

fn verify_size(expected: Option<u64>, actual: usize) -> RemoteCatalogResult<()> {
    if let Some(expected) = expected.filter(|size| *size != actual as u64) {
        return Err(RemoteCatalogError::InvalidData(format!(
            "catalogue compressed-size mismatch (expected {expected}, received {actual})"
        )));
    }
    Ok(())
}

/// Verifies optional uncompressed index metadata for both downloaded and cached bytes.
fn verify_uncompressed_descriptor(
    descriptor: &CatalogFileDescriptor,
    bytes: &[u8],
) -> RemoteCatalogResult<()> {
    if let Some(expected) = descriptor.size.filter(|size| *size != bytes.len() as u64) {
        return Err(RemoteCatalogError::InvalidData(format!(
            "catalogue search-index size mismatch (expected {expected}, received {} bytes)",
            bytes.len()
        )));
    }
    if let Some(expected) = descriptor.sha256.as_deref() {
        let actual = sha256_hex(bytes);
        if !constant_time_eq(expected, &actual) {
            return Err(RemoteCatalogError::InvalidData(format!(
                "catalogue search-index SHA-256 mismatch (expected {expected}, received {actual}, {} bytes)",
                bytes.len()
            )));
        }
    }
    Ok(())
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0u8, |difference, (a, b)| difference | (a ^ b))
            == 0
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Best-effort cleanup of expired immutable index generations.
fn prune_cached_index_generations(
    cache_dir: &Path,
    active_index: &Path,
    max_age: std::time::Duration,
) {
    let generations = cache_dir.join("index");
    let Ok(entries) = fs::read_dir(&generations) else {
        return;
    };
    let active_generation = active_index.parent();
    for entry in entries.flatten() {
        let path = entry.path();
        if active_generation == Some(path.as_path())
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let expired = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= max_age);
        if expired {
            // Cache cleanup must never turn a successful catalogue sync into
            // a failure; the active manifest and index are already durable.
            let _ = fs::remove_dir_all(path);
        }
    }
}

/// Returns a detail-shard cache path keyed by the complete content checksum.
/// A short hash prefix is not sufficient: two different valid shards could share
/// a prefix and otherwise cause one manifest to reuse another manifest's data.
fn detail_shard_cache_path(cache_dir: &Path, bucket: u64, compressed_sha256: &str) -> PathBuf {
    cache_dir
        .join("shards")
        .join(format!("{bucket:06}-{compressed_sha256}.json"))
}

/// Returns the immutable local index path associated with one exact manifest.
fn cached_index_path(cache_dir: &Path, manifest: &CatalogManifest) -> RemoteCatalogResult<PathBuf> {
    let manifest_json = serde_json::to_vec(manifest)
        .map_err(|error| RemoteCatalogError::InvalidData(error.to_string()))?;
    Ok(cache_dir
        .join("index")
        .join(sha256_hex(&manifest_json))
        .join("games-index.json"))
}

fn cover_cache_stem(amethys_id: u64, cover_url: &str) -> String {
    // A short prefix is convenient but not a safe cache identity: two distinct
    // artwork URLs can share it and cause one game to display another game's cover.
    let source_hash = sha256_hex(cover_url.as_bytes());
    format!("{amethys_id}-{source_hash}")
}

fn atomic_write(path: &Path, bytes: &[u8]) -> RemoteCatalogResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| RemoteCatalogError::Cache("cache path has no parent".into()))?;
    fs::create_dir_all(parent).map_err(|error| RemoteCatalogError::Cache(error.to_string()))?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let suffix = format!("{}-{nonce}", std::process::id());
    let temporary = path.with_extension(format!("tmp-{suffix}"));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| RemoteCatalogError::Cache(error.to_string()))?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(RemoteCatalogError::Cache(error.to_string()));
    }
    drop(file);

    #[cfg(windows)]
    {
        if path.exists() {
            let backup = path.with_extension(format!("old-{suffix}"));
            fs::rename(path, &backup).map_err(|error| {
                let _ = fs::remove_file(&temporary);
                RemoteCatalogError::Cache(error.to_string())
            })?;
            if let Err(error) = fs::rename(&temporary, path) {
                let _ = fs::rename(&backup, path);
                let _ = fs::remove_file(&temporary);
                return Err(RemoteCatalogError::Cache(error.to_string()));
            }
            let _ = fs::remove_file(backup);
        } else {
            fs::rename(&temporary, path).map_err(|error| {
                let _ = fs::remove_file(&temporary);
                RemoteCatalogError::Cache(error.to_string())
            })?;
        }
    }

    #[cfg(not(windows))]
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        RemoteCatalogError::Cache(error.to_string())
    })?;

    #[cfg(unix)]
    fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| RemoteCatalogError::Cache(error.to_string()))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previous_manifest_is_preserved_before_a_new_generation_is_activated() {
        let directory = tempfile::tempdir().unwrap();
        let make_manifest = |version: &str, generated_at: &str| {
            let version_path = version.replace(['-', ':'], "");
            serde_json::from_value::<CatalogManifest>(serde_json::json!({
                "manifest_schema_version": 3,
                "catalog_schema_version": 6,
                "catalog_version": version,
                "generated_at": generated_at,
                "source": "Amethys",
                "platform": "windows-pc",
                "game_count": 1,
                "store_identity_count": 1,
                "store_product_count": 1,
                "search_index": {
                    "file": format!("versions/{version_path}/index/games-index.json.zst"),
                    "compressed_size": 1,
                    "compressed_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "format": "json-array-zstd"
                },
                "shards": {
                    "scheme": "amethys-id-range-v1",
                    "bucket_size": 1000,
                    "path_template": format!("versions/{version_path}/shards/{{bucket:06d}}.json.zst"),
                    "game_count": 1,
                    "files": [{
                        "file": format!("versions/{version_path}/shards/000000.json.zst"),
                        "bucket": 0,
                        "game_count": 1,
                        "compressed_size": 1,
                        "compressed_sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                    }]
                },
                "metadata": {
                    "genres": {
                        "file": format!("versions/{version_path}/metadata/genres.json"),
                        "size": 1,
                        "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                    }
                }
            })).unwrap()
        };
        let previous = make_manifest("2026-12-02T10:00:00Z", "2026-12-02T10:00:00Z");
        let current = make_manifest("2026-12-03T10:00:00Z", "2026-12-03T10:00:00Z");
        let current_bytes = serde_json::to_vec(&previous).unwrap();
        std::fs::write(directory.path().join("manifest.json"), current_bytes).unwrap();

        preserve_previous_manifest(directory.path(), &current).unwrap();

        let provider = StaticCatalogProvider::new("https://example.com/catalog").unwrap();
        let client = RemoteCatalogClient::new(provider, directory.path()).unwrap();
        let recovered = client.load_previous_cached_manifest().unwrap();
        assert_eq!(recovered.catalog_version, previous.catalog_version);
        assert_eq!(recovered.generated_at, previous.generated_at);
    }

    #[test]
    fn iso_currency_validation_rejects_unknown_historic_and_non_minor_unit_codes() {
        assert_eq!(iso_currency_minor_unit_exponent("EUR"), Some(2));
        assert_eq!(iso_currency_minor_unit_exponent("JPY"), Some(0));
        assert_eq!(iso_currency_minor_unit_exponent("KWD"), Some(3));
        assert_eq!(iso_currency_minor_unit_exponent("CLF"), Some(4));
        assert_eq!(iso_currency_minor_unit_exponent("UYW"), Some(4));
        assert_eq!(iso_currency_minor_unit_exponent("XCG"), Some(2));

        assert_eq!(iso_currency_minor_unit_exponent("ZZZ"), None);
        assert_eq!(iso_currency_minor_unit_exponent("BGN"), None);
        assert_eq!(iso_currency_minor_unit_exponent("XAD"), None);
        assert_eq!(iso_currency_minor_unit_exponent("XAU"), None);
        assert_eq!(iso_currency_minor_unit_exponent("XTS"), None);
    }

    #[test]
    fn regional_price_validation_preserves_country_and_currency_identity() {
        let stores = vec![CatalogStoreIdentity {
            store: "steam".into(),
            external_id: Some("570".into()),
            name: Some("Dota 2".into()),
            url: Some("https://store.steampowered.com/app/570/".into()),
        }];
        let price = |id: &str, region: &str| CatalogPrice {
            price_id: id.into(),
            store: "steam".into(),
            external_id: "570".into(),
            region_country: region.into(),
            currency: "EUR".into(),
            current_price_minor: 1299,
            regular_price_minor: Some(1999),
            minor_unit_exponent: 2,
            checked_at: "2026-12-03T10:00:00Z".into(),
            source: "test-approved-price-source".into(),
            source_url: "https://store.steampowered.com/app/570/".into(),
        };
        assert!(validate_price_records(&[price("de", "DE"), price("fr", "FR")], &stores).is_ok());
        let mut invalid = price("bad", "de");
        assert!(validate_price_records(&[invalid.clone()], &stores).is_err());
        invalid.region_country = "DE".into();
        invalid.currency = "eur".into();
        assert!(validate_price_records(&[invalid.clone()], &stores).is_err());
        invalid.currency = "ZZZ".into();
        assert!(validate_price_records(&[invalid.clone()], &stores).is_err());
        invalid.currency = "EUR".into();
        invalid.regular_price_minor = Some(100);
        assert!(validate_price_records(&[invalid.clone()], &stores).is_err());
        invalid.regular_price_minor = Some(1999);
        invalid.minor_unit_exponent = 3;
        assert!(validate_price_records(&[invalid.clone()], &stores).is_err());
        invalid.minor_unit_exponent = 2;
        invalid.source = "steam-storefront-appdetails-experimental".into();
        assert!(validate_price_records(&[invalid.clone()], &stores).is_err());
        invalid.source = "test-approved-price-source".into();
        invalid.source_url = "https://attacker.example/".into();
        assert!(validate_price_records(&[invalid], &stores).is_err());
    }

    #[test]
    fn storefront_eligibility_requires_supported_store_id_and_official_product_url() {
        let mut game = CatalogGameDetail {
            amethys_id: 1,
            igdb_id: None,
            name: "Example".into(),
            developer: None,
            publisher: None,
            slug: None,
            summary: None,
            release_date: None,
            cover_url: None,
            genres: Vec::new(),
            source_ids: Vec::new(),
            stores: Vec::new(),
            promotions: Vec::new(),
            prices: Vec::new(),
        };
        assert!(!game.has_valid_storefront_identity());

        game.stores.push(CatalogStoreIdentity {
            store: "steam".into(),
            external_id: Some("570".into()),
            name: Some("Dota 2".into()),
            url: Some("https://store.steampowered.com/app/570/".into()),
        });
        assert!(game.has_valid_storefront_identity());

        game.stores[0].external_id = Some("  ".into());
        assert!(!game.has_valid_storefront_identity());
        game.stores[0].external_id = Some("570".into());
        game.stores[0].url = Some("https://store.steampowered.com.evil.example/app/570/".into());
        assert!(!game.has_valid_storefront_identity());

        game.stores[0].store = "unknown-store".into();
        game.stores[0].url = Some("https://unknown.example/products/570".into());
        assert!(!game.has_valid_storefront_identity());

        game.stores.push(CatalogStoreIdentity {
            store: "gog".into(),
            external_id: Some("1207658921".into()),
            name: Some("GOG game".into()),
            url: Some("https://www.gog.com/en/game/example".into()),
        });
        assert!(game.has_valid_storefront_identity());

        let mut amazon_only = game.clone();
        amazon_only.stores = vec![CatalogStoreIdentity {
            store: "amazon-games".into(),
            external_id: Some("amazon-product-1".into()),
            name: Some("Amazon game".into()),
            url: Some("https://gaming.amazon.com/".into()),
        }];
        assert!(
            !amazon_only.has_valid_storefront_identity(),
            "a storefront root URL is not a product identity"
        );
        amazon_only.stores[0].url = Some("https://gaming.amazon.com/game/example".into());
        assert!(amazon_only.has_valid_storefront_identity());
    }

    #[test]
    fn regional_price_requires_an_exact_official_store_identity() {
        let price = CatalogPrice {
            price_id: "steam-570-us".into(),
            store: "steam".into(),
            external_id: "570".into(),
            region_country: "US".into(),
            currency: "USD".into(),
            current_price_minor: 999,
            regular_price_minor: None,
            minor_unit_exponent: 2,
            checked_at: "2026-12-03T10:00:00Z".into(),
            source: "test-approved-price-source".into(),
            source_url: "https://store.steampowered.com/app/570/".into(),
        };
        let mismatched = CatalogStoreIdentity {
            store: "steam".into(),
            external_id: Some("730".into()),
            name: Some("Counter-Strike 2".into()),
            url: Some(price.source_url.clone()),
        };
        assert!(validate_price_records(&[price], &[mismatched]).is_err());
    }

    #[test]
    fn utc_manifest_timestamps_accept_rfc3339_zero_offset() {
        assert!(is_utc_timestamp("2026-11-30T21:15:00Z"));
        assert!(is_utc_timestamp("2026-11-30T21:15:00+00:00"));
        assert!(!is_utc_timestamp("2026-11-30T21:15:00+01:00"));
        assert!(!is_utc_timestamp("2026-02-30T21:15:00Z"));
    }

    #[test]
    fn missing_catalogue_cache_is_reported_as_uninitialized_not_io_failure() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path().join("catalog-cache"),
        )
        .unwrap();

        let error = client.load_cached_index().unwrap_err();
        assert!(matches!(error, RemoteCatalogError::InvalidData(message)
            if message.contains("not initialized")));
    }

    #[test]
    fn product_details_hide_expired_stale_and_future_offers_consistently() {
        let now_seconds = 1_798_900_000;
        let now = utc_timestamp_at(now_seconds);
        let fresh_after = utc_timestamp_at(now_seconds - 48 * 60 * 60);
        let make_promotion = |id: &str, checked_at: String, valid_until: String| CatalogPromotion {
            promotion_id: id.into(),
            store: "steam".into(),
            external_id: "570".into(),
            current_price_minor: 500,
            regular_price_minor: 1_000,
            currency: "EUR".into(),
            valid_from: utc_timestamp_at(now_seconds - 60),
            valid_until,
            checked_at,
            source_url: "https://store.steampowered.com/app/570/".into(),
        };
        let make_price = |id: &str, checked_at: String| CatalogPrice {
            price_id: id.into(),
            store: "steam".into(),
            external_id: "570".into(),
            region_country: "FR".into(),
            currency: "EUR".into(),
            current_price_minor: 500,
            regular_price_minor: Some(1_000),
            minor_unit_exponent: 2,
            checked_at,
            source: "official-store".into(),
            source_url: "https://store.steampowered.com/app/570/".into(),
        };
        let mut promotions = vec![
            make_promotion("active", now.clone(), utc_timestamp_at(now_seconds + 60)),
            make_promotion("expired", now.clone(), utc_timestamp_at(now_seconds - 1)),
            make_promotion(
                "stale",
                utc_timestamp_at(now_seconds - 48 * 60 * 60 - 1),
                utc_timestamp_at(now_seconds + 60),
            ),
            make_promotion(
                "future-check",
                utc_timestamp_at(now_seconds + 1),
                utc_timestamp_at(now_seconds + 60),
            ),
        ];
        let mut prices = vec![
            make_price("fresh", now.clone()),
            make_price("boundary", fresh_after.clone()),
            make_price("stale", utc_timestamp_at(now_seconds - 48 * 60 * 60 - 1)),
            make_price("future", utc_timestamp_at(now_seconds + 1)),
        ];

        filter_current_catalog_offers(&mut promotions, &mut prices, now_seconds);

        assert_eq!(
            promotions
                .iter()
                .map(|item| item.promotion_id.as_str())
                .collect::<Vec<_>>(),
            vec!["active"]
        );
        assert_eq!(
            prices
                .iter()
                .map(|item| item.price_id.as_str())
                .collect::<Vec<_>>(),
            vec!["fresh", "boundary"]
        );

        let zero_offset = make_promotion(
            "zero-offset",
            format!("{}+00:00", &now[..19]),
            format!("{}+00:00", &utc_timestamp_at(now_seconds + 60)[..19]),
        );
        assert!(promotion_is_current(&zero_offset, &now, &fresh_after));
    }

    #[test]
    fn search_index_promotions_apply_the_same_freshness_policy_as_details() {
        let now_seconds = 1_798_900_000;
        let now = utc_timestamp_at(now_seconds);
        let make_promotion = |id: &str, checked_at: String, valid_until: String| CatalogPromotion {
            promotion_id: id.into(),
            store: "steam".into(),
            external_id: "570".into(),
            current_price_minor: 500,
            regular_price_minor: 1_000,
            currency: "EUR".into(),
            valid_from: utc_timestamp_at(now_seconds - 60),
            valid_until,
            checked_at,
            source_url: "https://store.steampowered.com/app/570/".into(),
        };
        let make_price = |id: &str, checked_at: String| CatalogPrice {
            price_id: id.into(),
            store: "steam".into(),
            external_id: "570".into(),
            region_country: "FR".into(),
            currency: "EUR".into(),
            current_price_minor: 500,
            regular_price_minor: Some(1_000),
            minor_unit_exponent: 2,
            checked_at,
            source: "official-store-feed".into(),
            source_url: "https://store.steampowered.com/app/570/".into(),
        };
        let mut entries = vec![CatalogSearchEntry {
            amethys_id: 1,
            name: "Example".into(),
            slug: None,
            genres: Vec::new(),
            cover_url: None,
            promotions: vec![
                make_promotion("active", now.clone(), utc_timestamp_at(now_seconds + 60)),
                make_promotion("expired", now.clone(), utc_timestamp_at(now_seconds - 1)),
                make_promotion(
                    "stale",
                    utc_timestamp_at(now_seconds - 48 * 60 * 60 - 1),
                    utc_timestamp_at(now_seconds + 60),
                ),
                make_promotion(
                    "future-check",
                    utc_timestamp_at(now_seconds + 1),
                    utc_timestamp_at(now_seconds + 60),
                ),
            ],
            prices: vec![
                make_price("fresh", now.clone()),
                make_price("boundary", utc_timestamp_at(now_seconds - 48 * 60 * 60)),
                make_price("stale", utc_timestamp_at(now_seconds - 48 * 60 * 60 - 1)),
                make_price("future", utc_timestamp_at(now_seconds + 1)),
            ],
            stores: vec![CatalogStoreIdentity {
                store: "steam".into(),
                external_id: Some("570".into()),
                name: Some("Dota 2".into()),
                url: Some("https://store.steampowered.com/app/570/".into()),
            }],
        }];

        filter_current_search_offers(&mut entries, now_seconds);

        assert_eq!(
            entries[0]
                .promotions
                .iter()
                .map(|promotion| promotion.promotion_id.as_str())
                .collect::<Vec<_>>(),
            vec!["active"]
        );
        assert_eq!(
            entries[0]
                .prices
                .iter()
                .map(|price| price.price_id.as_str())
                .collect::<Vec<_>>(),
            vec!["fresh", "boundary"]
        );
    }

    #[test]
    fn search_and_recommendation_results_recheck_promotion_freshness() {
        let now_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let now = utc_timestamp_at(now_seconds);
        let make_promotion = |id: &str, checked_at: String, valid_until: String| CatalogPromotion {
            promotion_id: id.into(),
            store: "steam".into(),
            external_id: "570".into(),
            current_price_minor: 500,
            regular_price_minor: 1_000,
            currency: "EUR".into(),
            valid_from: utc_timestamp_at(now_seconds - 60),
            valid_until,
            checked_at,
            source_url: "https://store.steampowered.com/app/570/".into(),
        };
        let entries = vec![CatalogSearchEntry {
            amethys_id: 1,
            name: "Example".into(),
            slug: None,
            genres: vec!["Action".into()],
            cover_url: None,
            promotions: vec![
                make_promotion("active", now.clone(), utc_timestamp_at(now_seconds + 60)),
                make_promotion("expired", now.clone(), utc_timestamp_at(now_seconds - 1)),
                make_promotion(
                    "stale",
                    utc_timestamp_at(now_seconds - 48 * 60 * 60 - 1),
                    utc_timestamp_at(now_seconds + 60),
                ),
            ],
            prices: Vec::new(),
            stores: Vec::new(),
        }];
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-search-promotion-freshness-test"),
        )
        .unwrap();

        let search_results = client.search_cached(&entries, "Example", 10).unwrap();
        assert_eq!(search_results.len(), 1);
        assert_eq!(
            search_results[0]
                .promotions
                .iter()
                .map(|promotion| promotion.promotion_id.as_str())
                .collect::<Vec<_>>(),
            vec!["active"]
        );

        let recommendations = client
            .recommend_cached(&entries, &["Action".into()], &[], &[], 10)
            .unwrap();
        assert_eq!(recommendations.len(), 1);
        assert_eq!(
            recommendations[0]
                .promotions
                .iter()
                .map(|promotion| promotion.promotion_id.as_str())
                .collect::<Vec<_>>(),
            vec!["active"]
        );
    }

    #[test]
    fn promotion_freshness_uses_one_consistent_utc_window() {
        let promotion = CatalogPromotion {
            promotion_id: "sale-1".into(),
            store: "steam".into(),
            external_id: "123".into(),
            source_url: "https://store.steampowered.com/app/123".into(),
            currency: "EUR".into(),
            current_price_minor: 500,
            regular_price_minor: 1_000,
            valid_from: "2026-11-28T10:00:00Z".into(),
            valid_until: "2026-11-30T10:00:00Z".into(),
            checked_at: "2026-11-28T11:00:00Z".into(),
        };
        let now = "2026-11-28T12:00:00Z";
        let fresh_after = "2026-11-26T12:00:00Z";
        assert!(promotion_is_current(&promotion, now, fresh_after));

        let mut not_started = promotion.clone();
        not_started.valid_from = "2026-11-28T12:00:01Z".into();
        assert!(!promotion_is_current(&not_started, now, fresh_after));

        // A check made before the sale began does not prove that the sale
        // price is active, even when that check is still inside the freshness
        // window. The offer must be re-verified after its start time.
        let mut checked_before_start = promotion.clone();
        checked_before_start.valid_from = "2026-11-28T11:30:00Z".into();
        checked_before_start.checked_at = "2026-11-28T11:00:00Z".into();
        assert!(!promotion_is_current(
            &checked_before_start,
            now,
            fresh_after
        ));

        let mut expired = promotion.clone();
        expired.valid_until = now.to_owned();
        assert!(!promotion_is_current(&expired, now, fresh_after));

        let mut stale = promotion.clone();
        stale.checked_at = "2026-11-26T11:59:59Z".into();
        assert!(!promotion_is_current(&stale, now, fresh_after));

        let mut exactly_fresh = promotion.clone();
        exactly_fresh.valid_from = "2026-11-26T11:00:00Z".into();
        exactly_fresh.checked_at = fresh_after.to_owned();
        assert!(promotion_is_current(&exactly_fresh, now, fresh_after));

        let mut future_checked = promotion;
        future_checked.checked_at = "2026-11-28T12:00:01Z".into();
        assert!(!promotion_is_current(&future_checked, now, fresh_after));
    }

    #[test]
    fn detail_shard_cache_keys_use_the_complete_checksum() {
        let directory = tempfile::tempdir().unwrap();
        let first = format!("{}{}", "a".repeat(12), "b".repeat(52));
        let second = format!("{}{}", "a".repeat(12), "c".repeat(52));

        let first_path = detail_shard_cache_path(directory.path(), 42, &first);
        let second_path = detail_shard_cache_path(directory.path(), 42, &second);

        assert_ne!(
            first_path, second_path,
            "different shard checksums must never share a cache entry"
        );
        assert!(
            first_path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains(&first)
        );
    }

    #[test]
    fn cover_cache_key_changes_when_catalogue_artwork_source_changes() {
        let original = cover_cache_stem(42, "https://images.igdb.com/cover/original.jpg");
        let updated = cover_cache_stem(42, "https://images.igdb.com/cover/updated.jpg");
        assert_ne!(original, updated);
        assert!(original.starts_with("42-"));
        assert_eq!(
            original,
            cover_cache_stem(42, "https://images.igdb.com/cover/original.jpg")
        );
    }

    #[test]
    fn invalid_cache_cleanup_tolerates_a_file_removed_by_another_refresh() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("already-removed.cache");

        assert!(remove_invalid_cache_file(&missing).is_ok());
    }

    #[test]
    fn cover_cache_keys_include_the_complete_sha256_digest() {
        let first_url = "https://example.test/first-cover.jpg";
        let second_url = "https://example.test/second-cover.jpg";
        let first_key = cover_cache_stem(42, first_url);
        let second_key = cover_cache_stem(42, second_url);

        assert_ne!(first_key, second_key);
        assert_eq!(
            first_key,
            format!("42-{}", sha256_hex(first_url.as_bytes()))
        );
        assert_eq!(
            second_key,
            format!("42-{}", sha256_hex(second_url.as_bytes()))
        );
    }

    #[test]
    fn atomic_cache_write_replaces_existing_file_and_cleans_temporary_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cache.json");
        fs::write(&path, b"old cache").unwrap();

        atomic_write(&path, b"new cache").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"new cache");
        let files = fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(files, vec![std::ffi::OsString::from("cache.json")]);
    }

    #[test]
    fn provider_requires_https_and_normalizes_base_path() {
        assert!(StaticCatalogProvider::new("http://example.com/catalog").is_err());
        let provider = StaticCatalogProvider::new("https://example.com/catalog").unwrap();
        assert_eq!(provider.base_url().as_str(), "https://example.com/catalog/");
    }

    #[test]
    fn rejects_path_traversal_and_absolute_paths() {
        assert!(validate_relative_path("../secret").is_err());
        assert!(validate_relative_path("/manifest.json").is_err());
        assert!(validate_relative_path("shards/../../secret").is_err());
        assert!(validate_relative_path("shards/%2e%2e/secret").is_err());
        assert!(validate_relative_path("shards/%2E%2E/secret").is_err());
        assert!(validate_relative_path("shards/%2fsecret").is_err());
        assert!(validate_relative_path("shards//secret").is_err());
        assert!(validate_relative_path("shards/./secret").is_err());
        assert!(validate_relative_path("shards/file name.json").is_err());
        assert!(validate_relative_path("shards/file.json?download=1").is_err());
        assert!(validate_relative_path("shards/file.json#fragment").is_err());
        assert!(validate_relative_path("shards/000001.json.zst").is_ok());
        assert!(validate_relative_path("index/games-index.json.zst").is_ok());
    }

    #[test]
    fn catalogue_search_recognizes_gta_v_and_gta_5_aliases() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();
        let entry = |amethys_id, name: &str, slug: &str| CatalogSearchEntry {
            amethys_id,
            name: name.to_owned(),
            slug: Some(slug.to_owned()),
            genres: vec!["Action".to_owned()],
            cover_url: None,
            promotions: Vec::new(),
            prices: Vec::new(),
            stores: Vec::new(),
        };
        let entries = vec![
            entry(1, "Grand Theft Auto V", "grand-theft-auto-v"),
            entry(
                2,
                "Grand Theft Auto V Enhanced",
                "grand-theft-auto-v-enhanced",
            ),
            entry(3, "Grand Theft Auto IV", "grand-theft-auto-iv"),
            entry(
                4,
                "Grand Theft Auto: San Andreas",
                "grand-theft-auto-san-andreas",
            ),
        ];

        for query in ["GTA V", "gta v", "GTA 5", "gta 5"] {
            let results = client.search_cached(&entries, query, 10).unwrap();
            let ids = results
                .iter()
                .map(|game| game.amethys_id)
                .collect::<Vec<_>>();
            assert!(ids.contains(&1), "{query:?} must find Grand Theft Auto V");
            assert!(ids.contains(&2), "{query:?} must find the Enhanced edition");
            assert!(!ids.contains(&3), "{query:?} must not match GTA IV");
            assert!(!ids.contains(&4), "{query:?} must not match San Andreas");
        }

        let enhanced = client
            .search_cached(&entries, "GTA V Enhanced", 10)
            .unwrap();
        assert_eq!(enhanced.first().map(|game| game.amethys_id), Some(2));
    }

    #[test]
    fn filtered_catalogue_search_sorts_case_insensitively_with_stable_id_ties() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();
        let entry = |amethys_id, name: &str, genres: &[&str]| CatalogSearchEntry {
            amethys_id,
            name: name.to_owned(),
            slug: None,
            genres: genres.iter().map(|genre| (*genre).to_owned()).collect(),
            cover_url: None,
            promotions: Vec::new(),
            prices: Vec::new(),
            stores: Vec::new(),
        };
        let entries = vec![
            entry(9, "zeta", &["Action"]),
            entry(7, "alpha", &["Puzzle"]),
            entry(3, "Alpha", &["Puzzle"]),
            entry(5, "middle", &["Puzzle"]),
        ];

        let results = client
            .search_cached_filtered(&entries, "", Some("puzzle"), true, 10)
            .unwrap();

        assert_eq!(
            results
                .iter()
                .map(|game| game.amethys_id)
                .collect::<Vec<_>>(),
            vec![3, 7, 5]
        );
    }

    #[test]
    fn checksum_protected_catalogue_requires_identity_http_encoding() {
        assert!(is_identity_content_encoding("identity"));
        assert!(is_identity_content_encoding("IDENTITY"));
        assert!(is_identity_content_encoding(""));
        assert!(!is_identity_content_encoding("gzip"));
        assert!(!is_identity_content_encoding("br"));
    }

    #[test]
    fn manifest_schema_matches_published_catalogue_contract() {
        let manifest: CatalogManifest = serde_json::from_str(r#"{
            "manifest_schema_version":2,"catalog_schema_version":1,
            "catalog_version":"2026-11-24T13:00:00Z","generated_at":"2026-11-24T13:00:00Z",
            "source":"IGDB","platform":"windows-pc","game_count":1,"store_identity_count":1,
            "search_index":{"file":"index/games-index.json.zst","records":1,"compressed_size":10,
                "compressed_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "format":"json-array-zstd","record_fields":["amethys_id","name","slug"]},
            "shards":{"scheme":"amethys-id-range-v1","bucket_size":1000,
                "path_template":"shards/{bucket:06d}.json.zst","game_count":1,
                "files":[{"file":"shards/001000.json.zst","records":1,"compressed_size":10,
                    "compressed_sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "bucket":1000,"game_count":1}]},
            "metadata":{"genres":{"file":"metadata/genres.json","size":10,
                "sha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}}
        }"#).unwrap();
        validate_manifest(&manifest).unwrap();
        assert_eq!(manifest.game_count, 1);

        // Schema 1 remains readable for caches created by earlier launcher
        // versions. Schema 2 added source identities and schema 3 adds
        // verified store promotions; all three published formats are valid.
        let mut legacy_manifest = manifest.clone();
        legacy_manifest.manifest_schema_version = 1;
        validate_manifest(&legacy_manifest).unwrap();

        let mut promotion_manifest = manifest.clone();
        promotion_manifest.manifest_schema_version = 3;
        validate_manifest(&promotion_manifest).unwrap();

        let mut regional_price_manifest = manifest.clone();
        let version_prefix = format!(
            "versions/{}",
            catalog_version_path_segment(&regional_price_manifest.catalog_version).unwrap()
        );
        regional_price_manifest.catalog_schema_version = 6;
        regional_price_manifest.store_product_count = Some(1);
        regional_price_manifest.shards.path_template =
            format!("{version_prefix}/shards/{{bucket:06d}}.json.zst");
        regional_price_manifest.search_index.file =
            format!("{version_prefix}/index/games-index.json.zst");
        regional_price_manifest.metadata.genres.file =
            format!("{version_prefix}/metadata/genres.json");
        regional_price_manifest.shards.files[0].file =
            format!("{version_prefix}/shards/001000.json.zst");
        regional_price_manifest.price_count = 2;
        regional_price_manifest.fresh_price_count = 1;
        regional_price_manifest.price_freshness_window_seconds = Some(48 * 60 * 60);
        regional_price_manifest.latest_price_checked_at = Some("2026-11-24T12:00:00Z".into());
        regional_price_manifest.regional_prices_index = Some(CatalogPriceIndexDescriptor {
            file: CatalogFileDescriptor {
                file: format!("{version_prefix}/index/regional-prices-index.json.zst"),
                compressed_size: Some(10),
                compressed_sha256: Some("a".repeat(64)),
                sha256: Some("b".repeat(64)),
                size: Some(20),
                format: Some("json-array-zstd".into()),
            },
            records: 1,
        });
        validate_manifest(&regional_price_manifest).unwrap();

        let mut invalid_price_index = regional_price_manifest.clone();
        invalid_price_index
            .regional_prices_index
            .as_mut()
            .unwrap()
            .file
            .file = format!("{version_prefix}/index/unexpected.json.zst");
        assert!(validate_manifest(&invalid_price_index).is_err());

        let mut missing_freshness = regional_price_manifest.clone();
        missing_freshness.price_freshness_window_seconds = None;
        assert!(validate_manifest(&missing_freshness).is_err());

        let mut future_catalog_schema = manifest.clone();
        future_catalog_schema.catalog_schema_version = 7;
        assert!(validate_manifest(&future_catalog_schema).is_err());

        let mut future_manifest = manifest.clone();
        future_manifest.manifest_schema_version = 4;
        assert!(validate_manifest(&future_manifest).is_err());

        let mut malformed_generation_time = manifest;
        malformed_generation_time.generated_at = "yesterday".into();
        assert!(validate_manifest(&malformed_generation_time).is_err());
    }

    #[test]
    fn search_index_descriptor_checks_optional_uncompressed_size_and_hash() {
        let bytes =
            br#"[{"amethys_id":1001,"name":"One","slug":null,"genres":[],"cover_url":null}]"#;
        let descriptor = CatalogFileDescriptor {
            file: "index/games-index.json.zst".into(),
            compressed_size: Some(10),
            compressed_sha256: Some("a".repeat(64)),
            sha256: Some(sha256_hex(bytes)),
            size: Some(bytes.len() as u64),
            format: Some("json-array-zstd".into()),
        };
        assert!(verify_uncompressed_descriptor(&descriptor, bytes).is_ok());

        let mut bad_size = descriptor.clone();
        bad_size.size = Some(bytes.len() as u64 + 1);
        assert!(
            verify_uncompressed_descriptor(&bad_size, bytes)
                .unwrap_err()
                .to_string()
                .contains("size mismatch")
        );

        let mut bad_hash = descriptor;
        bad_hash.sha256 = Some("b".repeat(64));
        assert!(
            verify_uncompressed_descriptor(&bad_hash, bytes)
                .unwrap_err()
                .to_string()
                .contains("SHA-256 mismatch")
        );
    }

    #[test]
    fn manifest_rejects_invalid_search_format_and_genre_metadata_descriptors() {
        let json = r#"{
            "manifest_schema_version":2,"catalog_schema_version":1,
            "catalog_version":"2026-11-24T13:00:00Z","generated_at":"2026-11-24T13:00:00Z",
            "source":"Amethys","platform":"windows-pc","game_count":1,"store_identity_count":0,
            "search_index":{"file":"index/games-index.json.zst","compressed_size":10,
                "compressed_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "format":"json-array-zstd"},
            "shards":{"scheme":"amethys-id-range-v1","bucket_size":1000,
                "path_template":"shards/{bucket:06d}.json.zst","game_count":1,
                "files":[{"file":"shards/000001.json.zst","compressed_size":10,
                    "compressed_sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "bucket":1,"game_count":1}]},
            "metadata":{"genres":{"file":"metadata/genres.json","size":10,
                "sha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}}
        }"#;
        let manifest: CatalogManifest = serde_json::from_str(json).unwrap();
        assert!(validate_manifest(&manifest).is_ok());

        let mut bad_format = manifest.clone();
        bad_format.search_index.format = Some("html".into());
        assert!(validate_manifest(&bad_format).is_err());

        let mut bad_metadata_hash = manifest.clone();
        bad_metadata_hash.metadata.genres.sha256 = Some("not-a-sha256".into());
        assert!(validate_manifest(&bad_metadata_hash).is_err());

        let mut oversized_metadata = manifest;
        oversized_metadata.metadata.genres.size = Some(MAX_DECOMPRESSED_FILE_BYTES as u64 + 1);
        assert!(validate_manifest(&oversized_metadata).is_err());
    }

    #[test]
    fn cached_cover_rejects_oversized_and_invalid_files() {
        let directory = tempfile::tempdir().unwrap();
        let oversized = directory.path().join("oversized.jpg");
        fs::write(&oversized, vec![0u8; 9 * 1024 * 1024]).unwrap();

        assert!(
            load_cached_cover(&oversized, 8 * 1024 * 1024)
                .unwrap()
                .is_none()
        );
        assert!(!oversized.exists());

        let invalid = directory.path().join("invalid.png");
        fs::write(&invalid, b"not an image").unwrap();
        assert!(
            load_cached_cover(&invalid, 8 * 1024 * 1024)
                .unwrap()
                .is_none()
        );
        assert!(!invalid.exists());

        let valid = directory.path().join("valid.jpg");
        fs::write(&valid, [0xff, 0xd8, 0xff, 0x00]).unwrap();
        assert_eq!(
            load_cached_cover(&valid, 8 * 1024 * 1024).unwrap(),
            Some(vec![0xff, 0xd8, 0xff, 0x00])
        );
    }

    #[test]
    fn cached_files_are_read_with_a_hard_size_limit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("oversized-cache.json");
        fs::write(&path, b"12345").unwrap();

        assert!(
            read_bounded_cache(&path, 4, "test cache")
                .unwrap_err()
                .to_string()
                .contains("exceeds size limit")
        );
        assert_eq!(
            read_bounded_cache(&path, 5, "test cache").unwrap(),
            b"12345"
        );
    }

    #[test]
    fn invalid_cached_detail_shard_is_removed_for_online_recovery() {
        let directory = tempfile::tempdir().unwrap();
        let cache_path = directory.path().join("cached-shard.json");
        fs::write(
            &cache_path,
            r#"[
                {"amethys_id":1002,"name":"Second"},
                {"amethys_id":1001,"name":"First"}
            ]"#,
        )
        .unwrap();

        let cached = load_cached_detail_shard(&cache_path, 1, 1000, 2).unwrap();
        assert!(cached.is_none());
        assert!(!cache_path.exists());

        fs::write(&cache_path, b"not valid JSON").unwrap();
        let cached = load_cached_detail_shard(&cache_path, 1, 1000, 2).unwrap();
        assert!(cached.is_none());
        assert!(!cache_path.exists());
    }

    #[test]
    fn legacy_detail_records_without_company_credits_remain_compatible() {
        let detail: CatalogGameDetail =
            serde_json::from_str(r#"{"amethys_id":1001,"name":"Legacy game"}"#).unwrap();
        assert_eq!(detail.developer, None);
        assert_eq!(detail.publisher, None);
    }

    #[test]
    fn detail_shard_validation_checks_metadata_and_source_identities() {
        let valid = CatalogGameDetail {
            amethys_id: 1001,
            igdb_id: Some(77),
            name: "Valid game".into(),
            developer: Some("Example Studio".into()),
            publisher: Some("Example Publishing".into()),
            slug: Some("valid-game".into()),
            summary: Some("A short summary".into()),
            release_date: None,
            cover_url: None,
            promotions: Vec::new(),
            prices: Vec::new(),
            genres: vec!["Adventure".into()],
            source_ids: vec![CatalogSourceIdentity {
                source: "igdb".into(),
                external_id: "77".into(),
            }],
            stores: vec![CatalogStoreIdentity {
                store: "gog".into(),
                external_id: Some("12345".into()),
                name: Some("Valid game".into()),
                url: None,
            }],
        };
        assert!(validate_detail_shard(std::slice::from_ref(&valid), 1, 1000, 1).is_ok());

        let mut oversized_developer = valid.clone();
        oversized_developer.developer = Some("x".repeat(513));
        assert!(validate_detail_shard(&[oversized_developer], 1, 1000, 1).is_err());

        let mut oversized_publisher = valid.clone();
        oversized_publisher.publisher = Some("x".repeat(513));
        assert!(validate_detail_shard(&[oversized_publisher], 1, 1000, 1).is_err());

        // Search-index entries intentionally omit store identities, but detail
        // records must prove every promotion belongs to a known official store.
        let mut unlinked_promotion = valid.clone();
        unlinked_promotion.stores.clear();
        unlinked_promotion.promotions.push(CatalogPromotion {
            promotion_id: "steam-sale".into(),
            store: "steam".into(),
            external_id: "570".into(),
            current_price_minor: 500,
            regular_price_minor: 1_000,
            currency: "EUR".into(),
            valid_from: "2026-11-26T00:00:00Z".into(),
            valid_until: "2026-12-01T00:00:00Z".into(),
            checked_at: "2026-11-27T00:00:00Z".into(),
            source_url: "https://store.steampowered.com/app/570/".into(),
        });
        assert!(validate_detail_shard(&[unlinked_promotion], 1, 1000, 1).is_err());

        let mut linked_promotion = valid.clone();
        linked_promotion.promotions.push(CatalogPromotion {
            promotion_id: "steam-sale".into(),
            store: "steam".into(),
            external_id: "570".into(),
            current_price_minor: 500,
            regular_price_minor: 1_000,
            currency: "EUR".into(),
            valid_from: "2026-11-26T00:00:00Z".into(),
            valid_until: "2026-12-01T00:00:00Z".into(),
            checked_at: "2026-11-27T00:00:00Z".into(),
            source_url: "https://store.steampowered.com/app/570/".into(),
        });
        linked_promotion.stores = vec![CatalogStoreIdentity {
            store: "steam".into(),
            external_id: Some("570".into()),
            name: Some("Dota 2".into()),
            url: Some("https://store.steampowered.com/app/570/".into()),
        }];
        assert!(validate_detail_shard(&[linked_promotion], 1, 1000, 1).is_ok());

        let mut invalid_name = valid.clone();
        invalid_name.name = "  ".into();
        assert!(validate_detail_shard(&[invalid_name], 1, 1000, 1).is_err());

        let mut invalid_genre = valid.clone();
        invalid_genre.genres = vec!["".into()];
        assert!(validate_detail_shard(&[invalid_genre], 1, 1000, 1).is_err());

        let mut invalid_source = valid.clone();
        invalid_source
            .source_ids
            .push(invalid_source.source_ids[0].clone());
        assert!(validate_detail_shard(&[invalid_source], 1, 1000, 1).is_err());

        let mut invalid_store_domain = valid.clone();
        invalid_store_domain.stores[0].url = Some("https://attacker.example/game".into());
        assert!(validate_detail_shard(&[invalid_store_domain], 1, 1000, 1).is_err());

        let mut invalid_store_url = valid;
        invalid_store_url.stores[0].url = Some("x".repeat(2049));
        assert!(validate_detail_shard(&[invalid_store_url], 1, 1000, 1).is_err());
    }

    #[test]
    fn catalogue_redirects_must_stay_on_the_configured_https_origin() {
        let origin = Url::parse("https://catalog.example/base/").unwrap();
        for url in [
            "https://catalog.example/manifest.json",
            "https://catalog.example:443/manifest.json",
        ] {
            assert!(is_same_https_origin(&origin, &Url::parse(url).unwrap()));
        }
        for url in [
            "http://catalog.example/manifest.json",
            "https://other.example/manifest.json",
            "https://catalog.example:8443/manifest.json",
            "https://user@catalog.example/manifest.json",
        ] {
            assert!(
                !is_same_https_origin(&origin, &Url::parse(url).unwrap()),
                "accepted cross-origin redirect: {url}"
            );
        }
    }

    #[test]
    fn catalogue_urls_reject_unsafe_schemes_hosts_and_credentials() {
        for url in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "http://store.example/game",
            "https://user:password@store.example/game",
            "https://store.example:8443/game",
            "not a URL",
        ] {
            assert!(!is_valid_store_url(url), "accepted unsafe store URL: {url}");
        }
        assert!(is_valid_store_url("https://store.example/game"));

        for url in [
            "https://example.com/cover.jpg",
            "http://images.igdb.com/cover.jpg",
            "https://user@images.igdb.com/cover.jpg",
            "https://images.igdb.com:8443/cover.jpg",
            "javascript:alert(1)",
        ] {
            assert!(!is_valid_cover_url(url), "accepted unsafe cover URL: {url}");
        }
        assert!(is_valid_cover_url(
            "https://images.igdb.com/igdb/image/upload/t_cover_big/example.jpg"
        ));
    }

    #[test]
    fn detail_shard_rejects_mismatched_igdb_source_identity_and_zero_bucket_size() {
        let mut record: CatalogGameDetail = serde_json::from_str(
            r#"{"amethys_id":1001,"igdb_id":77,"name":"Valid game",
                "source_ids":[{"source":"igdb","external_id":"78"}]}"#,
        )
        .unwrap();
        assert!(validate_detail_shard(&[record.clone()], 1, 1000, 1).is_err());
        record.source_ids[0].external_id = "77".into();
        assert!(validate_detail_shard(&[record], 1, 0, 1).is_err());
    }

    #[test]
    fn detail_shard_validation_checks_bucket_and_record_count() {
        let record: CatalogGameDetail =
            serde_json::from_str(r#"{"amethys_id":1001,"name":"Valid game"}"#).unwrap();
        assert!(validate_detail_shard(std::slice::from_ref(&record), 1, 1000, 1).is_ok());
        assert!(validate_detail_shard(std::slice::from_ref(&record), 2, 1000, 1).is_err());
        assert!(validate_detail_shard(&[record], 1, 1000, 2).is_err());
    }

    #[test]
    fn cached_manifest_is_validated_before_offline_use() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();
        let manifest = r#"{
            "manifest_schema_version":2,"catalog_schema_version":1,
            "catalog_version":"2026-11-24T13:00:00Z","generated_at":"2026-11-24T13:00:00Z",
            "source":"Amethys","platform":"windows-pc","game_count":1,"store_identity_count":0,
            "search_index":{"file":"index/games-index.json.zst","records":1,"compressed_size":10,
                "compressed_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "format":"json-array-zstd","record_fields":["amethys_id","name","slug"]},
            "shards":{"scheme":"amethys-id-range-v1","bucket_size":1000,
                "path_template":"shards/{bucket:06d}.json.zst","game_count":1,
                "files":[{"file":"shards/001000.json.zst","records":1,"compressed_size":10,
                    "compressed_sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "bucket":1000,"game_count":1}]},
            "metadata":{"genres":{"file":"metadata/genres.json","size":10,
                "sha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}}
        }"#;
        let cache_path = directory.path().join("manifest.json");
        fs::write(&cache_path, manifest).unwrap();

        let cached = client.load_cached_manifest().unwrap();
        assert_eq!(cached.catalog_version, "2026-11-24T13:00:00Z");
        assert_eq!(cached.game_count, 1);

        fs::write(&cache_path, r#"{"catalog_version":"unvalidated"}"#).unwrap();
        assert!(client.load_cached_manifest().is_err());

        fs::write(&cache_path, vec![b'x'; MAX_MANIFEST_BYTES + 1]).unwrap();
        assert!(client.load_cached_manifest().is_err());
    }

    #[test]
    fn manifest_rejects_inconsistent_shard_counts_paths_and_sizes() {
        let json = r#"{
            "manifest_schema_version":2,"catalog_schema_version":1,
            "catalog_version":"2026-11-24T13:00:00Z","generated_at":"2026-11-24T13:00:00Z",
            "source":"Amethys","platform":"windows-pc","game_count":2,"store_identity_count":0,
            "search_index":{"file":"index/games-index.json.zst","compressed_size":10,
                "compressed_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
            "shards":{"scheme":"amethys-id-range-v1","bucket_size":1000,
                "path_template":"shards/{bucket:06d}.json.zst","game_count":2,
                "files":[{"file":"shards/000001.json.zst","records":2,"compressed_size":10,
                    "compressed_sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "bucket":1,"game_count":2}]},
            "metadata":{"genres":{"file":"metadata/genres.json"}}
        }"#;
        let manifest: CatalogManifest = serde_json::from_str(json).unwrap();
        assert!(validate_manifest(&manifest).is_ok());

        let mut current_schema = manifest.clone();
        current_schema.catalog_schema_version = 2;
        assert!(validate_manifest(&current_schema).is_ok());

        let mut schema_with_promotions = manifest.clone();
        schema_with_promotions.catalog_schema_version = 3;
        assert!(validate_manifest(&schema_with_promotions).is_ok());

        let mut current_schema = manifest.clone();
        current_schema.catalog_schema_version = 4;
        assert!(validate_manifest(&current_schema).is_ok());

        let mut schema_with_prices = manifest.clone();
        schema_with_prices.catalog_schema_version = 5;
        assert!(validate_manifest(&schema_with_prices).is_ok());

        let mut missing_storefront_count = manifest.clone();
        missing_storefront_count.catalog_schema_version = 6;
        assert!(validate_manifest(&missing_storefront_count).is_err());

        let mut storefront_schema = manifest.clone();
        storefront_schema.catalog_schema_version = 6;
        storefront_schema.store_product_count = Some(1);
        assert!(validate_manifest(&storefront_schema).is_ok());
        assert_eq!(search_index_expected_count(&storefront_schema), 1);

        let mut invalid_storefront_count = storefront_schema.clone();
        invalid_storefront_count.store_product_count = Some(3);
        assert!(validate_manifest(&invalid_storefront_count).is_err());

        let mut unsupported_schema = manifest.clone();
        unsupported_schema.catalog_schema_version = 7;
        assert!(validate_manifest(&unsupported_schema).is_err());

        let mut wrong_total = manifest.clone();
        wrong_total.shards.files[0].game_count = 1;
        assert!(validate_manifest(&wrong_total).is_err());

        let mut wrong_path = manifest.clone();
        wrong_path.shards.files[0].file = "shards/000002.json.zst".into();
        assert!(validate_manifest(&wrong_path).is_err());

        let mut oversized_shard = manifest.clone();
        oversized_shard.shards.files[0].compressed_size = MAX_COMPRESSED_FILE_BYTES as u64 + 1;
        assert!(validate_manifest(&oversized_shard).is_err());

        let mut duplicate_path = manifest.clone();
        duplicate_path.metadata.genres.file = "index/games-index.json.zst".into();
        assert!(validate_manifest(&duplicate_path).is_err());

        let mut immutable_generation = manifest.clone();
        let prefix = "versions/20261124T130000Z";
        immutable_generation.manifest_schema_version = 3;
        immutable_generation.search_index.file = format!("{prefix}/index/games-index.json.zst");
        immutable_generation.shards.path_template =
            format!("{prefix}/shards/{{bucket:06d}}.json.zst");
        immutable_generation.shards.files[0].file = format!("{prefix}/shards/000001.json.zst");
        immutable_generation.metadata.genres.file = format!("{prefix}/metadata/genres.json");
        assert!(validate_manifest(&immutable_generation).is_ok());

        let mut escaped_generation = immutable_generation.clone();
        escaped_generation.search_index.file =
            "versions/20261125T130000Z/index/games-index.json.zst".into();
        assert!(validate_manifest(&escaped_generation).is_err());
    }

    #[test]
    fn search_matches_normalized_titles_slugs_and_genres_with_relevance_order() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-catalog-search-ranking-test"),
        )
        .unwrap();
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 30,
                name: "A Game".into(),
                slug: Some("clair-obscur-expedition-33".into()),
                genres: vec!["RPG".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 20,
                name: "Clair Obscur: Expedition 33".into(),
                slug: Some("expedition-33".into()),
                genres: vec!["Adventure".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 10,
                name: "Another Title".into(),
                slug: None,
                genres: vec!["Action RPG".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];

        let title_results = client.search_cached(&entries, "clair obscur", 10).unwrap();
        assert_eq!(
            title_results
                .iter()
                .map(|entry| entry.amethys_id)
                .collect::<Vec<_>>(),
            vec![20, 30]
        );

        let slug_results = client.search_cached(&entries, "expedition 33", 10).unwrap();
        assert_eq!(
            slug_results
                .iter()
                .map(|entry| entry.amethys_id)
                .collect::<Vec<_>>(),
            vec![20, 30]
        );

        let genre_results = client.search_cached(&entries, "action", 10).unwrap();
        assert_eq!(
            genre_results
                .iter()
                .map(|entry| entry.amethys_id)
                .collect::<Vec<_>>(),
            vec![10]
        );

        // Terms may be entered in a different order and matched against
        // different parts of the canonical title/slug metadata.
        let reordered_results = client.search_cached(&entries, "33 expedition", 10).unwrap();
        assert_eq!(
            reordered_results
                .iter()
                .map(|entry| entry.amethys_id)
                .collect::<Vec<_>>(),
            vec![20, 30]
        );
        assert!(
            client
                .search_cached(&entries, "expedition missing", 10)
                .unwrap()
                .is_empty()
        );

        // Punctuation-only queries have no normalized form. They must not
        // match every genre through String::contains("").
        assert!(
            client
                .search_cached(&entries, "!!!", 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn short_search_tokens_match_whole_words_instead_of_arbitrary_substrings() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-catalog-short-token-search-test"),
        )
        .unwrap();
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 41,
                name: "The Last of Us Part II".into(),
                slug: Some("the-last-of-us-part-ii".into()),
                genres: vec!["Adventure".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 42,
                name: "The Artful Escape".into(),
                slug: Some("the-artful-escape".into()),
                genres: vec!["Adventure".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];

        let results = client.search_cached(&entries, "art", 10).unwrap();

        assert_eq!(
            results
                .iter()
                .map(|entry| entry.amethys_id)
                .collect::<Vec<_>>(),
            vec![42],
            "the token 'art' must not match only because it appears inside 'part'",
        );
    }

    #[test]
    fn search_recovers_single_typos_and_adjacent_transpositions_without_fuzzy_short_terms() {
        assert!(within_one_edit("cliar", "clair"));
        assert!(within_one_edit("expediton", "expedition"));
        assert!(within_one_edit("act", "art"));
        assert!(!fuzzy_token_matches("act", "art"));

        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-catalog-fuzzy-search-test"),
        )
        .unwrap();
        let entries = vec![CatalogSearchEntry {
            amethys_id: 33,
            name: "Clair Obscur: Expedition 33".into(),
            slug: Some("clair-obscur-expedition-33".into()),
            genres: vec!["RPG".into()],
            cover_url: None,
            promotions: Vec::new(),
            prices: Vec::new(),
            stores: Vec::new(),
        }];

        let results = client
            .search_cached(&entries, "cliar obscur expedition 33", 10)
            .unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].amethys_id, 33);
        assert!(
            client
                .search_cached(&entries, "act", 10)
                .unwrap()
                .is_empty(),
            "short tokens must remain exact to avoid noisy fuzzy matches",
        );
    }

    #[test]
    fn expired_index_generations_are_pruned_without_touching_the_active_one() {
        let directory = tempfile::tempdir().unwrap();
        let index_root = directory.path().join("index");
        let active = index_root.join("active").join("games-index.json");
        let stale = index_root.join("stale").join("games-index.json");
        let legacy = index_root.join("games-index.json");
        fs::create_dir_all(active.parent().unwrap()).unwrap();
        fs::create_dir_all(stale.parent().unwrap()).unwrap();
        fs::write(&active, b"active").unwrap();
        fs::write(&stale, b"stale").unwrap();
        fs::write(&legacy, b"legacy").unwrap();

        prune_cached_index_generations(directory.path(), &active, std::time::Duration::ZERO);

        assert!(
            active.is_file(),
            "the active manifest target must survive cleanup"
        );
        assert!(
            !stale.parent().unwrap().exists(),
            "expired generations should be removed"
        );
        assert!(
            legacy.is_file(),
            "legacy flat caches must remain available for fallback"
        );
    }

    #[test]
    fn cached_index_rejects_corrupt_or_unordered_entries() {
        let directory = tempfile::tempdir().unwrap();
        let index_dir = directory.path().join("index");
        fs::create_dir_all(&index_dir).unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();
        let cache_path = index_dir.join("games-index.json");

        fs::write(
            &cache_path,
            r#"[
                {"amethys_id":1002,"name":"Second","slug":null,"genres":[],"cover_url":null},
                {"amethys_id":1001,"name":"First","slug":null,"genres":[],"cover_url":null}
            ]"#,
        )
        .unwrap();
        assert!(client.load_cached_index().is_err());

        fs::write(&cache_path, r#"[{"amethys_id":0,"name":"Invalid"}]"#).unwrap();
        assert!(client.load_cached_index().is_err());

        fs::write(&cache_path, b"not json").unwrap();
        assert!(client.load_cached_index().is_err());
    }

    #[test]
    fn cached_index_keeps_previous_generation_when_new_sync_is_interrupted() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();
        let manifest: CatalogManifest = serde_json::from_str(
            r#"{
                "manifest_schema_version":2,"catalog_schema_version":1,
                "catalog_version":"2026-11-28T13:00:00Z","generated_at":"2026-11-28T13:00:00Z",
                "source":"Amethys","platform":"windows-pc","game_count":1,"store_identity_count":0,
                "search_index":{"file":"index/games-index.json.zst","compressed_size":10,
                    "compressed_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
                "shards":{"scheme":"amethys-id-range-v1","bucket_size":1000,
                    "path_template":"shards/{bucket:06d}.json.zst","game_count":1,
                    "files":[{"file":"shards/000001.json.zst","compressed_size":10,
                        "compressed_sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                        "bucket":1,"game_count":1}]},
                "metadata":{"genres":{"file":"metadata/genres.json","size":10,
                    "sha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}}
            }"#,
        )
        .unwrap();
        validate_manifest(&manifest).unwrap();

        let old_index = r#"[{"amethys_id":1001,"name":"Old catalogue","slug":null,"genres":[],"cover_url":null}]"#;
        let old_path = cached_index_path(directory.path(), &manifest).unwrap();
        fs::create_dir_all(old_path.parent().unwrap()).unwrap();
        fs::write(&old_path, old_index).unwrap();
        fs::write(
            directory.path().join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();

        // Simulate a process stopping after the next index was written but
        // before its manifest could become the active cache pointer.
        let mut next_manifest = manifest;
        next_manifest.catalog_version = "2026-11-29T13:00:00Z".into();
        next_manifest.generated_at = "2026-11-29T13:00:00Z".into();
        let next_path = cached_index_path(directory.path(), &next_manifest).unwrap();
        fs::create_dir_all(next_path.parent().unwrap()).unwrap();
        fs::write(
            next_path,
            r#"[{"amethys_id":1001,"name":"New catalogue","slug":null,"genres":[],"cover_url":null}]"#,
        )
        .unwrap();

        let loaded = client.load_cached_index().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "Old catalogue");
    }

    #[test]
    fn current_manifest_does_not_fall_back_to_an_unrelated_legacy_index() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();
        let legacy_index = directory.path().join("index").join("games-index.json");
        fs::create_dir_all(legacy_index.parent().unwrap()).unwrap();
        fs::write(
            &legacy_index,
            r#"[{"amethys_id":1001,"name":"Stale legacy catalogue","slug":null,"genres":[],"cover_url":null}]"#,
        )
        .unwrap();
        let manifest = serde_json::json!({
            "manifest_schema_version": 3,
            "catalog_schema_version": 1,
            "catalog_version": "v3",
            "generated_at": "2026-11-29T13:00:00Z",
            "source": "Amethys",
            "platform": "windows-pc",
            "game_count": 1,
            "store_identity_count": 0,
            "search_index": {
                "file": "index/games-index.json.zst",
                "compressed_size": 10,
                "compressed_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            },
            "shards": {
                "scheme": "amethys-id-range-v1",
                "bucket_size": 1000,
                "path_template": "shards/{bucket:06d}.json.zst",
                "game_count": 1,
                "files": [{
                    "file": "shards/000001.json.zst",
                    "compressed_size": 10,
                    "compressed_sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "bucket": 1,
                    "game_count": 1
                }]
            },
            "metadata": {
                "genres": {
                    "file": "metadata/genres.json",
                    "size": 10,
                    "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                }
            }
        });
        fs::write(
            directory.path().join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();

        let error = client.load_cached_index().unwrap_err();
        assert!(
            error
                .to_string()
                .contains("generation referenced by the manifest is missing")
        );
    }

    #[test]
    fn cached_index_rejects_manifest_count_mismatch() {
        let directory = tempfile::tempdir().unwrap();
        let index_dir = directory.path().join("index");
        fs::create_dir_all(&index_dir).unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();

        fs::write(
            index_dir.join("games-index.json"),
            r#"[{"amethys_id":1001,"name":"One","slug":null,"genres":[],"cover_url":null}]"#,
        )
        .unwrap();
        fs::write(
            directory.path().join("manifest.json"),
            r#"{
                "manifest_schema_version":2,"catalog_schema_version":1,
                "catalog_version":"v2","generated_at":"2026-11-24T13:00:00Z",
                "source":"Amethys","platform":"windows-pc","game_count":2,
                "store_identity_count":0,
                "search_index":{"file":"index/games-index.json.zst","compressed_size":10,
                    "compressed_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
                "shards":{"scheme":"amethys-id-range-v1","bucket_size":1000,
                    "path_template":"shards/{bucket:06d}.json.zst","game_count":2,
                    "files":[{"file":"shards/000001.json.zst","compressed_size":10,
                        "compressed_sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                        "bucket":1,"game_count":2}]},
                "metadata":{"genres":{"file":"metadata/genres.json","size":10,
                    "sha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}}
            }"#,
        )
        .unwrap();

        let error = client.load_cached_index().unwrap_err();
        assert!(error.to_string().contains("manifest declares 2"));
    }

    #[test]
    fn search_index_parser_accepts_legacy_genre_and_artwork_rows() {
        let entries = parse_search_index_rows(
            br#"[
                [1001, "Legacy", "legacy"],
                [1002, "Genre aware", null, ["Action", "RPG"]],
                [1003, "Artwork aware", "artwork-aware", ["Adventure"], " https://images.igdb.com/cover.jpg "]
            ]"#,
            3,
        )
        .unwrap();

        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].amethys_id, 1001);
        assert_eq!(entries[0].slug.as_deref(), Some("legacy"));
        assert!(entries[0].genres.is_empty());
        assert_eq!(entries[0].cover_url, None);
        assert_eq!(entries[1].slug, None);
        assert_eq!(entries[1].genres, vec!["Action", "RPG"]);
        assert_eq!(entries[1].cover_url, None);
        assert_eq!(entries[2].genres, vec!["Adventure"]);
        assert_eq!(
            entries[2].cover_url.as_deref(),
            Some("https://images.igdb.com/cover.jpg")
        );
    }

    #[test]
    fn regional_price_index_parser_requires_exact_store_identity_and_known_game() {
        let price = CatalogPrice {
            price_id: "steam-570-fr".into(),
            store: "steam".into(),
            external_id: "570".into(),
            region_country: "FR".into(),
            currency: "EUR".into(),
            current_price_minor: 1_299,
            regular_price_minor: Some(1_999),
            minor_unit_exponent: 2,
            checked_at: "2026-12-03T10:00:00Z".into(),
            source: "official-store-feed".into(),
            source_url: "https://store.steampowered.com/app/570/".into(),
        };
        let store = CatalogStoreIdentity {
            store: "steam".into(),
            external_id: Some("570".into()),
            name: Some("Dota 2".into()),
            url: Some("https://store.steampowered.com/app/570/".into()),
        };
        let row = serde_json::json!([1001, [price], [store]]);
        let bytes = serde_json::to_vec(&vec![row.clone()]).unwrap();
        let parsed = parse_regional_price_index_rows(&bytes, 1).unwrap();
        assert_eq!(parsed[0].0, 1001);
        assert_eq!(parsed[0].1[0].region_country, "FR");

        let mut invalid = row;
        invalid[2][0]["external_id"] = serde_json::json!("999");
        let bytes = serde_json::to_vec(&vec![invalid]).unwrap();
        assert!(parse_regional_price_index_rows(&bytes, 1).is_err());

        let mut entries = vec![CatalogSearchEntry {
            amethys_id: 1001,
            name: "Dota 2".into(),
            slug: Some("dota-2".into()),
            genres: vec!["MOBA".into()],
            cover_url: None,
            promotions: Vec::new(),
            prices: Vec::new(),
            stores: Vec::new(),
        }];
        merge_regional_price_rows(&mut entries, parsed).unwrap();
        assert_eq!(entries[0].prices.len(), 1);
        assert_eq!(entries[0].stores.len(), 1);

        let unknown = vec![(9999, entries[0].prices.clone(), entries[0].stores.clone())];
        assert!(merge_regional_price_rows(&mut entries, unknown).is_err());
    }

    #[test]
    fn search_index_parser_rejects_nul_characters_in_text_fields() {
        for row in [
            r#"[[1001, "Game\u0000Name", null]]"#,
            r#"[[1001, "Game", "bad\u0000slug"]]"#,
            r#"[[1001, "Game", null, ["bad\u0000genre"]]]"#,
            r#"[[1001, "Game", null, [], "https://images.igdb.com/cover\u0000.jpg"]]"#,
        ] {
            assert!(
                parse_search_index_rows(row.as_bytes(), 1).is_err(),
                "accepted malformed row: {row}"
            );
        }
    }

    #[test]
    fn search_index_parser_rejects_fields_outside_cache_limits() {
        let oversized_slug = format!(r#"[[1001, "Game", "{}"]]"#, "s".repeat(513));
        assert!(parse_search_index_rows(oversized_slug.as_bytes(), 1).is_err());

        let empty_genre = br#"[[1001, "Game", null, [" "]]]"#;
        assert!(parse_search_index_rows(empty_genre, 1).is_err());

        let too_many_genres = serde_json::to_vec(&vec![vec![
            serde_json::json!(1001),
            serde_json::json!("Game"),
            serde_json::Value::Null,
            serde_json::Value::Array(
                (0..129)
                    .map(|index| serde_json::json!(format!("Genre {index}")))
                    .collect(),
            ),
        ]])
        .unwrap();
        assert!(parse_search_index_rows(&too_many_genres, 1).is_err());

        let oversized_cover_url = format!("https://images.igdb.com/{}", "c".repeat(2048));
        let oversized_cover = format!(r#"[[1001, "Game", null, [], "{oversized_cover_url}"]]"#);
        assert!(parse_search_index_rows(oversized_cover.as_bytes(), 1).is_err());
    }

    #[test]
    fn search_index_parser_rejects_malformed_rows_and_count_mismatches() {
        let invalid_rows: &[&[u8]] = &[
            br#"[[1001, "Missing fields"]]"#,
            br#"[[1001, "Bad genres", "bad-genres", "Action"]]"#,
            br#"[[1001, "Bad genre value", "bad-genre-value", ["Action", 7]]]"#,
            br#"[[1001, "Bad cover", "bad-cover", [], 42]]"#,
            br#"[[1002, "Out of order", null], [1001, "Earlier", null]]"#,
            br#"[[0, "Zero ID", null]]"#,
        ];
        for rows in invalid_rows {
            assert!(parse_search_index_rows(rows, 1).is_err());
        }

        assert!(parse_search_index_rows(br#"[[1001, "One", null]]"#, 2).is_err());
        assert!(parse_search_index_rows(br#"[{"id":1001}]"#, 1).is_err());
    }

    #[test]
    fn recommendations_prioritize_library_genres_and_exclude_owned_games() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-recommendation-test"),
        )
        .unwrap();
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 1,
                name: "Owned".into(),
                slug: None,
                genres: vec!["Action".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 2,
                name: "Puzzle".into(),
                slug: None,
                genres: vec!["Puzzle".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 3,
                name: "Action Adventure".into(),
                slug: None,
                genres: vec!["Action".into(), "Adventure".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];
        let results = client
            .recommend_cached(
                &entries,
                &["Action".into(), "Adventure".into()],
                &[1],
                &["Owned".into()],
                10,
            )
            .unwrap();
        assert_eq!(
            results
                .iter()
                .map(|game| game.amethys_id)
                .collect::<Vec<_>>(),
            vec![3]
        );
    }

    #[test]
    fn recommendation_merges_local_and_catalogue_genres_without_double_counting() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-local-catalogue-genre-merge-test"),
        )
        .unwrap();
        let entry = |id, name: &str, genres: &[&str]| CatalogSearchEntry {
            amethys_id: id,
            name: name.to_owned(),
            slug: None,
            genres: genres.iter().map(|genre| (*genre).to_owned()).collect(),
            cover_url: None,
            promotions: Vec::new(),
            prices: Vec::new(),
            stores: Vec::new(),
        };
        let entries = vec![
            entry(1, "Owned", &["Action"]),
            entry(2, "Aardvark Adventure", &["Adventure"]),
            entry(3, "Zulu Action", &["Action"]),
        ];
        let results = client
            .recommend_cached(
                &entries,
                &["Action".into(), "Adventure".into()],
                &[1],
                &[],
                10,
            )
            .unwrap();
        assert_eq!(
            results
                .iter()
                .map(|game| game.amethys_id)
                .collect::<Vec<_>>(),
            vec![2, 3],
            "catalogue metadata for an owned game must not double its locally assigned genre weight",
        );
    }

    #[test]
    fn recommendation_counts_each_owned_genre_once_despite_duplicate_metadata() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-deduplicated-owned-genres-test"),
        )
        .unwrap();
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 1,
                name: "Owned".into(),
                slug: None,
                genres: vec![
                    "RPG".into(),
                    "rpg".into(),
                    " RPG ".into(),
                    "Adventure".into(),
                ],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 2,
                name: "Alpha Adventure".into(),
                slug: None,
                genres: vec!["Adventure".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 3,
                name: "Zulu RPG".into(),
                slug: None,
                genres: vec!["RPG".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];

        let results = client
            .recommend_cached(&entries, &[], &[1], &[], 10)
            .unwrap();

        assert_eq!(
            results
                .iter()
                .map(|game| game.amethys_id)
                .collect::<Vec<_>>(),
            vec![2, 3],
            "duplicate genre tags must not make RPG outweigh Adventure"
        );
    }

    #[test]
    fn recommendation_reasons_only_include_genres_that_contributed_to_score() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-recommendation-reasons-test"),
        )
        .unwrap();
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 1,
                name: "Owned RPG".into(),
                slug: None,
                genres: vec!["RPG".into(), "Adventure".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 2,
                name: "Adventure Quest".into(),
                slug: None,
                genres: vec!["Adventure".into(), "Strategy".into(), " adventure ".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 3,
                name: "RPG Tactics".into(),
                slug: None,
                genres: vec!["RPG".into(), "Strategy".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];

        let results = client
            .recommend_cached_with_reasons(&entries, &[], &[1], &[], 10)
            .unwrap();

        assert_eq!(
            results
                .iter()
                .map(|(game, _)| game.amethys_id)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        assert_eq!(results[0].1, vec!["Adventure"]);
        assert_eq!(results[1].1, vec!["RPG"]);
    }

    #[test]
    fn recommendation_genres_match_across_punctuation_and_spacing_variants() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-normalized-genres-test"),
        )
        .unwrap();
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 1,
                name: "Owned".into(),
                slug: None,
                genres: vec!["Sci-Fi".into(), "sci fi".into(), "Action RPG".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 2,
                name: "Alpha Space".into(),
                slug: None,
                genres: vec!["SCI FI".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 3,
                name: "Beta Tactics".into(),
                slug: None,
                genres: vec!["Action-RPG".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];

        let results = client
            .recommend_cached_with_reasons(&entries, &[], &[1], &[], 10)
            .unwrap();

        assert_eq!(
            results
                .iter()
                .map(|(game, _)| game.amethys_id)
                .collect::<Vec<_>>(),
            vec![2, 3],
            "genre punctuation variants must contribute the same single ownership signal",
        );
        assert_eq!(results[0].1, vec!["SCI FI"]);
        assert_eq!(results[1].1, vec!["Action-RPG"]);
    }

    #[test]
    fn recommendation_does_not_return_zero_score_discovery_results() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-zero-score-recommendation-test"),
        )
        .unwrap();
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 1,
                name: "Owned".into(),
                slug: None,
                genres: vec!["Puzzle".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 2,
                name: "Unrelated RPG".into(),
                slug: None,
                genres: vec!["RPG".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];

        let results = client
            .recommend_cached(&entries, &[], &[1], &["Owned".into()], 10)
            .unwrap();

        assert!(results.is_empty());
    }

    #[test]
    fn recommendation_matches_owned_titles_ignoring_punctuation_and_case() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-normalized-recommendation-test"),
        )
        .unwrap();
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 10,
                name: "Clair-Obscur Expedition 33".into(),
                slug: None,
                genres: vec!["RPG".into(), "Adventure".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 11,
                name: "Another RPG".into(),
                slug: None,
                genres: vec!["RPG".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 12,
                name: "Puzzle World".into(),
                slug: None,
                genres: vec!["Puzzle".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];
        let results = client
            .recommend_cached(
                &entries,
                &[],
                &[],
                &["clair obscur: expedition 33".into()],
                10,
            )
            .unwrap();
        assert_eq!(
            results
                .iter()
                .map(|game| game.amethys_id)
                .collect::<Vec<_>>(),
            vec![11],
        );
    }

    #[test]
    fn recommendation_matches_gta_v_abbreviations_without_matching_the_whole_franchise() {
        assert!(is_owned_title_variant("Grand Theft Auto V", "GTA V"));
        assert!(is_owned_title_variant("Grand Theft Auto V", "GTA 5"));
        assert!(is_owned_title_variant("GTA V", "Grand Theft Auto 5"));
        assert!(!is_owned_title_variant("GTA Online", "GTA V"));
        assert!(!is_owned_title_variant("GTA IV", "GTA V"));
        assert!(!is_owned_title_variant("Grand Theft Auto V", "GTA"));
    }

    #[test]
    fn recommendation_owned_title_matching_ignores_latin_diacritics() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-accented-owned-title-test"),
        )
        .unwrap();
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 20,
                name: "Pokémon Écarlate".into(),
                slug: None,
                genres: vec!["RPG".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 21,
                name: "Another RPG".into(),
                slug: None,
                genres: vec!["RPG".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];

        let results = client
            .recommend_cached(&entries, &[], &[], &["Pokemon Ecarlate".into()], 10)
            .unwrap();
        assert_eq!(
            results
                .iter()
                .map(|game| game.amethys_id)
                .collect::<Vec<_>>(),
            vec![21],
        );
    }

    #[test]
    fn recommendation_excludes_numbered_title_variants_without_hiding_franchise_neighbors() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-recommendation-title-variants-test"),
        )
        .unwrap();
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 1,
                name: "The Witcher 3: Wild Hunt".into(),
                slug: None,
                genres: vec!["RPG".into(), "Adventure".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 2,
                name: "The Witcher 3: Complete Edition".into(),
                slug: None,
                genres: vec!["RPG".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 3,
                name: "Star Wars Jedi: Survivor".into(),
                slug: None,
                genres: vec!["Action".into(), "Adventure".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];

        let results = client
            .recommend_cached(&entries, &[], &[], &["The Witcher 3".into()], 10)
            .unwrap();

        assert_eq!(
            results
                .iter()
                .map(|game| game.amethys_id)
                .collect::<Vec<_>>(),
            vec![3],
            "numbered editions of an owned title are excluded, but a related franchise name is not enough to hide another game",
        );
    }

    #[test]
    fn master_catalogue_details_do_not_require_an_igdb_identity() {
        let detail: CatalogGameDetail = serde_json::from_str(
            r#"{
                "amethys_id": 1001,
                "name": "Provider-independent game",
                "slug": "provider-independent-game",
                "summary": null,
                "release_date": null,
                "cover_url": null,
                "genres": ["Adventure"],
                "stores": []
            }"#,
        )
        .unwrap();

        assert_eq!(detail.amethys_id, 1001);
        assert_eq!(detail.igdb_id, None);
        assert!(detail.stores.is_empty());
    }

    #[test]
    fn cover_image_signature_accepts_only_jpeg_and_png() {
        assert_eq!(image_extension(&[0xff, 0xd8, 0xff, 0x00]), Some("jpg"));
        assert_eq!(image_extension(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(image_extension(b"<html>not an image</html>"), None);
        assert_eq!(image_extension(&[]), None);
    }

    #[tokio::test]
    async fn cover_cache_rejects_untrusted_hosts_before_network_access() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();

        let error = client
            .cache_cover(1001, "https://attacker.example/cover.jpg")
            .await
            .unwrap_err();
        assert!(matches!(error, RemoteCatalogError::InvalidUrl(_)));

        let error = client
            .cache_cover(1001, "http://images.igdb.com/cover.jpg")
            .await
            .unwrap_err();
        assert!(matches!(error, RemoteCatalogError::InvalidUrl(_)));
    }

    #[tokio::test]
    async fn cover_cache_reuses_a_valid_cached_png_without_network_access() {
        let directory = tempfile::tempdir().unwrap();
        let cover_dir = directory.path().join("covers");
        std::fs::create_dir_all(&cover_dir).unwrap();
        let cover_url = "https://images.igdb.com/igdb/image/upload/t_cover_big/test.jpg";
        let cache_stem = cover_cache_stem(1001, cover_url);
        let cached = cover_dir.join(format!("{cache_stem}.png"));
        std::fs::write(&cached, b"\x89PNG\r\n\x1a\nvalid-test-image").unwrap();
        let stale_jpeg = cover_dir.join(format!("{cache_stem}.jpg"));
        std::fs::write(&stale_jpeg, b"not a JPEG").unwrap();

        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();

        let result = client.cache_cover(1001, cover_url).await.unwrap();

        assert_eq!(result.as_deref(), Some(cached.as_path()));
        assert!(!stale_jpeg.exists());
    }

    #[test]
    fn multi_term_search_prefers_canonical_title_over_slug_and_genre_matches() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 20,
                name: "Clair Obscur: Expedition 33".into(),
                slug: Some("clair-obscur-expedition-33".into()),
                genres: vec!["RPG".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 30,
                name: "A Game".into(),
                slug: Some("expedition-33".into()),
                genres: vec!["Adventure".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 40,
                name: "Another Game".into(),
                slug: Some("another-game".into()),
                genres: vec!["Expedition 33".into()],
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];

        let results = client.search_cached(&entries, "33 expedition", 10).unwrap();

        assert_eq!(
            results
                .iter()
                .map(|entry| entry.amethys_id)
                .collect::<Vec<_>>(),
            vec![20, 30, 40]
        );
    }

    #[test]
    fn multi_term_search_is_case_and_punctuation_insensitive() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();
        let entries = vec![CatalogSearchEntry {
            amethys_id: 1,
            name: "Clair Obscur: Expedition 33".into(),
            slug: None,
            genres: Vec::new(),
            cover_url: None,
            promotions: Vec::new(),
            prices: Vec::new(),
            stores: Vec::new(),
        }];

        let results = client
            .search_cached(&entries, "EXPEDITION: 33", 10)
            .unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].amethys_id, 1);
    }

    #[test]
    fn filtered_search_checks_genres_before_applying_the_visible_result_limit() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();
        let entries = (1..=501)
            .map(|id| CatalogSearchEntry {
                amethys_id: id,
                name: format!("Game {id:03}"),
                slug: None,
                genres: if id == 501 {
                    vec!["Action".into()]
                } else {
                    vec!["Adventure".into()]
                },
                cover_url: None,
                promotions: Vec::new(),
                prices: Vec::new(),
                stores: Vec::new(),
            })
            .collect::<Vec<_>>();

        // The matching Action game sorts after the first 500 unfiltered rows.
        assert_eq!(
            client.search_cached(&entries, "game", 500).unwrap().len(),
            500
        );
        let filtered = client
            .search_cached_filtered(&entries, "game", Some(" action "), false, 20)
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].amethys_id, 501);

        let sorted = client
            .search_cached_filtered(&entries, "game", None, true, 3)
            .unwrap();
        assert_eq!(
            sorted
                .iter()
                .map(|entry| entry.amethys_id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert!(
            client
                .search_cached_filtered(&entries, "game", Some(" "), false, 10)
                .is_err()
        );
    }

    #[test]
    fn search_and_recommendation_limits_support_store_pagination() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();
        let entries = Vec::new();

        assert!(
            client
                .search_cached(&entries, "", MAX_SEARCH_RESULTS)
                .is_ok()
        );
        assert!(
            client
                .search_cached(&entries, "", MAX_SEARCH_RESULTS + 1)
                .is_err()
        );
        assert!(
            client
                .recommend_cached_with_reasons(&entries, &[], &[], &[], MAX_SEARCH_RESULTS)
                .is_ok()
        );
        assert!(
            client
                .recommend_cached_with_reasons(&entries, &[], &[], &[], MAX_SEARCH_RESULTS + 1)
                .is_err()
        );
    }

    #[test]
    fn immutable_catalogue_version_paths_are_url_safe_and_canonical() {
        assert_eq!(
            catalog_version_path_segment("2026-12-02T16:18:00Z").as_deref(),
            Some("20261202T161800Z"),
        );
        assert!(catalog_version_path_segment("../2026-12-02T16:18:00Z").is_none());
        assert!(catalog_version_path_segment("not-a-timestamp").is_none());
    }

    #[test]
    fn rejects_non_sha256_hashes() {
        assert!(!valid_sha256("not-a-hash"));
        assert!(valid_sha256(&"a".repeat(64)));
    }
    #[test]
    fn promotion_search_filters_expired_and_stale_offers() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-promotion-filter-test"),
        )
        .unwrap();
        let now_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let now = utc_timestamp_at(now_seconds);
        let fresh_after = utc_timestamp_at(now_seconds.saturating_sub(48 * 60 * 60));
        let active = CatalogPromotion {
            promotion_id: "steam-570-sale".into(),
            store: "steam".into(),
            external_id: "570".into(),
            current_price_minor: 500,
            regular_price_minor: 1000,
            currency: "EUR".into(),
            valid_from: utc_timestamp_at(now_seconds.saturating_sub(60)),
            valid_until: utc_timestamp_at(now_seconds + 3600),
            checked_at: now.clone(),
            source_url: "https://store.steampowered.com/app/570/".into(),
        };
        let mut expired = active.clone();
        expired.promotion_id = "expired".into();
        expired.valid_until = utc_timestamp_at(now_seconds.saturating_sub(1));
        let mut stale = active.clone();
        stale.promotion_id = "stale".into();
        stale.checked_at = utc_timestamp_at(now_seconds.saturating_sub(72 * 60 * 60));
        let entries = vec![
            CatalogSearchEntry {
                amethys_id: 1,
                name: "Current offer".into(),
                slug: None,
                genres: Vec::new(),
                cover_url: None,
                promotions: vec![active],
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 2,
                name: "Expired offer".into(),
                slug: None,
                genres: Vec::new(),
                cover_url: None,
                promotions: vec![expired],
                prices: Vec::new(),
                stores: Vec::new(),
            },
            CatalogSearchEntry {
                amethys_id: 3,
                name: "Stale offer".into(),
                slug: None,
                genres: Vec::new(),
                cover_url: None,
                promotions: vec![stale],
                prices: Vec::new(),
                stores: Vec::new(),
            },
        ];
        let results = client
            .search_promotions_cached_at(&entries, 20, now_seconds)
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].amethys_id, 1);
        assert!(results[0].promotions[0].checked_at >= fresh_after);
    }

    #[test]
    fn promotion_search_prioritizes_best_discount_then_expiry() {
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            std::env::temp_dir().join("amethys-promotion-ranking-test"),
        )
        .unwrap();
        let now_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let now = utc_timestamp_at(now_seconds);
        let make_promotion =
            |id: &str, current: u64, regular: u64, expires_in: u64| CatalogPromotion {
                promotion_id: id.into(),
                store: "steam".into(),
                external_id: id.into(),
                current_price_minor: current,
                regular_price_minor: regular,
                currency: "EUR".into(),
                valid_from: utc_timestamp_at(now_seconds.saturating_sub(60)),
                valid_until: utc_timestamp_at(now_seconds + expires_in),
                checked_at: now.clone(),
                source_url: format!("https://store.steampowered.com/app/{id}/"),
            };
        let entry = |id, name: &str, promotions| CatalogSearchEntry {
            amethys_id: id,
            name: name.into(),
            slug: None,
            genres: Vec::new(),
            cover_url: None,
            promotions,
            prices: Vec::new(),
            stores: Vec::new(),
        };
        let entries = vec![
            entry(
                1,
                "Small discount",
                vec![make_promotion("small", 900, 1_000, 600)],
            ),
            entry(
                2,
                "Best discount",
                vec![
                    make_promotion("moderate", 750, 1_000, 900),
                    make_promotion("best", 200, 1_000, 3_600),
                ],
            ),
            entry(
                3,
                "Middle discount",
                vec![make_promotion("middle", 500, 1_000, 1_800)],
            ),
        ];

        let results = client.search_promotions_cached(&entries, 10).unwrap();

        assert_eq!(
            results
                .iter()
                .map(|game| game.amethys_id)
                .collect::<Vec<_>>(),
            vec![2, 3, 1],
            "offers should be ranked by discount size, not merely by their expiry time",
        );
        assert_eq!(results[0].promotions[0].promotion_id, "best");
        assert_eq!(
            promotion_discount_basis_points(&results[0].promotions[0]),
            8_000,
        );
    }

    #[test]
    fn promotion_validation_requires_matching_official_store_identity() {
        let promotion = CatalogPromotion {
            promotion_id: "steam-570-sale".into(),
            store: "steam".into(),
            external_id: "570".into(),
            current_price_minor: 500,
            regular_price_minor: 1000,
            currency: "EUR".into(),
            valid_from: "2026-11-26T00:00:00Z".into(),
            valid_until: "2026-12-01T00:00:00Z".into(),
            checked_at: "2026-11-27T00:00:00Z".into(),
            source_url: "https://store.steampowered.com/app/570/".into(),
        };
        let store = CatalogStoreIdentity {
            store: "steam".into(),
            external_id: Some("570".into()),
            name: Some("Example".into()),
            url: Some(promotion.source_url.clone()),
        };
        assert!(
            validate_promotion_records(
                std::slice::from_ref(&promotion),
                std::slice::from_ref(&store)
            )
            .is_ok()
        );
        let mut unknown_currency = promotion.clone();
        unknown_currency.currency = "ZZZ".into();
        assert!(
            validate_promotion_records(&[unknown_currency], std::slice::from_ref(&store)).is_err()
        );
        let mut lowercase_currency = promotion.clone();
        lowercase_currency.currency = "eur".into();
        assert!(
            validate_promotion_records(&[lowercase_currency], std::slice::from_ref(&store))
                .is_err()
        );
        let mismatched = CatalogStoreIdentity {
            store: "steam".into(),
            external_id: Some("999".into()),
            name: Some("Example".into()),
            url: Some(promotion.source_url.clone()),
        };
        assert!(validate_promotion_records(&[promotion], &[mismatched]).is_err());
    }
    #[test]
    fn promotion_search_enforces_exact_freshness_and_time_window_boundaries() {
        let directory = tempfile::tempdir().unwrap();
        let client = RemoteCatalogClient::new(
            StaticCatalogProvider::new("https://example.com/catalog").unwrap(),
            directory.path(),
        )
        .unwrap();
        let now_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let now = utc_timestamp_at(now_seconds);
        let fresh_after = utc_timestamp_at(now_seconds.saturating_sub(48 * 60 * 60));
        let make = |id: &str| CatalogPromotion {
            promotion_id: id.into(),
            store: "steam".into(),
            external_id: "570".into(),
            current_price_minor: 500,
            regular_price_minor: 1_000,
            currency: "EUR".into(),
            valid_from: utc_timestamp_at(now_seconds.saturating_sub(60)),
            valid_until: utc_timestamp_at(now_seconds + 3_600),
            checked_at: now.clone(),
            source_url: "https://store.steampowered.com/app/570/".into(),
        };
        let mut exact_boundary = make("exact-boundary");
        // The source check must also be at or after the promotion start.
        // Set both to the same instant so this case isolates the inclusive
        // 48-hour freshness boundary rather than violating that requirement.
        exact_boundary.valid_from = fresh_after.clone();
        exact_boundary.checked_at = fresh_after.clone();
        let mut stale_by_one_second = make("stale-by-one-second");
        stale_by_one_second.checked_at =
            utc_timestamp_at(now_seconds.saturating_sub(48 * 60 * 60 + 1));
        let mut future_checked = make("future-checked");
        future_checked.checked_at = utc_timestamp_at(now_seconds + 1);
        let mut not_started = make("not-started");
        not_started.valid_from = utc_timestamp_at(now_seconds + 60);
        let mut expires_now = make("expires-now");
        expires_now.valid_until = now.clone();

        let entries = [
            exact_boundary,
            stale_by_one_second,
            future_checked,
            not_started,
            expires_now,
        ]
        .into_iter()
        .enumerate()
        .map(|(index, promotion)| CatalogSearchEntry {
            amethys_id: index as u64 + 1,
            name: promotion.promotion_id.clone(),
            slug: None,
            genres: Vec::new(),
            cover_url: None,
            promotions: vec![promotion],
            prices: Vec::new(),
            stores: Vec::new(),
        })
        .collect::<Vec<_>>();

        let results = client
            .search_promotions_cached_at(&entries, 20, now_seconds)
            .unwrap();
        assert_eq!(
            results
                .iter()
                .map(|entry| entry.amethys_id)
                .collect::<Vec<_>>(),
            vec![1],
            "the exact 48-hour freshness boundary is inclusive; stale, future-checked, not-yet-started and just-expired offers are excluded",
        );
    }
    #[test]
    fn uncompressed_index_size_error_reports_expected_and_received_bytes() {
        let descriptor = CatalogFileDescriptor {
            file: "versions/20261203T000000Z/index/games-index.json.zst".into(),
            compressed_size: Some(1),
            compressed_sha256: Some("a".repeat(64)),
            sha256: None,
            size: Some(8),
            format: Some("json-array-zstd".into()),
        };
        let error = verify_uncompressed_descriptor(&descriptor, b"test").unwrap_err();
        let message = error.to_string();

        assert!(message.contains("expected 8"));
        assert!(message.contains("received 4 bytes"));
    }

    #[test]
    fn uncompressed_index_checksum_error_reports_hashes_and_file_context() {
        let descriptor = CatalogFileDescriptor {
            file: "versions/20261203T000000Z/index/games-index.json.zst".into(),
            compressed_size: Some(1),
            compressed_sha256: Some("a".repeat(64)),
            sha256: Some("b".repeat(64)),
            size: Some(4),
            format: Some("json-array-zstd".into()),
        };
        let error = verify_uncompressed_descriptor(&descriptor, b"test").unwrap_err();
        let error = with_catalog_file_context(error, "2026-12-03T00:00:00Z", &descriptor.file);
        let message = error.to_string();

        assert!(message.contains(&"b".repeat(64)));
        assert!(message.contains(&sha256_hex(b"test")));
        assert!(message.contains("4 bytes"));
        assert!(message.contains("2026-12-03T00:00:00Z"));
        assert!(message.contains(&descriptor.file));
    }
}
