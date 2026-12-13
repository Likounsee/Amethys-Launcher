use amethys_events::EventBus;
use amethys_ipc::{
    IpcCatalogGameDetail, IpcCatalogPrice, IpcCatalogPromotion, IpcCatalogSearchEntry,
    IpcCatalogSourceIdentity, IpcCatalogStoreIdentity, IpcCommand, IpcCoreStatus, IpcEnvelope,
    IpcGameEntry, IpcGameSessionEvent, IpcOwnedGameEntry, IpcRemoteError, IpcRequest, IpcResponse,
    IpcResponsePayload, read_envelope, transport::IpcListener, write_message,
};
use amethys_runtime::{CoreRuntime, RuntimeState};
use amethys_storage::{ActiveGameSession, Database, GameEntry, SessionOutbox};
use sysinfo::{Pid, ProcessesToUpdate, System};
use std::{
    collections::HashSet,
    error::Error,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};
use tokio::{
    sync::{Mutex, Notify, Semaphore},
    task::JoinSet,
};

const STATE_CREATED: u8 = 0;
const STATE_RUNNING: u8 = 1;
const STATE_STOPPING: u8 = 2;
const STATE_STOPPED: u8 = 3;

static SHUTDOWN_NOTIFY: std::sync::OnceLock<Notify> = std::sync::OnceLock::new();

fn shutdown_notify() -> &'static Notify {
    SHUTDOWN_NOTIFY.get_or_init(Notify::new)
}

const DEFAULT_MASTER_CATALOG_URL: &str = "https://likounsee.github.io/Amethys-Catalog/";

fn ipc_catalog_price(price: amethys_catalog::remote::CatalogPrice) -> IpcCatalogPrice {
    IpcCatalogPrice {
        price_id: price.price_id,
        store: price.store,
        external_id: price.external_id,
        region_country: price.region_country,
        currency: price.currency,
        current_price_minor: price.current_price_minor,
        regular_price_minor: price.regular_price_minor,
        minor_unit_exponent: price.minor_unit_exponent,
        checked_at: price.checked_at,
        source: price.source,
        source_url: price.source_url,
    }
}

fn same_catalogue_generation(
    left: &amethys_catalog::remote::CatalogManifest,
    right: &amethys_catalog::remote::CatalogManifest,
) -> bool {
    left.catalog_version == right.catalog_version && left.generated_at == right.generated_at
}

/// A cached search index is reusable only when every field that defines its
/// identity and validation contract still matches the remote manifest.
/// Comparing only the path and hashes misses schema/count changes and
/// malformed descriptor updates within an otherwise unchanged generation.
fn cached_catalog_index_matches(
    cached: &amethys_catalog::remote::CatalogManifest,
    remote: &amethys_catalog::remote::CatalogManifest,
) -> bool {
    cached.manifest_schema_version == remote.manifest_schema_version
        && cached.catalog_schema_version == remote.catalog_schema_version
        && cached.catalog_version == remote.catalog_version
        && cached.generated_at == remote.generated_at
        && cached.game_count == remote.game_count
        && cached.store_identity_count == remote.store_identity_count
        && cached.store_product_count == remote.store_product_count
        && cached.source_identity_count == remote.source_identity_count
        && cached.price_count == remote.price_count
        && cached.search_index.file == remote.search_index.file
        && cached.search_index.compressed_size == remote.search_index.compressed_size
        && cached.search_index.compressed_sha256 == remote.search_index.compressed_sha256
        && cached.search_index.sha256 == remote.search_index.sha256
        && cached.search_index.size == remote.search_index.size
        && cached.search_index.format == remote.search_index.format
}

/// Selects the newest locally validated generation that differs from the
/// failing remote manifest. The active cache can already point at that same
/// generation after index sync, so detail recovery must also inspect the
/// separately retained previous manifest.
fn last_distinct_cached_manifest(
    client: &amethys_catalog::remote::RemoteCatalogClient<
        amethys_catalog::remote::StaticCatalogProvider,
    >,
    requested: &amethys_catalog::remote::CatalogManifest,
) -> Result<amethys_catalog::remote::CatalogManifest, String> {
    let cached = client
        .load_cached_manifest()
        .map_err(|error| format!("manifest cache unavailable: {error}"))?;
    if !same_catalogue_generation(&cached, requested) {
        return Ok(cached);
    }

    let previous = client
        .load_previous_cached_manifest()
        .map_err(|error| format!("previous verified manifest unavailable: {error}"))?;
    if same_catalogue_generation(&previous, requested) {
        return Err("no distinct verified catalogue generation is cached".into());
    }
    Ok(previous)
}

async fn cache_visible_covers(
    client: &amethys_catalog::remote::RemoteCatalogClient<
        amethys_catalog::remote::StaticCatalogProvider,
    >,
    covers: &[(u64, Option<String>)],
) -> Vec<Option<String>> {
    const MAX_CONCURRENT_COVERS: usize = 4;
    const MAX_VISIBLE_COVERS: usize = 8;

    let mut paths = vec![None; covers.len()];
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_COVERS));
    let mut tasks = JoinSet::new();

    for (index, (amethys_id, cover_url)) in covers.iter().take(MAX_VISIBLE_COVERS).enumerate() {
        let Some(cover_url) = cover_url.clone() else {
            continue;
        };
        let client = client.clone();
        let semaphore = Arc::clone(&semaphore);
        let amethys_id = *amethys_id;

        tasks.spawn(async move {
            let Ok(_permit) = semaphore.acquire_owned().await else {
                return (index, None);
            };
            let path = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                client.cache_cover(amethys_id, &cover_url),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
            .map(|path| path.to_string_lossy().into_owned());
            (index, path)
        });
    }

    while let Some(result) = tasks.join_next().await {
        if let Ok((index, path)) = result {
            paths[index] = path;
        }
    }

    paths
}

/// Loads the validated catalogue and checks the remote manifest on every
/// request. A previously initialized cache must not become permanently stale:
/// otherwise users can keep searching an old (even empty) catalogue forever.
async fn load_or_sync_catalog_index(
    client: &amethys_catalog::remote::RemoteCatalogClient<
        amethys_catalog::remote::StaticCatalogProvider,
    >,
    _cache_dir: &Path,
) -> Result<Vec<amethys_catalog::remote::CatalogSearchEntry>, String> {
    match client.fetch_manifest().await {
        Ok(remote_manifest) => {
            let cache_is_current = client
                .load_cached_manifest()
                .ok()
                .is_some_and(|cached| cached_catalog_index_matches(&cached, &remote_manifest));

            if cache_is_current && let Ok(entries) = client.load_cached_index() {
                return Ok(entries);
            }

            // Download and atomically activate the new index only when its
            // manifest differs or the existing cache fails validation. The
            // manifest is committed last by synchronize_index, so a failed
            // download or integrity check leaves the previous verified
            // manifest/index pair active and safe to serve.
            match client.synchronize_index(&remote_manifest).await {
                Ok(entries) => Ok(entries),
                Err(sync_error) => match client.load_cached_index() {
                    Ok(entries) => Ok(entries),
                    Err(cache_error) => Err(format!(
                        "La synchronisation du catalogue a échoué ({sync_error}) et le dernier cache vérifié est inutilisable ({cache_error})."
                    )),
                },
            }
        }
        Err(remote_error) => {
            // Preserve offline operation, but never hide the remote failure if
            // no verified local index exists yet.
            client.load_cached_index().map_err(|cache_error| {
                format!(
                    "Catalogue distant indisponible ({remote_error}) et cache local inutilisable ({cache_error})."
                )
            })
        }
    }
}

async fn sync_master_catalog() -> Result<IpcResponsePayload, String> {
    let data_dir = amethys_config::prepare_data_directory().map_err(|error| error.to_string())?;
    let base_url = std::env::var("AMETHYS_CATALOG_URL")
        .unwrap_or_else(|_| DEFAULT_MASTER_CATALOG_URL.to_owned());
    let provider = amethys_catalog::remote::StaticCatalogProvider::new(&base_url)
        .map_err(|error| error.to_string())?;
    let client =
        amethys_catalog::remote::RemoteCatalogClient::new(provider, data_dir.join("catalog-cache"))
            .map_err(|error| error.to_string())?;
    let manifest = client
        .fetch_manifest()
        .await
        .map_err(|error| error.to_string())?;
    let entries = client
        .synchronize_index(&manifest)
        .await
        .map_err(|error| error.to_string())?;
    Ok(IpcResponsePayload::CatalogSynchronized {
        catalog_version: manifest.catalog_version,
        game_count: entries.len() as u64,
    })
}

async fn search_promotions_catalog(limit: usize) -> Result<IpcResponsePayload, String> {
    let data_dir = amethys_config::prepare_data_directory().map_err(|error| error.to_string())?;
    let base_url = std::env::var("AMETHYS_CATALOG_URL")
        .unwrap_or_else(|_| DEFAULT_MASTER_CATALOG_URL.to_owned());
    let provider = amethys_catalog::remote::StaticCatalogProvider::new(&base_url)
        .map_err(|error| error.to_string())?;
    let cache_dir = data_dir.join("catalog-cache");
    let client = amethys_catalog::remote::RemoteCatalogClient::new(provider, cache_dir.clone())
        .map_err(|error| error.to_string())?;
    let entries = load_or_sync_catalog_index(&client, &cache_dir).await?;
    let results = client
        .search_promotions_cached(&entries, limit)
        .map_err(|error| error.to_string())?;
    let cover_inputs = results
        .iter()
        .map(|entry| (entry.amethys_id, entry.cover_url.clone()))
        .collect::<Vec<_>>();
    let cover_paths = cache_visible_covers(&client, &cover_inputs).await;
    let games = results
        .into_iter()
        .enumerate()
        .map(|(index, entry)| IpcCatalogSearchEntry {
            amethys_id: entry.amethys_id,
            name: entry.name,
            slug: entry.slug,
            genres: entry.genres,
            cover_url: entry.cover_url,
            cover_cache_path: cover_paths.get(index).cloned().flatten(),
            prices: entry.prices.into_iter().map(ipc_catalog_price).collect(),
            promotions: entry
                .promotions
                .into_iter()
                .map(|promotion| IpcCatalogPromotion {
                    promotion_id: promotion.promotion_id,
                    store: promotion.store,
                    external_id: promotion.external_id,
                    current_price_minor: promotion.current_price_minor,
                    regular_price_minor: promotion.regular_price_minor,
                    currency: promotion.currency,
                    valid_from: promotion.valid_from,
                    valid_until: promotion.valid_until,
                    checked_at: promotion.checked_at,
                    source_url: promotion.source_url,
                })
                .collect(),
        })
        .collect();
    Ok(IpcResponsePayload::CatalogSearchResults { games })
}

async fn search_master_catalog(
    query: &str,
    limit: usize,
    genre: Option<&str>,
    sort_by_name: bool,
) -> Result<IpcResponsePayload, String> {
    let data_dir = amethys_config::prepare_data_directory().map_err(|error| error.to_string())?;
    let base_url = std::env::var("AMETHYS_CATALOG_URL")
        .unwrap_or_else(|_| DEFAULT_MASTER_CATALOG_URL.to_owned());
    let provider = amethys_catalog::remote::StaticCatalogProvider::new(&base_url)
        .map_err(|error| error.to_string())?;
    let cache_dir = data_dir.join("catalog-cache");
    let client = amethys_catalog::remote::RemoteCatalogClient::new(provider, cache_dir.clone())
        .map_err(|error| error.to_string())?;
    let entries = load_or_sync_catalog_index(&client, &cache_dir).await?;
    let results = client
        .search_cached_filtered(&entries, query, genre, sort_by_name, limit)
        .map_err(|error| error.to_string())?;

    // Fetch the first visible batch concurrently with a small fixed limit.
    let cover_inputs = results
        .iter()
        .map(|entry| (entry.amethys_id, entry.cover_url.clone()))
        .collect::<Vec<_>>();
    let cover_paths = cache_visible_covers(&client, &cover_inputs).await;
    let mut games = Vec::with_capacity(results.len());
    for (index, entry) in results.into_iter().enumerate() {
        let cover_cache_path = cover_paths.get(index).cloned().flatten();
        games.push(IpcCatalogSearchEntry {
            amethys_id: entry.amethys_id,
            name: entry.name,
            slug: entry.slug,
            genres: entry.genres,
            cover_url: entry.cover_url,
            cover_cache_path,
            prices: entry.prices.into_iter().map(ipc_catalog_price).collect(),
            promotions: entry
                .promotions
                .into_iter()
                .map(|promotion| IpcCatalogPromotion {
                    promotion_id: promotion.promotion_id,
                    store: promotion.store,
                    external_id: promotion.external_id,
                    current_price_minor: promotion.current_price_minor,
                    regular_price_minor: promotion.regular_price_minor,
                    currency: promotion.currency,
                    valid_from: promotion.valid_from,
                    valid_until: promotion.valid_until,
                    checked_at: promotion.checked_at,
                    source_url: promotion.source_url,
                })
                .collect(),
        });
    }
    Ok(IpcResponsePayload::CatalogSearchResults { games })
}

async fn recommend_master_catalog(
    genres: &[String],
    owned_ids: &[u64],
    owned_names: &[String],
    limit: usize,
) -> Result<IpcResponsePayload, String> {
    let data_dir = amethys_config::prepare_data_directory().map_err(|error| error.to_string())?;
    let base_url = std::env::var("AMETHYS_CATALOG_URL")
        .unwrap_or_else(|_| DEFAULT_MASTER_CATALOG_URL.to_owned());
    let provider = amethys_catalog::remote::StaticCatalogProvider::new(&base_url)
        .map_err(|error| error.to_string())?;
    let cache_dir = data_dir.join("catalog-cache");
    let client = amethys_catalog::remote::RemoteCatalogClient::new(provider, cache_dir.clone())
        .map_err(|error| error.to_string())?;
    let entries = load_or_sync_catalog_index(&client, &cache_dir).await?;
    let recommendations = client
        .recommend_cached_with_reasons(&entries, genres, owned_ids, owned_names, limit)
        .map_err(|error| error.to_string())?;
    let cover_inputs = recommendations
        .iter()
        .map(|(entry, _)| (entry.amethys_id, entry.cover_url.clone()))
        .collect::<Vec<_>>();
    let cover_paths = cache_visible_covers(&client, &cover_inputs).await;
    let mut games = Vec::with_capacity(recommendations.len());
    for (index, (entry, matched_genres)) in recommendations.into_iter().enumerate() {
        let cover_cache_path = cover_paths.get(index).cloned().flatten();
        games.push(IpcCatalogSearchEntry {
            amethys_id: entry.amethys_id,
            name: entry.name,
            slug: entry.slug,
            // In recommendation responses, genres contain only the evidence
            // that actually contributed to this game's personalized score.
            genres: matched_genres,
            cover_url: entry.cover_url,
            cover_cache_path,
            prices: entry.prices.into_iter().map(ipc_catalog_price).collect(),
            promotions: Vec::new(),
        });
    }
    Ok(IpcResponsePayload::CatalogSearchResults { games })
}

async fn get_master_catalog_game(amethys_id: u64) -> Result<IpcResponsePayload, String> {
    let data_dir = amethys_config::prepare_data_directory().map_err(|error| error.to_string())?;
    let base_url = std::env::var("AMETHYS_CATALOG_URL")
        .unwrap_or_else(|_| DEFAULT_MASTER_CATALOG_URL.to_owned());
    let provider = amethys_catalog::remote::StaticCatalogProvider::new(&base_url)
        .map_err(|error| error.to_string())?;
    let client =
        amethys_catalog::remote::RemoteCatalogClient::new(provider, data_dir.join("catalog-cache"))
            .map_err(|error| error.to_string())?;
    let manifest = match client.fetch_manifest().await {
        Ok(manifest) => manifest,
        Err(remote_error) => client.load_cached_manifest().map_err(|cache_error| {
            format!(
                "Catalogue distant indisponible ({remote_error}) et manifeste local inutilisable ({cache_error})."
            )
        })?,
    };
    let game = match client.fetch_game(&manifest, amethys_id).await {
        Ok(game) => game,
        Err(amethys_catalog::remote::RemoteCatalogError::HttpStatus(404)) => {
            // A stale manifest can still reference a removed shard. Revalidate
            // the mutable pointer, then fall back to the last distinct cached
            // generation if the refreshed/current shard is still unavailable.
            let retry_manifest = client
                .fetch_manifest()
                .await
                .ok()
                .filter(|candidate| !same_catalogue_generation(candidate, &manifest))
                .unwrap_or_else(|| manifest.clone());
            match client.fetch_game(&retry_manifest, amethys_id).await {
                Ok(game) => game,
                Err(retry_error) => {
                    let cached_manifest =
                        last_distinct_cached_manifest(&client, &retry_manifest).map_err(
                            |cache_error| {
                                format!(
                                    "Shard absent dans le catalogue courant ({retry_error}) et aucune génération locale antérieure exploitable ({cache_error})."
                                )
                            },
                        )?;
                    client
                        .fetch_game(&cached_manifest, amethys_id)
                        .await
                        .map_err(|cache_error| {
                            format!(
                                "Shard indisponible après actualisation ({retry_error}) et dans la dernière génération vérifiée ({cache_error})."
                            )
                        })?
                }
            }
        }
        Err(amethys_catalog::remote::RemoteCatalogError::Network(remote_error)) => {
            // A newer manifest may be reachable while its detail shard is not.
            // The active cache may already reference that same generation, so
            // fall back to the separately retained previous verified manifest.
            let cached_manifest = last_distinct_cached_manifest(&client, &manifest)
                .map_err(|cache_error| {
                    format!(
                        "Fiche distante indisponible ({remote_error}) et aucune génération locale antérieure exploitable ({cache_error})."
                    )
                })?;
            client
                .fetch_game(&cached_manifest, amethys_id)
                .await
                .map_err(|cache_error| {
                    format!(
                        "Fiche indisponible dans le catalogue courant ({remote_error}) et dans la dernière génération vérifiée ({cache_error})."
                    )
                })?
        }
        Err(remote_error) => {
            // Integrity failures must never be bypassed for the requested
            // bytes. Retry only against a distinct, previously verified
            // generation; never silently accept the mismatching shard.
            let cached_manifest = last_distinct_cached_manifest(&client, &manifest)
                .map_err(|cache_error| {
                    format!(
                        "Fiche du catalogue courant invalide ({remote_error}) et aucune génération locale antérieure exploitable ({cache_error})."
                    )
                })?;
            client
                .fetch_game(&cached_manifest, amethys_id)
                .await
                .map_err(|cache_error| {
                    format!(
                        "Fiche indisponible dans la génération courante ({remote_error}) et dans la dernière génération vérifiée ({cache_error})."
                    )
                })?
        }
    };
    // This IPC endpoint feeds the commercial Store product page. Keep
    // master-catalogue-only records available to internal metadata workflows,
    // but never expose them as purchasable products without a verified store ID
    // and an HTTPS URL on that store's official domain.
    if !game.has_valid_storefront_identity() {
        return Err(format!(
            "Le jeu « {} » existe dans le catalogue maître, mais aucune identité de boutique officielle valide n'est publiée.",
            game.name
        ));
    }

    let cover_cache_path = match game.cover_url.as_deref() {
        Some(url) => tokio::time::timeout(
            std::time::Duration::from_secs(3),
            client.cache_cover(game.amethys_id, url),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
        .map(|path| path.to_string_lossy().into_owned()),
        None => None,
    };
    Ok(IpcResponsePayload::CatalogGameDetails {
        game: Box::new(IpcCatalogGameDetail {
            amethys_id: game.amethys_id,
            igdb_id: game.igdb_id,
            name: game.name,
            developer: game.developer,
            publisher: game.publisher,
            slug: game.slug,
            summary: game.summary,
            release_date: game.release_date,
            cover_url: game.cover_url,
            cover_cache_path,
            genres: game.genres,
            source_ids: game
                .source_ids
                .into_iter()
                .map(|source_id| IpcCatalogSourceIdentity {
                    source: source_id.source,
                    external_id: source_id.external_id,
                })
                .collect(),
            stores: game
                .stores
                .into_iter()
                .map(|store| IpcCatalogStoreIdentity {
                    store: store.store,
                    external_id: store.external_id,
                    name: store.name,
                    url: store.url,
                })
                .collect(),
            prices: game
                .prices
                .into_iter()
                .map(|price| IpcCatalogPrice {
                    price_id: price.price_id,
                    store: price.store,
                    external_id: price.external_id,
                    region_country: price.region_country,
                    currency: price.currency,
                    current_price_minor: price.current_price_minor,
                    regular_price_minor: price.regular_price_minor,
                    minor_unit_exponent: price.minor_unit_exponent,
                    checked_at: price.checked_at,
                    source: price.source,
                    source_url: price.source_url,
                })
                .collect(),
            promotions: game
                .promotions
                .into_iter()
                .map(|promotion| IpcCatalogPromotion {
                    promotion_id: promotion.promotion_id,
                    store: promotion.store,
                    external_id: promotion.external_id,
                    current_price_minor: promotion.current_price_minor,
                    regular_price_minor: promotion.regular_price_minor,
                    currency: promotion.currency,
                    valid_from: promotion.valid_from,
                    valid_until: promotion.valid_until,
                    checked_at: promotion.checked_at,
                    source_url: promotion.source_url,
                })
                .collect(),
        }),
    })
}

/// Compares a discovered storefront identity with identities explicitly published
/// by a full catalogue record. Names are used only to find candidates, never to link.
fn catalogue_identity_matches(
    provider: &str,
    external_id: &str,
    detail: &amethys_catalog::remote::CatalogGameDetail,
) -> bool {
    let normalize = |value: &str| {
        value
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let provider = normalize(provider);
    let external_id = external_id.trim();
    let matches_provider = |identity: &str| {
        let identity = normalize(identity);
        identity == provider
            || (provider == "epic" && identity == "epicgames")
            || (provider == "amazongames" && identity == "amazon")
            || (provider == "ubisoft" && identity == "ubisoftconnect")
            || (provider == "ea" && identity == "eaapp")
            || (provider == "riot" && identity == "riotgames")
    };
    detail.source_ids.iter().any(|identity| {
        matches_provider(&identity.source)
            && identity
                .external_id
                .trim()
                .eq_ignore_ascii_case(external_id)
    }) || detail.stores.iter().any(|identity| {
        matches_provider(&identity.store)
            && identity
                .external_id
                .as_deref()
                .is_some_and(|id| id.trim().eq_ignore_ascii_case(external_id))
    })
}

/// Normalizes a game title for conservative local-metadata lookup.
/// Punctuation and whitespace are ignored; common Latin diacritics are folded.
fn normalize_catalogue_title(value: &str) -> String {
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

/// Returns a catalogue index entry only when the normalized title is unique.
/// This is metadata lookup, not an ownership or platform-identity association.
fn unique_catalogue_title_match<'a>(
    entries: &'a [amethys_catalog::remote::CatalogSearchEntry],
    local_title: &str,
) -> Option<&'a amethys_catalog::remote::CatalogSearchEntry> {
    let normalized = normalize_catalogue_title(local_title);
    if normalized.is_empty() {
        return None;
    }
    let mut matches = entries
        .iter()
        .filter(|entry| normalize_catalogue_title(&entry.name) == normalized);
    let candidate = matches.next()?;
    matches.next().is_none().then_some(candidate)
}

/// Enriches local installations through exact platform IDs when available, or
/// through a unique normalized title for genre metadata only.
async fn sync_local_catalogue_metadata_once(
    database: &Arc<Mutex<Database>>,
) -> Result<usize, String> {
    let data_dir = amethys_config::prepare_data_directory().map_err(|error| error.to_string())?;
    let base_url = std::env::var("AMETHYS_CATALOG_URL")
        .unwrap_or_else(|_| DEFAULT_MASTER_CATALOG_URL.to_owned());
    let provider = amethys_catalog::remote::StaticCatalogProvider::new(&base_url)
        .map_err(|error| error.to_string())?;
    let cache_dir = data_dir.join("catalog-cache");
    let client = amethys_catalog::remote::RemoteCatalogClient::new(provider, cache_dir.clone())
        .map_err(|error| error.to_string())?;
    let entries = load_or_sync_catalog_index(&client, &cache_dir).await?;
    let manifest = match client.fetch_manifest().await {
        Ok(manifest) => manifest,
        Err(_) => client
            .load_cached_manifest()
            .map_err(|error| error.to_string())?,
    };
    let local_games = database
        .lock()
        .await
        .list_games()
        .map_err(|error| error.to_string())?;
    let mut updated = 0usize;

    for local in local_games {
        let mut matched = None;
        if let (Some(provider_key), Some(external_id)) = (
            catalogue_provider_key(&local.platform),
            local.platform_id.as_deref(),
        ) {
            let external_id = external_id.trim();
            if !external_id.is_empty() {
                // Search results are only candidate discovery. The exact provider ID
                // in the detail record remains the authority for canonical linking.
                let candidates = client
                    .search_cached(&entries, &local.name, 5)
                    .map_err(|error| error.to_string())?;
                for candidate in candidates.into_iter().take(5) {
                    let detail = match client.fetch_game(&manifest, candidate.amethys_id).await {
                        Ok(detail) => detail,
                        Err(error) => {
                            tracing::debug!(game = %local.name, %error, "Catalogue candidate detail unavailable");
                            continue;
                        }
                    };
                    if catalogue_identity_matches(provider_key, external_id, &detail) {
                        matched = Some((provider_key, external_id.to_owned(), detail));
                        break;
                    }
                }
            }
        }

        if let Some((provider_key, external_id, detail)) = matched {
            let catalogue_id = detail.amethys_id.to_string();
            let metadata = amethys_storage::GameMetadata {
                genres: detail.genres.clone(),
                developer: detail.developer.clone(),
                publisher: detail.publisher.clone(),
                release_date: detail.release_date.clone(),
                description: detail.summary.clone(),
                icon_ref: None,
                logo_ref: None,
                cover_ref: detail.cover_url.clone(),
                banner_ref: None,
            };

            let db = database.lock().await;
            db.register_catalogue_game(&catalogue_id, detail.amethys_id, &detail.name, false)
                .map_err(|error| error.to_string())?;
            db.set_catalogue_external_id(detail.amethys_id, provider_key, &external_id)
                .map_err(|error| error.to_string())?;
            db.set_catalogue_game_metadata(&catalogue_id, &metadata)
                .map_err(|error| error.to_string())?;
            db.set_game_catalogue_id(&local.id, &catalogue_id)
                .map_err(|error| error.to_string())?;
            updated += 1;
            continue;
        }

        // Many local imports have no provider ID. Assign genres only when the
        // complete catalogue index contains one unambiguous exact normalized
        // title. Do not link the installation or infer a store identity here.
        let Some(candidate) = unique_catalogue_title_match(&entries, &local.name) else {
            continue;
        };
        let detail = match client.fetch_game(&manifest, candidate.amethys_id).await {
            Ok(detail) => detail,
            Err(error) => {
                tracing::debug!(game = %local.name, %error, "Catalogue genre detail unavailable");
                continue;
            }
        };
        if normalize_catalogue_title(&detail.name) != normalize_catalogue_title(&local.name)
            || detail.genres.is_empty()
        {
            continue;
        }

        let db = database.lock().await;
        let mut metadata = db
            .get_game_metadata(&local.id)
            .map_err(|error| error.to_string())?
            .unwrap_or_default();
        // Preserve user-entered metadata and avoid repeatedly rewriting records.
        if !metadata.genres.is_empty() {
            continue;
        }
        metadata.genres = detail.genres;
        if db
            .set_game_metadata(&local.id, &metadata)
            .map_err(|error| error.to_string())?
        {
            updated += 1;
        }
    }
    Ok(updated)
}

/// Runs once at startup and then periodically so new installations and catalogue
/// updates are eventually reflected without blocking the desktop UI or IPC loop.
async fn run_local_catalogue_metadata_sync(
    database: Arc<Mutex<Database>>,
    sync_notify: Arc<Notify>,
) {
    // Let the initial local discovery pass populate the library before syncing metadata.
    tokio::time::sleep(std::time::Duration::from_secs(20)).await;
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(30 * 60));
    loop {
        tokio::select! {
            _ = interval.tick() => {},
            _ = sync_notify.notified() => {},
        }
        match sync_local_catalogue_metadata_once(&database).await {
            Ok(updated) if updated > 0 => {
                tracing::info!(
                    updated,
                    "Enriched local games with catalogue genres or verified metadata"
                );
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "Local catalogue metadata synchronization failed"),
        }
    }
}

fn mutation_allowed(state: IpcCoreStatus) -> bool {
    state == IpcCoreStatus::Running
}

/// Shutdown is restricted to Core processes launched by the desktop application.
fn shutdown_allowed(managed_by_launcher: bool, state: IpcCoreStatus) -> bool {
    managed_by_launcher && state == IpcCoreStatus::Running
}

fn ipc_status(state: &AtomicU8) -> IpcCoreStatus {
    match state.load(Ordering::Acquire) {
        STATE_RUNNING => IpcCoreStatus::Running,
        STATE_STOPPING => IpcCoreStatus::Stopping,
        STATE_STOPPED => IpcCoreStatus::Stopped,
        _ => IpcCoreStatus::Created,
    }
}

/// Resolves a game executable inside its selected installation directory.
/// The Core repeats validation at the process boundary; it never trusts a desktop-supplied path.
fn resolve_agent_game_executable(
    game: &GameEntry,
    primary_install_path: &str,
) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    let root = Path::new(&game.install_path)
        .canonicalize()
        .map_err(|error| format!("Game installation is unavailable: {error}"))?;
    if !root.is_dir() {
        return Err("Game installation path is not a directory.".to_owned());
    }
    let configured = game
        .executable
        .as_deref()
        .ok_or_else(|| "No executable is configured for this game.".to_owned())?;
    let configured_path = Path::new(configured);
    let candidate = if configured_path.is_absolute() {
        if configured_path.starts_with(&root) {
            configured_path.to_path_buf()
        } else {
            let primary_root = Path::new(primary_install_path)
                .canonicalize()
                .map_err(|error| format!("Primary game installation is unavailable: {error}"))?;
            match configured_path.strip_prefix(&primary_root) {
                Ok(relative) => root.join(relative),
                Err(_) => configured_path.to_path_buf(),
            }
        }
    } else {
        let trimmed = configured.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('/')
            || trimmed.starts_with('\\')
            || trimmed
                .split(['/', '\\'])
                .any(|part| part.is_empty() || part == "." || part == ".." || part.contains(':'))
        {
            return Err("Unsafe relative executable path.".to_owned());
        }
        root.join(trimmed)
    };
    let executable = candidate
        .canonicalize()
        .map_err(|error| format!("Game executable is unavailable: {error}"))?;
    if !executable.starts_with(&root) {
        return Err(
            "Game executable resolves outside its installation; launch refused.".to_owned(),
        );
    }
    let metadata = std::fs::metadata(&executable)
        .map_err(|error| format!("Unable to inspect game executable: {error}"))?;
    if !metadata.is_file() {
        return Err("Configured game executable is not a regular file.".to_owned());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err("Configured game executable is not executable.".to_owned());
        }
    }
    #[cfg(windows)]
    if !executable
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("com"))
    {
        return Err("Configured Windows game executable must be an .exe or .com file.".to_owned());
    }
    Ok((root, executable))
}

// These references represent distinct Core services and are passed explicitly so
// the handler cannot accidentally construct alternate database or process state.
#[allow(clippy::too_many_arguments)]
async fn serve_database_connection<S>(
    stream: &mut S,
    shared_state: &Arc<AtomicU8>,
    database: &Mutex<Database>,
    discovery_notify: &Notify,
    catalogue_sync_notify: &Notify,
    active_processes: &Arc<Mutex<HashSet<String>>>,
    shutdown_when_idle: &Arc<AtomicBool>,
    session_outbox: &Arc<Mutex<SessionOutbox>>,
) -> Result<(), Box<dyn Error + Send + Sync>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let request: IpcEnvelope<IpcRequest> = read_envelope(stream).await?;
    // Read the lifecycle state when the request is handled, not when its
    // socket was accepted: a client may connect and then stall before sending.
    let state = ipc_status(shared_state);
    if matches!(&request.payload.command, IpcCommand::Shutdown) {
        let managed_by_launcher =
            std::env::var("AMETHYS_AGENT_LAUNCHER_MANAGED").is_ok_and(|value| value == "1");
        let result = if !managed_by_launcher {
            Err(IpcRemoteError::new(
                "AM-CORE-0003",
                "This Core process is not managed by the desktop launcher.",
            ))
        } else if !shutdown_allowed(managed_by_launcher, state) {
            Err(IpcRemoteError::new(
                "AM-CORE-0004",
                "Core is already stopping or stopped.",
            ))
        } else if !active_processes.lock().await.is_empty() {
            shutdown_when_idle.store(true, Ordering::Release);
            Err(IpcRemoteError::new(
                "AM-CORE-0005",
                "Core will shut down automatically after the supervised games exit.",
            ))
        } else {
            Ok(IpcResponsePayload::Pong)
        };
        let response = match result {
            Ok(payload) => IpcResponse::success(request.request_id, payload),
            Err(error) => IpcResponse::failure(request.request_id, error),
        };
        let should_stop = response.result.is_ok();
        write_message(stream, &response).await?;
        if should_stop {
            // Notify the accept loop only after the client has received its acknowledgement.
            shared_state.store(STATE_STOPPING, Ordering::Release);
            shutdown_notify().notify_one();
        }
        return Ok(());
    }
    if let IpcCommand::StartGame { id, install_path } = &request.payload.command {
        if state != IpcCoreStatus::Running {
            let response = IpcResponse::failure(
                request.request_id,
                IpcRemoteError::new(
                    "AM-GAME-0001",
                    "Core is not running; game launch is unavailable.",
                ),
            );
            write_message(stream, &response).await?;
            return Ok(());
        }
        let (game, known_locations) = {
            let database = database.lock().await;
            (database.get_game(id)?, database.list_game_locations(id)?)
        };
        let Some(mut game) = game else {
            let response = IpcResponse::failure(
                request.request_id,
                IpcRemoteError::new("AM-GAME-0002", "Game was not found in the local library."),
            );
            write_message(stream, &response).await?;
            return Ok(());
        };
        let requested_install = match Path::new(install_path).canonicalize() {
            Ok(path) if path.is_dir() => path,
            _ => {
                let response = IpcResponse::failure(
                    request.request_id,
                    IpcRemoteError::new(
                        "AM-GAME-0007",
                        "Selected game installation is unavailable.",
                    ),
                );
                write_message(stream, &response).await?;
                return Ok(());
            }
        };
        let is_registered_install = known_locations.iter().any(|known| {
            Path::new(known)
                .canonicalize()
                .is_ok_and(|candidate| candidate == requested_install)
        });
        if !is_registered_install {
            let response = IpcResponse::failure(
                request.request_id,
                IpcRemoteError::new(
                    "AM-GAME-0007",
                    "Selected installation is not registered for this game.",
                ),
            );
            write_message(stream, &response).await?;
            return Ok(());
        }
        let primary_install_path = game.install_path.clone();
        game.install_path = requested_install.to_string_lossy().into_owned();
        if game.platform.eq_ignore_ascii_case("steam") {
            let response = IpcResponse::failure(
                request.request_id,
                IpcRemoteError::new(
                    "AM-GAME-0003",
                    "Steam games must be dispatched through the official Steam client.",
                ),
            );
            write_message(stream, &response).await?;
            return Ok(());
        }
        let (root, executable) = match resolve_agent_game_executable(&game, &primary_install_path) {
            Ok(paths) => paths,
            Err(message) => {
                let response = IpcResponse::failure(
                    request.request_id,
                    IpcRemoteError::new("AM-GAME-0004", message),
                );
                write_message(stream, &response).await?;
                return Ok(());
            }
        };
        {
            let mut active = active_processes.lock().await;
            if ipc_status(shared_state) != IpcCoreStatus::Running {
                let response = IpcResponse::failure(
                    request.request_id,
                    IpcRemoteError::new(
                        "AM-GAME-0001",
                        "Core is stopping; game launch is unavailable.",
                    ),
                );
                write_message(stream, &response).await?;
                return Ok(());
            }
            if !active.insert(game.id.clone()) {
                let response = IpcResponse::failure(
                    request.request_id,
                    IpcRemoteError::new(
                        "AM-GAME-0005",
                        "This game is already running under Core supervision.",
                    ),
                );
                write_message(stream, &response).await?;
                return Ok(());
            }
        }
        shutdown_when_idle.store(false, Ordering::Release);
        let mut command = tokio::process::Command::new(&executable);
        command
            .current_dir(&root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        match command.spawn() {
            Ok(mut child) => {
                let process_id = child.id().unwrap_or_default();
                let started_at_unix = unix_now();
                let process_started_at_unix = process_start_time_unix(process_id)
                    .unwrap_or(started_at_unix);
                let session_id = uuid::Uuid::new_v4();
                let game_id = game.id.clone();
                let display_name = game.name.clone();
                let platform = game.platform.to_ascii_lowercase();
                let external_game_id = game
                    .platform_id
                    .as_deref()
                    .map(|platform_id| format!("{platform}:{platform_id}"))
                    .unwrap_or_else(|| format!("amethys-local:{game_id}"));
                let active_session = ActiveGameSession {
                    session_id,
                    process_id,
                    process_started_at_unix,
                    game_id: game_id.clone(),
                    external_game_id,
                    game_title: display_name.clone(),
                    started_at_unix,
                    last_seen_at_unix: started_at_unix,
                };
                let persist_result = {
                    let mut outbox = session_outbox.lock().await;
                    outbox.start_active_session(&active_session)
                };
                if let Err(error) = persist_result {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    let should_shutdown = {
                        let mut active = active_processes.lock().await;
                        active.remove(&game_id);
                        active.is_empty() && shutdown_when_idle.swap(false, Ordering::AcqRel)
                    };
                    if should_shutdown {
                        shared_state.store(STATE_STOPPING, Ordering::Release);
                        shutdown_notify().notify_one();
                    }
                    let response = IpcResponse::failure(
                        request.request_id,
                        IpcRemoteError::new(
                            "AM-GAME-0007",
                            format!("Unable to persist game process supervision: {error}"),
                        ),
                    );
                    write_message(stream, &response).await?;
                    return Ok(());
                }

                let active = active_processes.clone();
                let shared_state = shared_state.clone();
                let shutdown_when_idle = shutdown_when_idle.clone();
                let session_outbox = session_outbox.clone();
                tokio::spawn(async move {
                    let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(5));
                    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    let mut wait_failed = false;
                    loop {
                        tokio::select! {
                            result = child.wait() => {
                                match result {
                                    Ok(status) => tracing::info!(
                                        game_id = %game_id,
                                        game = %display_name,
                                        process_id,
                                        success = status.success(),
                                        code = ?status.code(),
                                        "Supervised game process exited"
                                    ),
                                    Err(error) => {
                                        wait_failed = true;
                                        tracing::warn!(
                                            game_id = %game_id,
                                            process_id,
                                            %error,
                                            "Unable to wait for supervised game process; switching to PID recovery"
                                        );
                                    }
                                }
                                break;
                            }
                            _ = heartbeat.tick() => {
                                let observed_at = unix_now();
                                let result = {
                                    let mut outbox = session_outbox.lock().await;
                                    outbox.touch_active_session(session_id, observed_at)
                                };
                                if let Err(error) = result {
                                    tracing::warn!(
                                        game_id = %game_id,
                                        %error,
                                        "Unable to persist game process heartbeat"
                                    );
                                }
                            }
                        }
                    }
                    if wait_failed {
                        monitor_recovered_game_session(
                            active_session,
                            Arc::clone(&active),
                            Arc::clone(&shared_state),
                            Arc::clone(&shutdown_when_idle),
                            Arc::clone(&session_outbox),
                        )
                        .await;
                        return;
                    }
                    let ended_at_unix = unix_now().max(started_at_unix.saturating_add(1));
                    let completion = {
                        let mut outbox = session_outbox.lock().await;
                        outbox.complete_active_session(session_id, ended_at_unix)
                    };
                    if let Err(error) = completion {
                        tracing::error!(
                            game_id = %game_id,
                            %error,
                            "Unable to move completed game session into the durable outbox; retrying from persisted state"
                        );
                        monitor_recovered_game_session(
                            active_session,
                            Arc::clone(&active),
                            Arc::clone(&shared_state),
                            Arc::clone(&shutdown_when_idle),
                            Arc::clone(&session_outbox),
                        )
                        .await;
                        return;
                    }
                    let mut active = active.lock().await;
                    active.remove(&game_id);
                    if active.is_empty() && shutdown_when_idle.swap(false, Ordering::AcqRel) {
                        shared_state.store(STATE_STOPPING, Ordering::Release);
                        shutdown_notify().notify_one();
                    }
                });
                let response = IpcResponse::success(
                    request.request_id,
                    IpcResponsePayload::GameProcessStarted {
                        game_id: game.id,
                        process_id,
                        started_at_unix,
                    },
                );
                write_message(stream, &response).await?;
            }
            Err(error) => {
                let should_shutdown = {
                    let mut active = active_processes.lock().await;
                    active.remove(&game.id);
                    active.is_empty() && shutdown_when_idle.swap(false, Ordering::AcqRel)
                };
                if should_shutdown {
                    shared_state.store(STATE_STOPPING, Ordering::Release);
                    shutdown_notify().notify_one();
                }
                let response = IpcResponse::failure(
                    request.request_id,
                    IpcRemoteError::new(
                        "AM-GAME-0006",
                        format!("Operating system could not start the game: {error}"),
                    ),
                );
                write_message(stream, &response).await?;
            }
        }
        return Ok(());
                }

                let active = active_processes.clone();
                let shared_state = shared_state.clone();
                let shutdown_when_idle = shutdown_when_idle.clone();
                let session_outbox = session_outbox.clone();
                tokio::spawn(async move {
                    let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(5));
                    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    let mut wait_failed = false;
                    loop {
                        tokio::select! {
                            result = child.wait() => {
                                match result {
                                    Ok(status) => tracing::info!(
                                        game_id = %game_id, game = %display_name, process_id,
                                        success = status.success(), code = ?status.code(),
                                        "Supervised game process exited"
                                    ),
                                    Err(error) => {
                                        wait_failed = true;
                                        tracing::warn!(game_id = %game_id, process_id, %error,
                                            "Unable to wait for supervised game process; switching to PID recovery");
                                    }
                                }
                                break;
                            }
                            _ = heartbeat.tick() => {
                                let observed_at = unix_now();
                                let result = {
                                    let mut outbox = session_outbox.lock().await;
                                    outbox.touch_active_session(session_id, observed_at)
                                };
                                if let Err(error) = result {
                                    tracing::warn!(game_id = %game_id, %error,
                                        "Unable to persist game process heartbeat");
                                }
                            }
                        }
                    }
                    if wait_failed {
                        monitor_recovered_game_session(
                            active_session, Arc::clone(&active), Arc::clone(&shared_state),
                            Arc::clone(&shutdown_when_idle), Arc::clone(&session_outbox),
                        ).await;
                        return;
                    }
                    let ended_at_unix = unix_now().max(started_at_unix.saturating_add(1));
                    let completion = {
                        let mut outbox = session_outbox.lock().await;
                        outbox.complete_active_session(session_id, ended_at_unix)
                    };
                    if let Err(error) = completion {
                        tracing::error!(game_id = %game_id, %error,
                            "Unable to move completed game session into the durable outbox; retrying from persisted state");
                        monitor_recovered_game_session(
                            active_session, Arc::clone(&active), Arc::clone(&shared_state),
                            Arc::clone(&shutdown_when_idle), Arc::clone(&session_outbox),
                        ).await;
                        return;
                    }
                    let mut active = active.lock().await;
                    active.remove(&game_id);
                    if active.is_empty() && shutdown_when_idle.swap(false, Ordering::AcqRel) {
                        shared_state.store(STATE_STOPPING, Ordering::Release);
                        shutdown_notify().notify_one();
                    }
                });
                let response = IpcResponse::success(
                    request.request_id,
                    IpcResponsePayload::GameProcessStarted {
                        game_id: game.id,
                        process_id,
                        started_at_unix,
                    },
                );
                write_message(stream, &response).await?;
            }
            Err(error) => {
                            tracing::warn!(game_id = %game_id, process_id, %error, "Unable to wait for supervised game process")
                        }
                    }
                    let mut ended_at_unix = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs()
                        .min(i64::MAX as u64) as i64;
                    if ended_at_unix <= started_at_unix {
                        ended_at_unix = started_at_unix.saturating_add(1);
                    }
                    let mut cursor = started_at_unix;
                    while cursor < ended_at_unix {
                        let segment_end = ended_at_unix.min(cursor.saturating_add(86_400));
                        let event = GameSessionEvent {
                            session_id: uuid::Uuid::new_v4(),
                            game_id: game_id.clone(),
                            external_game_id: external_game_id.clone(),
                            game_title: display_name.clone(),
                            started_at_unix: cursor,
                            ended_at_unix: segment_end,
                            created_at_unix: ended_at_unix,
                        };
                        let enqueue_result = {
                            let mut outbox = session_outbox.lock().await;
                            outbox.enqueue(&event)
                        };
                        match enqueue_result {
                            Ok(_) => {}
                            Err(error) => {
                                tracing::error!(game_id = %game_id, %error, "Unable to persist completed game session in local outbox");
                                break;
                            }
                        }
                        cursor = segment_end;
                    }
                    let mut active = active.lock().await;
                    active.remove(&game_id);
                    if active.is_empty() && shutdown_when_idle.swap(false, Ordering::AcqRel) {
                        shared_state.store(STATE_STOPPING, Ordering::Release);
                        shutdown_notify().notify_one();
                    }
                });
                let response = IpcResponse::success(
                    request.request_id,
                    IpcResponsePayload::GameProcessStarted {
                        game_id: game.id,
                        process_id,
                        started_at_unix,
                    },
                );
                write_message(stream, &response).await?;
            }
            Err(error) => {
                let should_shutdown = {
                    let mut active = active_processes.lock().await;
                    active.remove(&game.id);
                    active.is_empty() && shutdown_when_idle.swap(false, Ordering::AcqRel)
                };
                if should_shutdown {
                    shared_state.store(STATE_STOPPING, Ordering::Release);
                    shutdown_notify().notify_one();
                }
                let response = IpcResponse::failure(
                    request.request_id,
                    IpcRemoteError::new(
                        "AM-GAME-0006",
                        format!("Operating system could not start the game: {error}"),
                    ),
                );
                write_message(stream, &response).await?;
            }
        }
        return Ok(());
    }
    if let IpcCommand::ListPendingGameSessions { limit } = &request.payload.command {
        let result = session_outbox.lock().await.pending(*limit);
        let response = match result {
            Ok(events) => IpcResponse::success(
                request.request_id,
                IpcResponsePayload::PendingGameSessions {
                    sessions: events
                        .into_iter()
                        .map(|event| IpcGameSessionEvent {
                            session_id: event.session_id,
                            game_id: event.game_id,
                            external_game_id: event.external_game_id,
                            game_title: event.game_title,
                            started_at_unix: event.started_at_unix,
                            ended_at_unix: event.ended_at_unix,
                            created_at_unix: event.created_at_unix,
                        })
                        .collect(),
                },
            ),
            Err(error) => IpcResponse::failure(
                request.request_id,
                IpcRemoteError::new(error.code().to_string(), error.message()),
            ),
        };
        write_message(stream, &response).await?;
        return Ok(());
    }
    if let IpcCommand::AcknowledgeGameSession {
        session_id,
        delivered_at_unix,
    } = &request.payload.command
    {
        let result = session_outbox
            .lock()
            .await
            .mark_delivered(*session_id, *delivered_at_unix);
        let response = match result {
            Ok(acknowledged) => IpcResponse::success(
                request.request_id,
                IpcResponsePayload::GameSessionAcknowledged { acknowledged },
            ),
            Err(error) => IpcResponse::failure(
                request.request_id,
                IpcRemoteError::new(error.code().to_string(), error.message()),
            ),
        };
        write_message(stream, &response).await?;
        return Ok(());
    }
    match &request.payload.command {
        IpcCommand::SyncMasterCatalog => {
            let result = if mutation_allowed(state) {
                sync_master_catalog().await
            } else {
                Err("Catalogue synchronization is unavailable while Core is not running.".into())
            };
            let response = match result {
                Ok(payload) => IpcResponse::success(request.request_id, payload),
                Err(message) => IpcResponse::failure(
                    request.request_id,
                    IpcRemoteError::new("AM-CATALOG-0001", message),
                ),
            };
            write_message(stream, &response).await?;
            return Ok(());
        }
        IpcCommand::GetMasterCatalogGame { amethys_id } => {
            let response = match get_master_catalog_game(*amethys_id).await {
                Ok(payload) => IpcResponse::success(request.request_id, payload),
                Err(message) => IpcResponse::failure(
                    request.request_id,
                    IpcRemoteError::new("AM-CATALOG-0003", message),
                ),
            };
            write_message(stream, &response).await?;
            return Ok(());
        }
        IpcCommand::SearchPromotionsCatalog { limit } => {
            let response = match search_promotions_catalog(*limit).await {
                Ok(payload) => IpcResponse::success(request.request_id, payload),
                Err(message) => IpcResponse::failure(
                    request.request_id,
                    IpcRemoteError::new("AM-CATALOG-0005", message),
                ),
            };
            write_message(stream, &response).await?;
            return Ok(());
        }
        IpcCommand::SearchMasterCatalog { query, limit } => {
            let response = match search_master_catalog(query, *limit, None, false).await {
                Ok(payload) => IpcResponse::success(request.request_id, payload),
                Err(message) => IpcResponse::failure(
                    request.request_id,
                    IpcRemoteError::new("AM-CATALOG-0002", message),
                ),
            };
            write_message(stream, &response).await?;
            return Ok(());
        }
        IpcCommand::SearchMasterCatalogFiltered {
            query,
            genre,
            sort_by_name,
            limit,
        } => {
            let response =
                match search_master_catalog(query, *limit, genre.as_deref(), *sort_by_name).await {
                    Ok(payload) => IpcResponse::success(request.request_id, payload),
                    Err(message) => IpcResponse::failure(
                        request.request_id,
                        IpcRemoteError::new("AM-CATALOG-0002", message),
                    ),
                };
            write_message(stream, &response).await?;
            return Ok(());
        }
        IpcCommand::SearchRecommendedCatalog {
            genres,
            owned_ids,
            owned_names,
            limit,
        } => {
            let response =
                match recommend_master_catalog(genres, owned_ids, owned_names, *limit).await {
                    Ok(payload) => IpcResponse::success(request.request_id, payload),
                    Err(message) => IpcResponse::failure(
                        request.request_id,
                        IpcRemoteError::new("AM-CATALOG-0004", message),
                    ),
                };
            write_message(stream, &response).await?;
            return Ok(());
        }
        _ => {}
    }
    if !mutation_allowed(state)
        && matches!(
            &request.payload.command,
            IpcCommand::AddGame { .. }
                | IpcCommand::AddDetectedGame { .. }
                | IpcCommand::SetGameExecutable { .. }
                | IpcCommand::SetPrimaryGameLocation { .. }
                | IpcCommand::RemoveSecondaryGameLocation { .. }
                | IpcCommand::RemoveGame { .. }
                | IpcCommand::AddOwnedGame { .. }
                | IpcCommand::RemoveOwnedGame { .. }
                | IpcCommand::SyncMasterCatalog
        )
    {
        let response = IpcResponse::failure(
            request.request_id,
            IpcRemoteError::new(
                "AM-CORE-0002",
                "Game-library changes are unavailable while the core is not running.",
            ),
        );
        write_message(stream, &response).await?;
        return Ok(());
    }
    let retry_executable_discovery = matches!(
        &request.payload.command,
        IpcCommand::AddGame { .. } | IpcCommand::AddDetectedGame { .. }
    );
    let retry_catalogue_metadata_sync = matches!(
        &request.payload.command,
        IpcCommand::AddGame { .. } | IpcCommand::AddDetectedGame { .. }
    );
    let result = match request.payload.command {
        IpcCommand::Ping => Ok(IpcResponsePayload::Pong),
        IpcCommand::GetStatus => Ok(IpcResponsePayload::CoreStatus { state }),
        command => {
            let database = database.lock().await;
            match command {
                IpcCommand::ListOwnedGames => {
                    database
                        .list_owned_games()
                        .map(|entries| IpcResponsePayload::OwnedGames {
                            games: entries
                                .into_iter()
                                .map(|game| IpcOwnedGameEntry {
                                    amethys_id: game.amethys_id,
                                    name: game.name,
                                    genres: game.genres,
                                    added_at: game.added_at,
                                })
                                .collect(),
                        })
                }
                IpcCommand::AddOwnedGame {
                    amethys_id,
                    name,
                    genres,
                } => database
                    .add_owned_game(amethys_id, &name, &genres)
                    .map(|game| IpcResponsePayload::OwnedGameAdded {
                        game: IpcOwnedGameEntry {
                            amethys_id: game.amethys_id,
                            name: game.name,
                            genres: game.genres,
                            added_at: game.added_at,
                        },
                    }),
                IpcCommand::RemoveOwnedGame { amethys_id } => database
                    .remove_owned_game(amethys_id)
                    .map(|removed| IpcResponsePayload::OwnedGameRemoved { removed }),
                IpcCommand::ListGames => database.list_games().and_then(|entries| {
                    entries
                        .into_iter()
                        .map(|game| ipc_game_entry(&database, game))
                        .collect::<Result<Vec<_>, _>>()
                        .map(|games| IpcResponsePayload::Games { games })
                }),
                IpcCommand::AddGame {
                    name,
                    platform,
                    install_path,
                    executable,
                } => database
                    .add_game(&name, &platform, &install_path, executable.as_deref())
                    .and_then(|game| {
                        ipc_game_entry(&database, game).map(|game| IpcResponsePayload::GameAdded {
                            game: Box::new(game),
                        })
                    }),
                IpcCommand::AddDetectedGame {
                    name,
                    platform,
                    platform_id,
                    install_path,
                    executable,
                } => {
                    // Import is idempotent by source identity. The database mutex
                    // makes lookup + insert atomic relative to other IPC requests.
                    let game = if let Some(platform_id) = platform_id.as_deref() {
                        database
                            .get_game_by_platform_id(&platform, platform_id)
                            .and_then(|existing| match existing {
                                Some(game) => {
                                    // A platform identity can have more than one local
                                    // installation. Keep the existing primary path stable
                                    // and record additional valid paths as secondary rows.
                                    let detected_path_is_valid =
                                        std::path::Path::new(&install_path).is_dir();
                                    if detected_path_is_valid {
                                        // Compare against every registered location, not only
                                        // the primary one. Canonical aliases of a secondary
                                        // installation must not create duplicate database rows.
                                        let known_locations =
                                            database.list_game_locations(&game.id)?;
                                        let already_registered = known_locations.iter().any(|known| {
                                            same_install_path(known, &install_path)
                                        });
                                        if !already_registered {
                                            database.add_game_location(&game.id, &install_path)?;
                                        }
                                    }
                                    database
                                        .refresh_detected_installation(
                                            &game.id,
                                            &name,
                                            &game.install_path,
                                            None,
                                        )
                                        .and_then(|refreshed| {
                                            refreshed.ok_or_else(|| {
                                                amethys_errors::AmethysError::new(
                                                    amethys_errors::ErrorCode::StorageQuery,
                                                    "Detected game disappeared while refreshing its installation.",
                                                )
                                            })
                                        })
                                },
                                None => {
                                    // A previously imported entry may predate stable
                                    // platform IDs. Reuse it only when its identity is
                                    // unknown and its platform-scoped path matches.
                                    let legacy = database.list_games()?.into_iter().find(|game| {
                                        game.platform.eq_ignore_ascii_case(&platform)
                                            && game.platform_id.is_none()
                                            && same_install_path(&game.install_path, &install_path)
                                    });
                                    match legacy {
                                        Some(game) => {
                                            let upgraded = database
                                                .set_game_platform_id(&game.id, &platform, platform_id)?
                                                .ok_or_else(|| {
                                                    amethys_errors::AmethysError::new(
                                                        amethys_errors::ErrorCode::StorageQuery,
                                                        "Legacy game disappeared while attaching its platform ID.",
                                                    )
                                                })?;

                                            // Upgrading a legacy row must also refresh the
                                            // metadata discovered in this scan. Preserve its
                                            // saved path and executable when the candidate
                                            // directory is stale or no longer available.
                                            let detected_path_is_valid =
                                                std::path::Path::new(&install_path).is_dir();
                                            let (refresh_path, refresh_executable) =
                                                if detected_path_is_valid {
                                                    (install_path.as_str(), executable.as_deref())
                                                } else {
                                                    (upgraded.install_path.as_str(), None)
                                                };
                                            database
                                                .refresh_detected_installation(
                                                    &upgraded.id,
                                                    &name,
                                                    refresh_path,
                                                    refresh_executable,
                                                )?
                                                .ok_or_else(|| {
                                                    amethys_errors::AmethysError::new(
                                                        amethys_errors::ErrorCode::StorageQuery,
                                                        "Legacy game disappeared while refreshing its installation.",
                                                    )
                                                })
                                        },
                                        None => database.add_game_with_platform_id(
                                            &name,
                                            &platform,
                                            Some(platform_id),
                                            &install_path,
                                            executable.as_deref(),
                                        ),
                                    }
                                }
                            })
                    } else {
                        // Some discovery adapters cannot provide a stable platform ID.
                        // Reuse the existing library entry by installation path so a
                        // repeated scan/import does not create duplicate rows.
                        let existing = database.list_games()?.into_iter().find(|game| {
                            game.platform.eq_ignore_ascii_case(&platform)
                                && same_install_path(&game.install_path, &install_path)
                        });
                        match existing {
                            Some(game) => {
                                // Even without a stable provider ID, a repeated
                                // discovery at the same installation path can refresh
                                // the display name and executable metadata in place.
                                // Keep saved values when the scan points at a path
                                // that is no longer present.
                                let detected_path_is_valid =
                                    std::path::Path::new(&install_path).is_dir();
                                let (refresh_path, refresh_executable) = if detected_path_is_valid {
                                    (install_path.as_str(), executable.as_deref())
                                } else {
                                    (game.install_path.as_str(), None)
                                };
                                database
                                    .refresh_detected_installation(
                                        &game.id,
                                        &name,
                                        refresh_path,
                                        refresh_executable,
                                    )
                                    .and_then(|refreshed| {
                                        refreshed.ok_or_else(|| {
                                            amethys_errors::AmethysError::new(
                                                amethys_errors::ErrorCode::StorageQuery,
                                                "Detected game disappeared while refreshing its installation.",
                                            )
                                        })
                                    })
                            }
                            None => database.add_game_with_platform_id(
                                &name,
                                &platform,
                                None,
                                &install_path,
                                executable.as_deref(),
                            ),
                        }
                    };
                    game.and_then(|game| {
                        attach_detected_provider_identity(
                            &database,
                            &game,
                            &platform,
                            platform_id.as_deref(),
                        )?;
                        ipc_game_entry(&database, game).map(|game| IpcResponsePayload::GameAdded {
                            game: Box::new(game),
                        })
                    })
                }
                IpcCommand::SetGameExecutable { id, executable } => database
                    .set_game_executable(&id, &executable)
                    .and_then(|game| {
                        game.map(|game| ipc_game_entry(&database, game))
                            .transpose()?
                            .map(|game| IpcResponsePayload::GameAdded {
                                game: Box::new(game),
                            })
                            .ok_or_else(|| {
                                amethys_errors::AmethysError::new(
                                    amethys_errors::ErrorCode::StorageQuery,
                                    "Game not found.",
                                )
                            })
                    }),
                IpcCommand::SetPrimaryGameLocation { id, path } => {
                    if !std::path::Path::new(&path).is_dir() {
                        Err(amethys_errors::AmethysError::new(
                            amethys_errors::ErrorCode::StorageQuery,
                            "The requested installation directory is not currently available.",
                        ))
                    } else {
                        database
                            .set_primary_game_location(&id, &path)
                            .and_then(|updated| {
                                if !updated {
                                    return Err(amethys_errors::AmethysError::new(
                                        amethys_errors::ErrorCode::StorageQuery,
                                        "The requested installation location is not registered for this game.",
                                    ));
                                }
                                database
                                    .get_game(&id)?
                                    .map(|game| ipc_game_entry(&database, game))
                                    .transpose()?
                                    .map(|game| IpcResponsePayload::GameAdded {
                                        game: Box::new(game),
                                    })
                                    .ok_or_else(|| {
                                        amethys_errors::AmethysError::new(
                                            amethys_errors::ErrorCode::StorageQuery,
                                            "Game not found after changing its primary installation.",
                                        )
                                    })
                            })
                    }
                }
                IpcCommand::RemoveSecondaryGameLocation { id, path } => database
                    .remove_secondary_game_location(&id, &path)
                    .and_then(|removed| {
                        if !removed {
                            return Err(amethys_errors::AmethysError::new(
                                amethys_errors::ErrorCode::StorageQuery,
                                "The requested secondary location was not found or is primary.",
                            ));
                        }
                        database
                            .get_game(&id)?
                            .map(|game| ipc_game_entry(&database, game))
                            .transpose()?
                            .map(|game| IpcResponsePayload::GameAdded {
                                game: Box::new(game),
                            })
                            .ok_or_else(|| {
                                amethys_errors::AmethysError::new(
                                    amethys_errors::ErrorCode::StorageQuery,
                                    "Game not found after removing its secondary installation.",
                                )
                            })
                    }),
                IpcCommand::RemoveGame { id } => database
                    .remove_game(&id)
                    .map(|removed| IpcResponsePayload::GameRemoved { removed }),
                IpcCommand::Ping
                | IpcCommand::Shutdown
                | IpcCommand::StartGame { .. }
                | IpcCommand::ListPendingGameSessions { .. }
                | IpcCommand::AcknowledgeGameSession { .. }
                | IpcCommand::GetStatus
                | IpcCommand::SyncMasterCatalog
                | IpcCommand::SearchMasterCatalog { .. }
                | IpcCommand::SearchMasterCatalogFiltered { .. }
                | IpcCommand::SearchRecommendedCatalog { .. }
                | IpcCommand::GetMasterCatalogGame { .. }
                | IpcCommand::SearchPromotionsCatalog { .. } => unreachable!("handled above"),
            }
        }
    };
    // Imports can happen after Core has already started. Wake the background
    // resolver immediately instead of waiting for the next process restart.
    if retry_executable_discovery {
        discovery_notify.notify_one();
    }
    if retry_catalogue_metadata_sync {
        catalogue_sync_notify.notify_one();
    }
    let response = match result {
        Ok(payload) => IpcResponse::success(request.request_id, payload),
        Err(error) => IpcResponse::failure(
            request.request_id,
            IpcRemoteError::new(error.code().to_string(), error.message()),
        ),
    };
    write_message(stream, &response).await?;
    Ok(())
}

/// Checks whether a saved executable still points to a real file inside its game installation.
fn configured_executable_is_usable(install_path: &str, executable: &str) -> bool {
    let root = match std::path::Path::new(install_path).canonicalize() {
        Ok(root) if root.is_dir() => root,
        _ => return false,
    };
    let candidate = std::path::Path::new(executable);
    let candidate = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        if executable.trim().is_empty()
            || executable.starts_with('/')
            || executable.starts_with('\\')
            || executable
                .split(['/', '\\'])
                .any(|part| part.is_empty() || part == "." || part == ".." || part.contains(':'))
        {
            return false;
        }
        root.join(executable)
    };
    candidate.canonicalize().is_ok_and(|resolved| {
        let is_inside_installation = resolved.is_file() && resolved.starts_with(&root);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            is_inside_installation
                && std::fs::metadata(&resolved)
                    .is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
        }
        #[cfg(not(unix))]
        {
            is_inside_installation
        }
    })
}

/// Checks a saved executable against every registered installation.
///
/// Absolute paths from the primary installation are translated to the same
/// relative path in each secondary installation before validation.
fn configured_executable_is_usable_in_locations(locations: &[String], executable: &str) -> bool {
    let configured = std::path::Path::new(executable);
    let absolute = configured.is_absolute();
    locations.iter().any(|location| {
        let candidate = if absolute {
            locations
                .iter()
                .find_map(|known| configured.strip_prefix(std::path::Path::new(known)).ok())
                .map(|relative| relative.to_string_lossy().into_owned())
                .unwrap_or_else(|| executable.to_owned())
        } else {
            executable.to_owned()
        };
        configured_executable_is_usable(location, &candidate)
    })
}

/// Retries executable discovery for every library entry with a missing or unusable path.
///
/// The filesystem scan runs on Tokio's blocking pool and never holds the
/// database mutex. Successful results are persisted only if the entry is
/// still present, its previous executable is unchanged, and the scanned
/// installation is still registered when the result is committed.
async fn resolve_missing_game_executables_on_startup(database: Arc<Mutex<Database>>) {
    let missing_games = {
        let database = database.lock().await;
        let games = match database.list_games() {
            Ok(games) => games,
            Err(error) => {
                tracing::warn!(%error, "Unable to list games for startup executable discovery");
                return;
            }
        };
        let mut candidates = Vec::new();
        for game in games {
            let mut locations = match database.list_game_locations(&game.id) {
                Ok(locations) => locations,
                Err(error) => {
                    tracing::warn!(game_id = %game.id, %error, "Unable to list game installation locations");
                    continue;
                }
            };
            if !locations
                .iter()
                .any(|path| same_install_path(path, &game.install_path))
            {
                locations.insert(0, game.install_path.clone());
            }
            if game.executable.as_deref().is_some_and(|executable| {
                configured_executable_is_usable_in_locations(&locations, executable)
            }) {
                continue;
            }
            candidates.push((
                game.id,
                game.name,
                game.platform,
                game.platform_id,
                locations,
                game.executable,
            ));
        }
        candidates
    };

    if missing_games.is_empty() {
        tracing::debug!("Executable discovery skipped: every game has a usable executable path");
        return;
    }

    tracing::info!(
        candidates = missing_games.len(),
        "Starting background game executable discovery"
    );

    let scanned = tokio::task::spawn_blocking(move || {
        missing_games
            .into_iter()
            .filter_map(
                |(id, name, platform, platform_id, locations, previous_executable)| {
                    for install_path in &locations {
                        let Some(executable) = amethys_discovery::resolve_game_executable_for(
                            &platform,
                            platform_id.as_deref(),
                            std::path::Path::new(install_path),
                            &name,
                        ) else {
                            continue;
                        };
                        let executable = executable.to_string_lossy().into_owned();
                        // A filename match is not enough on Unix: skip candidates
                        // that are not regular executable files and keep checking
                        // the remaining registered installations.
                        if !configured_executable_is_usable(install_path, &executable) {
                            continue;
                        }
                        return Some((id, previous_executable, install_path.clone(), executable));
                    }
                    tracing::debug!(
                        game = %name,
                        locations = locations.len(),
                        "No unambiguous executable candidate found in any registered installation"
                    );
                    None
                },
            )
            .collect::<Vec<_>>()
    })
    .await;

    let resolved = match scanned {
        Ok(resolved) => resolved,
        Err(error) => {
            tracing::warn!(%error, "Background executable discovery task failed");
            return;
        }
    };

    let mut saved = 0usize;
    for (id, previous_executable, scanned_installation, executable) in resolved {
        let database = database.lock().await;
        match database.get_game(&id) {
            Ok(Some(game)) if game.executable == previous_executable => {
                let still_registered = database.list_game_locations(&id).is_ok_and(|locations| {
                    locations
                        .iter()
                        .any(|path| same_install_path(path, &scanned_installation))
                });
                if !still_registered
                    || !configured_executable_is_usable(&scanned_installation, &executable)
                {
                    tracing::debug!(
                        game_id = %id,
                        install_path = %scanned_installation,
                        "Discarding executable discovery result for a changed installation"
                    );
                    continue;
                }
                match database.set_game_executable(&id, &executable) {
                    Ok(Some(_)) => saved += 1,
                    Ok(None) => {
                        tracing::debug!(game_id = %id, "Game disappeared before executable could be saved")
                    }
                    Err(error) => {
                        tracing::warn!(game_id = %id, %error, "Unable to save discovered game executable")
                    }
                }
            }
            Ok(Some(_)) => {
                // Preserve a path changed manually while discovery was running.
            }
            Ok(None) => {
                // The game was removed while discovery was running.
            }
            Err(error) => {
                tracing::warn!(game_id = %id, %error, "Unable to recheck game before saving executable");
            }
        }
    }

    tracing::info!(
        resolved = saved,
        "Background executable discovery completed"
    );
}

/// Keeps executable discovery alive for the lifetime of Core.
///
/// It runs once immediately, whenever a game is imported, and periodically so
/// that games whose files appear later are retried without restarting Core.
async fn run_game_executable_discovery(
    database: Arc<Mutex<Database>>,
    discovery_notify: Arc<Notify>,
) {
    let mut retry_interval = tokio::time::interval(std::time::Duration::from_secs(300));
    retry_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = retry_interval.tick() => {}
            _ = discovery_notify.notified() => {}
        }
        resolve_missing_game_executables_on_startup(Arc::clone(&database)).await;
    }
}

/// Maps discovery platform names to stable catalogue provider keys.
/// Heroic is intentionally excluded: its app names can refer to several stores.
fn catalogue_provider_key(platform: &str) -> Option<&'static str> {
    match platform.trim().to_ascii_lowercase().as_str() {
        "steam" => Some("steam"),
        "epic games" => Some("epic"),
        "gog" => Some("gog"),
        "amazon games" => Some("amazon-games"),
        "ea app" => Some("ea"),
        "ubisoft connect" => Some("ubisoft"),
        "battle.net" => Some("battlenet"),
        "riot games" => Some("riot"),
        _ => None,
    }
}

/// Attaches discovered provider identities to canonical catalogue records.
/// Matching is based only on exact provider IDs, never on game titles.
fn attach_detected_provider_identity(
    database: &Database,
    game: &amethys_storage::GameEntry,
    platform: &str,
    platform_id: Option<&str>,
) -> Result<(), amethys_errors::AmethysError> {
    let (Some(provider), Some(external_id)) =
        (catalogue_provider_key(platform), platform_id.map(str::trim))
    else {
        return Ok(());
    };
    if external_id.is_empty() {
        return Ok(());
    }

    if let Some(catalogue_game) =
        database.get_catalogue_game_by_external_id(provider, external_id)?
    {
        let current_catalogue_id = database.get_catalogue_game_id(&game.id)?;
        if current_catalogue_id.as_deref() == Some(catalogue_game.id.as_str()) {
            return Ok(());
        }

        // Never overwrite metadata or other provider identities that a user
        // may already have attached to this installation's catalogue record.
        let has_metadata = database.get_game_metadata(&game.id)?.is_some();
        let has_external_ids = !database.list_external_game_ids(&game.id)?.is_empty();
        if !has_metadata && !has_external_ids {
            database.set_game_catalogue_id(&game.id, &catalogue_game.id)?;
        }
    } else {
        database.set_external_game_id(&game.id, provider, external_id)?;
    }
    Ok(())
}

fn ipc_game_entry(
    database: &Database,
    game: amethys_storage::GameEntry,
) -> Result<IpcGameEntry, amethys_errors::AmethysError> {
    let catalogue_game_id = database.get_catalogue_game_id(&game.id)?;
    let install_locations = database.list_game_locations(&game.id)?;
    let mut metadata = catalogue_game_id
        .as_deref()
        .map(|catalogue_id| database.get_catalogue_game_metadata(catalogue_id))
        .transpose()?
        .flatten();
    // Unlinked installations keep their own genre metadata. For linked games,
    // canonical catalogue fields win, with local genres as a safe fallback.
    let local_metadata = database.get_game_metadata(&game.id)?;
    if metadata.is_none() {
        metadata = local_metadata;
    } else if let (Some(catalogue), Some(local)) = (metadata.as_mut(), local_metadata)
        && catalogue.genres.is_empty()
    {
        catalogue.genres = local.genres;
    }
    let catalogue_metadata = metadata.map(|metadata| amethys_ipc::IpcGameMetadata {
        genres: metadata.genres,
        developer: metadata.developer,
        publisher: metadata.publisher,
        release_date: metadata.release_date,
        description: metadata.description,
    });
    Ok(IpcGameEntry {
        catalogue_game_id,
        catalogue_metadata,
        id: game.id,
        name: game.name,
        platform: game.platform,
        platform_id: game.platform_id,
        install_path: game.install_path,
        install_locations,
        executable: game.executable,
    })
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .min(i64::MAX as u64) as i64
}

/// Returns the OS process creation time for a PID, not the current Core time.
fn process_start_time_unix(process_id: u32) -> Option<i64> {
    if process_id == 0 { return None; }
    let mut system = System::new().ok()?;
    let pid = Pid::from_u32(process_id);
    system.refresh_processes(ProcessesToUpdate::Some(&[pid]), false);
    system.process(pid).map(|process| process.start_time().min(i64::MAX as u64) as i64)
}

/// An unavailable process inspector is not proof that a game exited. Comparing
/// creation time protects recovery from accidentally attaching to a reused PID.
fn process_identity_is_alive(process_id: u32, expected_start_time_unix: i64) -> Option<bool> {
    if process_id == 0 || expected_start_time_unix <= 0 { return Some(false); }
    let mut system = System::new().ok()?;
    let pid = Pid::from_u32(process_id);
    system.refresh_processes(ProcessesToUpdate::Some(&[pid]), false);
    Some(system.process(pid).is_some_and(|process| {
        (process.start_time() as i64).abs_diff(expected_start_time_unix) <= 1
    }))
}

/// Resumes supervision for a process that outlived its Core agent. If it exited
/// while Core was offline, its session ends at the last durable heartbeat.
async fn monitor_recovered_game_session(
    mut session: ActiveGameSession,
    active_processes: Arc<Mutex<HashSet<String>>>,
    shared_state: Arc<AtomicU8>,
    shutdown_when_idle: Arc<AtomicBool>,
    session_outbox: Arc<Mutex<SessionOutbox>>,
) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        let process_id = session.process_id;
        let expected_start = session.process_started_at_unix;
        let identity = tokio::task::spawn_blocking(move || {
            process_identity_is_alive(process_id, expected_start)
        }).await;
        match identity {
            Ok(Some(true)) => {
                let observed_at = unix_now();
                let result = {
                    let mut outbox = session_outbox.lock().await;
                    outbox.touch_active_session(session.session_id, observed_at)
                };
                match result {
                    Ok(true) => session.last_seen_at_unix = observed_at,
                    Ok(false) => {
                        tracing::warn!(game_id = %session.game_id,
                            "Recovered session disappeared from durable storage");
                        break;
                    }
                    Err(error) => tracing::error!(game_id = %session.game_id, %error,
                        "Unable to update recovered game session heartbeat"),
                }
            }
            Ok(Some(false)) => {
                let mut retry_delay = std::time::Duration::from_secs(1);
                loop {
                    let completion = {
                        let mut outbox = session_outbox.lock().await;
                        outbox.complete_active_session(session.session_id, session.last_seen_at_unix)
                    };
                    match completion {
                        Ok(true) => {
                            tracing::info!(game_id = %session.game_id,
                                process_id = session.process_id,
                                ended_at_unix = session.last_seen_at_unix,
                                "Recovered game process has exited; session queued conservatively");
                            break;
                        }
                        Ok(false) => {
                            tracing::debug!(game_id = %session.game_id,
                                "Recovered session was already completed");
                            break;
                        }
                        Err(error) => {
                            tracing::error!(game_id = %session.game_id, %error,
                                retry_seconds = retry_delay.as_secs(),
                                "Unable to persist recovered game session completion; retrying");
                            tokio::time::sleep(retry_delay).await;
                            retry_delay = retry_delay.saturating_mul(2)
                                .min(std::time::Duration::from_secs(30));
                        }
                    }
                }
                break;
            }
            Ok(None) => tracing::warn!(game_id = %session.game_id,
                "Process inspection is unavailable; recovered session remains active"),
            Err(error) => tracing::warn!(game_id = %session.game_id, %error,
                "Process inspection task failed; recovered session remains active"),
        }
    }
    let mut active = active_processes.lock().await;
    active.remove(&session.game_id);
    if active.is_empty() && shutdown_when_idle.swap(false, Ordering::AcqRel) {
        shared_state.store(STATE_STOPPING, Ordering::Release);
        shutdown_notify().notify_one();
    }
}

fn same_install_path(left: &str, right: &str) -> bool {
    let left = std::fs::canonicalize(left).unwrap_or_else(|_| std::path::PathBuf::from(left));
    let right = std::fs::canonicalize(right).unwrap_or_else(|_| std::path::PathBuf::from(right));

    #[cfg(windows)]
    {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn store_runtime_state(shared: &AtomicU8, state: RuntimeState) {
    let value = match state {
        RuntimeState::Created => STATE_CREATED,
        RuntimeState::Running => STATE_RUNNING,
        RuntimeState::Stopping => STATE_STOPPING,
        RuntimeState::Stopped => STATE_STOPPED,
    };
    shared.store(value, Ordering::Release);
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    amethys_logging::initialize()?;

    let data_dir = amethys_config::prepare_data_directory()?;
    let database = Arc::new(Mutex::new(Database::open(data_dir.join("amethys.sqlite"))?));
    amethys_catalog::CatalogRepository::initialize(&*database.lock().await)?;
    // Keep slow or stalled local clients from blocking the accept loop or
    // exhausting the agent's task and socket resources.
    const MAX_IPC_CONNECTIONS: usize = 32;
    let connection_limit = Arc::new(Semaphore::new(MAX_IPC_CONNECTIONS));
    let mut connections = JoinSet::new();

    let mut runtime = CoreRuntime::new(EventBus::new(128));
    runtime.start()?;

    let shared_state = Arc::new(AtomicU8::new(STATE_CREATED));
    store_runtime_state(&shared_state, runtime.state());

    #[cfg(unix)]
    let mut listener = IpcListener::bind(data_dir.join("amethys.sock")).await?;

    #[cfg(windows)]
    let mut listener = IpcListener::bind(r"\\.\pipe\amethys-core").await?;

    #[cfg(not(any(unix, windows)))]
    return Err("Amethys Core IPC is not supported on this platform.".into());

    // Start executable discovery before serving requests. The worker scans once
    // immediately, then reacts to imports and retries periodically.
    let discovery_notify = Arc::new(Notify::new());
    let catalogue_sync_notify = Arc::new(Notify::new());
    let active_processes = Arc::new(Mutex::new(HashSet::<String>::new()));
    let shutdown_when_idle = Arc::new(AtomicBool::new(false));
    let session_outbox = Arc::new(Mutex::new(SessionOutbox::open(
        data_dir.join("game-sessions.sqlite"),
    )?));
    // Recover process supervision after a Core crash/restart. A PID is accepted
    // only when the OS-reported process start time still matches the persisted identity.
    let recovered_sessions = session_outbox.lock().await.active_sessions()?;
    for session in recovered_sessions {
        let inserted = active_processes.lock().await.insert(session.game_id.clone());
        if !inserted {
            tracing::error!(game_id = %session.game_id, "Duplicate active game session found during recovery");
            continue;
        }
        tracing::info!(game_id = %session.game_id, process_id = session.process_id,
            "Recovering supervision for a game process from the previous Core instance");
        tokio::spawn(monitor_recovered_game_session(
            session, Arc::clone(&active_processes), Arc::clone(&shared_state),
            Arc::clone(&shutdown_when_idle), Arc::clone(&session_outbox),
        ));
    }
    tokio::spawn(run_game_executable_discovery(
        Arc::clone(&database),
        Arc::clone(&discovery_notify),
    ));
    tokio::spawn(run_local_catalogue_metadata_sync(
        Arc::clone(&database),
        Arc::clone(&catalogue_sync_notify),
    ));

    tracing::info!("Amethys Core is running and waiting for local requests");
    let shutdown_notifier = shutdown_notify();

    loop {
        tokio::select! {
            _ = shutdown_notifier.notified() => {
                if shared_state.load(Ordering::Acquire) == STATE_STOPPING {
                    tracing::info!("Launcher requested Core shutdown");
                    break;
                }
            }
            signal = tokio::signal::ctrl_c() => {
                signal?;
                tracing::info!("Shutdown signal received");
                break;
            }
            completed = connections.join_next(), if !connections.is_empty() => {
                if let Some(Err(error)) = completed {
                    tracing::error!(%error, "IPC connection task failed");
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok(mut stream) => {
                        let permit = match Arc::clone(&connection_limit).try_acquire_owned() {
                            Ok(permit) => permit,
                            Err(_) => {
                                tracing::warn!(
                                    limit = MAX_IPC_CONNECTIONS,
                                    "IPC connection limit reached; rejecting client"
                                );
                                continue;
                            }
                        };
                        let shared_state = Arc::clone(&shared_state);
                        let database = Arc::clone(&database);
                        let discovery_notify = Arc::clone(&discovery_notify);
                        let catalogue_sync_notify = Arc::clone(&catalogue_sync_notify);
                        let active_processes = Arc::clone(&active_processes);
                        let shutdown_when_idle = Arc::clone(&shutdown_when_idle);
                        let session_outbox = Arc::clone(&session_outbox);
                        connections.spawn(async move {
                            let _permit = permit;
                            match tokio::time::timeout(
                                std::time::Duration::from_secs(15),
                                serve_database_connection(
                                    &mut stream,
                                    &shared_state,
                                    &database,
                                    &discovery_notify,
                                    &catalogue_sync_notify,
                                    &active_processes,
                                    &shutdown_when_idle,
                                    &session_outbox,
                                ),
                            ).await {
                                Ok(Ok(())) => {}
                                Ok(Err(error)) => {
                                    tracing::debug!(%error, "Local IPC request failed");
                                }
                                Err(_) => {
                                    tracing::warn!("Local IPC request timed out after 15 seconds");
                                }
                            }
                        });
                    }
                    Err(error) => {
                        tracing::error!(%error, "Unable to accept a local IPC connection");
                        break;
                    }
                }
            }
        }
    }

    shared_state.store(STATE_STOPPING, Ordering::Release);
    while let Some(result) = connections.join_next().await {
        if let Err(error) = result {
            tracing::error!(%error, "IPC connection task failed");
        }
    }
    runtime.shutdown()?;
    store_runtime_state(&shared_state, runtime.state());
    tracing::info!("Amethys Core stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(any(unix, windows))]
    #[test]
    fn recovered_process_identity_rejects_pid_reuse() {
        let process_id = std::process::id();
        let started_at = super::process_start_time_unix(process_id)
            .expect("current process start time must be readable");
        assert_eq!(super::process_identity_is_alive(process_id, started_at), Some(true));
        assert_eq!(super::process_identity_is_alive(process_id, started_at - 60), Some(false));
    }

    #[cfg(unix)]
    #[test]
    fn supervised_executable_must_resolve_inside_install_root() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!(
            "amethys-agent-launch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let outside = root.with_extension("outside");
        std::fs::create_dir_all(&root).expect("create installation");
        let executable = root.join("game.sh");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").expect("write fixture");
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))
            .expect("make executable");
        std::fs::write(&outside, "#!/bin/sh\nexit 0\n").expect("write outside fixture");
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o700))
            .expect("make outside executable");

        let game = amethys_storage::GameEntry {
            id: "test-game".to_owned(),
            name: "Test game".to_owned(),
            platform: "local".to_owned(),
            platform_id: None,
            install_path: root.to_string_lossy().into_owned(),
            executable: Some("game.sh".to_owned()),
            added_at: String::new(),
        };
        assert!(super::resolve_agent_game_executable(&game, &game.install_path).is_ok());

        let mut traversal = game.clone();
        traversal.executable = Some("../outside".to_owned());
        assert!(super::resolve_agent_game_executable(&traversal, &traversal.install_path).is_err());

        let mut absolute_escape = game;
        absolute_escape.executable = Some(outside.to_string_lossy().into_owned());
        assert!(
            super::resolve_agent_game_executable(&absolute_escape, &absolute_escape.install_path)
                .is_err()
        );

        std::fs::remove_file(outside).expect("remove outside fixture");
        std::fs::remove_dir_all(root).expect("remove installation fixture");
    }
    #[test]
    fn catalogue_fallback_only_uses_a_distinct_verified_generation() {
        let manifest = |version: &str, generated_at: &str| {
            let value = serde_json::json!({
                "manifest_schema_version": 5,
                "catalog_schema_version": 6,
                "catalog_version": version,
                "generated_at": generated_at,
                "source": "Amethys",
                "platform": "windows-pc",
                "game_count": 0,
                "store_identity_count": 0,
                "store_product_count": 0,
                "source_identity_count": 0,
                "price_count": 0,
                "search_index": {
                    "file": "index/games-index.json.zst",
                    "compressed_size": 1,
                    "compressed_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                },
                "shards": {
                    "scheme": "amethys-id-range-v1",
                    "bucket_size": 1000,
                    "path_template": "shards/{bucket:06d}.json.zst",
                    "game_count": 0,
                    "files": []
                },
                "metadata": {
                    "genres": {
                        "file": "metadata/genres.json",
                        "size": 1,
                        "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                    }
                }
            });
            serde_json::from_value(value).expect("valid test manifest")
        };

        let current = manifest("v2", "2026-12-03T10:00:00Z");
        let same_version = manifest("v2", "2026-12-03T10:00:00Z");
        let newer_generation = manifest("v2", "2026-12-03T11:00:00Z");
        let newer_version = manifest("v3", "2026-12-03T11:00:00Z");

        assert!(super::same_catalogue_generation(&current, &same_version));
        assert!(!super::same_catalogue_generation(
            &current,
            &newer_generation
        ));
        assert!(!super::same_catalogue_generation(&current, &newer_version));
    }

    #[test]
    fn cached_catalog_index_requires_all_remote_manifest_index_fields_to_match() {
        let manifest = || {
            serde_json::from_value(serde_json::json!({
                "manifest_schema_version": 5,
                "catalog_schema_version": 6,
                "catalog_version": "2026-12-03T10:00:00Z",
                "generated_at": "2026-12-03T10:00:00Z",
                "source": "Amethys",
                "platform": "windows-pc",
                "game_count": 100,
                "store_identity_count": 80,
                "store_product_count": 75,
                "source_identity_count": 100,
                "price_count": 12,
                "search_index": {
                    "file": "versions/20261203T100000Z/index/games-index.json.zst",
                    "compressed_size": 1024,
                    "compressed_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "size": 2048,
                    "format": "json-array-zstd"
                },
                "shards": {
                    "scheme": "amethys-id-range-v1",
                    "bucket_size": 1000,
                    "path_template": "versions/20261203T100000Z/shards/{bucket:06d}.json.zst",
                    "game_count": 100,
                    "files": []
                },
                "metadata": {
                    "genres": {
                        "file": "versions/20261203T100000Z/metadata/genres.json",
                        "size": 1,
                        "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                    }
                }
            }))
            .expect("valid manifest fixture")
        };

        let cached = manifest();
        assert!(super::cached_catalog_index_matches(&cached, &manifest()));

        let mut changed = cached.clone();
        changed.store_product_count = Some(74);
        assert!(!super::cached_catalog_index_matches(&cached, &changed));

        let mut changed = cached.clone();
        changed.catalog_schema_version += 1;
        assert!(!super::cached_catalog_index_matches(&cached, &changed));

        let mut changed = cached.clone();
        changed.search_index.compressed_size = Some(2048);
        assert!(!super::cached_catalog_index_matches(&cached, &changed));

        let mut changed = cached.clone();
        changed.search_index.format = Some("json-array".into());
        assert!(!super::cached_catalog_index_matches(&cached, &changed));

        let mut changed = cached.clone();
        changed.price_count += 1;
        assert!(!super::cached_catalog_index_matches(&cached, &changed));
    }

    #[test]
    fn catalogue_title_lookup_requires_one_unambiguous_normalized_match() {
        use amethys_catalog::remote::CatalogSearchEntry;
        let entry = |id, name: &str| CatalogSearchEntry {
            amethys_id: id,
            name: name.to_owned(),
            slug: None,
            genres: Vec::new(),
            cover_url: None,
            promotions: Vec::new(),
            prices: Vec::new(),
            stores: Vec::new(),
        };
        let unique = vec![entry(1, "L'Été en Provence"), entry(2, "Another Game")];
        assert_eq!(
            super::unique_catalogue_title_match(&unique, "L'Ete en Provence")
                .map(|game| game.amethys_id),
            Some(1),
        );
        let ambiguous = vec![entry(1, "Example-Game"), entry(2, "Example Game")];
        assert!(super::unique_catalogue_title_match(&ambiguous, "Example Game").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn startup_executable_validation_recognizes_secondary_installation_copies() {
        use std::os::unix::fs::PermissionsExt;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-agent-secondary-executable-{}-{nonce}",
            std::process::id()
        ));
        let primary = root.join("primary");
        let secondary = root.join("secondary");
        std::fs::create_dir_all(primary.join("bin")).expect("create primary");
        std::fs::create_dir_all(secondary.join("bin")).expect("create secondary");
        let executable = secondary.join("bin/game");
        std::fs::write(&executable, b"fixture").expect("write executable");
        let mut permissions = std::fs::metadata(&executable)
            .expect("executable metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&executable, permissions).expect("set execute permissions");

        let locations = vec![
            primary.to_string_lossy().into_owned(),
            secondary.to_string_lossy().into_owned(),
        ];
        let configured_from_primary = primary.join("bin/game").to_string_lossy().into_owned();
        assert!(
            super::configured_executable_is_usable_in_locations(
                &locations,
                &configured_from_primary
            ),
            "an executable saved under the primary path should resolve to the same relative path in a secondary copy",
        );

        std::fs::remove_dir_all(root).expect("remove fixture");
    }

    #[cfg(unix)]
    #[test]
    fn startup_executable_validation_rejects_files_without_execute_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-agent-non-executable-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create test directory");
        let executable = root.join("game.exe");
        std::fs::write(&executable, b"not actually executable").expect("write fixture");
        let mut permissions = std::fs::metadata(&executable)
            .expect("read fixture metadata")
            .permissions();
        permissions.set_mode(0o644);
        std::fs::set_permissions(&executable, permissions).expect("remove execute permissions");

        assert!(
            !super::configured_executable_is_usable(&root.to_string_lossy(), "game.exe",),
            "startup discovery must not treat a non-executable file as launchable",
        );

        std::fs::remove_dir_all(root).expect("remove test directory");
    }

    use super::{
        Notify, STATE_STOPPING, mutation_allowed, same_install_path, serve_database_connection,
    };
    use amethys_ipc::{
        IpcCommand, IpcCoreStatus, IpcEnvelope, IpcRequest, IpcResponse, read_message,
        write_message,
    };
    use amethys_storage::{Database, SessionOutbox};
    use std::{
        collections::HashSet,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU8},
        },
    };
    use tokio::{io::duplex, sync::Mutex};

    #[cfg(unix)]
    fn mark_test_executable(path: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(path)
            .expect("executable fixture metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions).expect("set executable fixture permissions");
    }

    #[tokio::test]
    async fn importing_game_after_core_start_wakes_background_executable_discovery() {
        let root = std::env::temp_dir().join(format!(
            "amethys-import-discovery-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create install directory");
        let executable = root.join("Sample Game.exe");
        std::fs::write(&executable, b"fixture").expect("create game executable");
        #[cfg(unix)]
        mark_test_executable(&executable);

        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let state = Arc::new(AtomicU8::new(super::STATE_RUNNING));
        let notify = Arc::new(Notify::new());
        let worker = tokio::spawn(super::run_game_executable_discovery(
            Arc::clone(&database),
            Arc::clone(&notify),
        ));

        let (mut client, mut server) = duplex(64 * 1024);
        let request = IpcEnvelope::new(IpcRequest::new(IpcCommand::AddGame {
            name: "Sample Game".to_owned(),
            platform: "Test Platform".to_owned(),
            install_path: root.to_string_lossy().into_owned(),
            executable: None,
        }));
        let server_database = Arc::clone(&database);
        let server_state = Arc::clone(&state);
        let server_notify = Arc::clone(&notify);
        let active_processes = Arc::new(Mutex::new(HashSet::new()));
        let shutdown_when_idle = Arc::new(AtomicBool::new(false));
        let session_outbox = Arc::new(Mutex::new(
            SessionOutbox::open(":memory:").expect("session outbox opens"),
        ));
        let server_active_processes = Arc::clone(&active_processes);
        let server_shutdown_when_idle = Arc::clone(&shutdown_when_idle);
        let server_session_outbox = Arc::clone(&session_outbox);
        let server_task = tokio::spawn(async move {
            serve_database_connection(
                &mut server,
                &server_state,
                &server_database,
                &server_notify,
                &server_notify,
                &server_active_processes,
                &server_shutdown_when_idle,
                &server_session_outbox,
            )
            .await
            .expect("serve game import");
        });

        write_message(&mut client, &request)
            .await
            .expect("send game import");
        let response: IpcResponse = read_message(&mut client)
            .await
            .expect("read game import response");
        server_task.await.expect("server task");
        let game_id = match response.result.expect("game import succeeds") {
            amethys_ipc::IpcResponsePayload::GameAdded { game } => game.id.clone(),
            other => panic!("unexpected import response: {other:?}"),
        };

        let discovered = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let game = database
                    .lock()
                    .await
                    .get_game(&game_id)
                    .expect("game can be read")
                    .expect("game remains in library");
                if game.executable.is_some() {
                    break game;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("background discovery should finish after import");

        assert_eq!(discovered.executable.as_deref(), Some("Sample Game.exe"));
        worker.abort();
        let _ = worker.await;
        std::fs::remove_dir_all(root).expect("remove fixture");
    }

    #[tokio::test]
    async fn startup_discovery_persists_executable_for_games_missing_one() {
        let root = std::env::temp_dir().join(format!(
            "amethys-startup-discovery-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create install directory");
        let executable = root.join("Sample Game.exe");
        std::fs::write(&executable, b"fixture").expect("create game executable");
        #[cfg(unix)]
        mark_test_executable(&executable);

        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let game_id = database
            .lock()
            .await
            .add_game(
                "Sample Game",
                "Test Platform",
                &root.to_string_lossy(),
                None,
            )
            .expect("game without executable is added")
            .id;

        super::resolve_missing_game_executables_on_startup(Arc::clone(&database)).await;

        let game = database
            .lock()
            .await
            .get_game(&game_id)
            .expect("game can be read")
            .expect("game remains in library");
        assert_eq!(game.executable.as_deref(), Some("Sample Game.exe"));

        std::fs::remove_dir_all(root).expect("remove fixture");
    }

    #[tokio::test]
    async fn startup_discovery_repairs_a_stale_saved_executable_path() {
        let root = std::env::temp_dir().join(format!(
            "amethys-stale-executable-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create install directory");
        let executable = root.join("Sample Game.exe");
        std::fs::write(&executable, b"fixture").expect("create game executable");
        #[cfg(unix)]
        mark_test_executable(&executable);

        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let game_id = database
            .lock()
            .await
            .add_game(
                "Sample Game",
                "Test Platform",
                &root.to_string_lossy(),
                Some("old-folder/missing.exe"),
            )
            .expect("game with stale executable is added")
            .id;

        super::resolve_missing_game_executables_on_startup(Arc::clone(&database)).await;

        let game = database
            .lock()
            .await
            .get_game(&game_id)
            .expect("game can be read")
            .expect("game remains in library");
        assert_eq!(game.executable.as_deref(), Some("Sample Game.exe"));

        std::fs::remove_dir_all(root).expect("remove fixture");
    }

    #[test]
    fn detected_provider_ids_link_installations_to_existing_catalogue_games() {
        let database = Database::open(":memory:").expect("database opens");
        let steam = database
            .add_game_with_platform_id("Example", "Steam", Some("570"), "/games/steam", None)
            .expect("Steam installation added");
        database
            .set_external_game_id(&steam.id, "steam", "570")
            .expect("Steam identity saved");
        database
            .set_external_game_id(&steam.id, "epic", "example-epic")
            .expect("Epic identity saved");

        let epic = database
            .add_game_with_platform_id(
                "Example",
                "Epic Games",
                Some("example-epic"),
                "/games/epic",
                None,
            )
            .expect("Epic installation added");
        super::attach_detected_provider_identity(
            &database,
            &epic,
            "Epic Games",
            Some("example-epic"),
        )
        .expect("catalogue identity attached");

        assert_eq!(
            database
                .get_catalogue_game_id(&epic.id)
                .expect("Epic catalogue ID"),
            database
                .get_catalogue_game_id(&steam.id)
                .expect("Steam catalogue ID")
        );
    }

    #[test]
    fn unknown_discovery_sources_are_not_guessed_as_storefronts() {
        assert_eq!(super::catalogue_provider_key("Heroic"), None);
        assert_eq!(super::catalogue_provider_key("Steam"), Some("steam"));
        assert_eq!(super::catalogue_provider_key("Epic Games"), Some("epic"));
    }

    #[test]
    fn only_a_running_launcher_managed_core_can_be_shut_down_over_ipc() {
        assert!(super::shutdown_allowed(true, IpcCoreStatus::Running));
        assert!(!super::shutdown_allowed(false, IpcCoreStatus::Running));
        assert!(!super::shutdown_allowed(true, IpcCoreStatus::Stopping));
        assert!(!super::shutdown_allowed(true, IpcCoreStatus::Stopped));
    }

    #[test]
    fn library_mutations_are_only_allowed_while_core_is_running() {
        assert!(mutation_allowed(IpcCoreStatus::Running));
        assert!(!mutation_allowed(IpcCoreStatus::Created));
        assert!(!mutation_allowed(IpcCoreStatus::Stopping));
        assert!(!mutation_allowed(IpcCoreStatus::Stopped));
    }

    #[tokio::test]
    async fn stopping_core_rejects_game_library_mutations_without_writing_database() {
        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let state = Arc::new(AtomicU8::new(STATE_STOPPING));
        let (mut client, mut server) = duplex(4096);
        let request = IpcEnvelope::new(IpcRequest::new(IpcCommand::AddGame {
            name: "Must not be added".to_owned(),
            platform: "Steam".to_owned(),
            install_path: "/games/blocked".to_owned(),
            executable: None,
        }));
        let request_id = request.request_id;

        let server_database = Arc::clone(&database);
        let server_state = Arc::clone(&state);
        let notify = Notify::new();
        let active_processes = Arc::new(Mutex::new(HashSet::new()));
        let shutdown_when_idle = Arc::new(AtomicBool::new(false));
        let session_outbox = Arc::new(Mutex::new(
            SessionOutbox::open(":memory:").expect("session outbox opens"),
        ));
        let server_active_processes = Arc::clone(&active_processes);
        let server_shutdown_when_idle = Arc::clone(&shutdown_when_idle);
        let server_session_outbox = Arc::clone(&session_outbox);
        let server_task = tokio::spawn(async move {
            serve_database_connection(
                &mut server,
                &server_state,
                &server_database,
                &notify,
                &notify,
                &server_active_processes,
                &server_shutdown_when_idle,
                &server_session_outbox,
            )
            .await
            .expect("serve rejected request");
        });

        write_message(&mut client, &request)
            .await
            .expect("send request");
        let response: IpcResponse = read_message(&mut client).await.expect("read response");
        server_task.await.expect("server task");

        assert_eq!(response.request_id, request_id);
        let error = response.result.expect_err("mutation must be rejected");
        assert_eq!(error.code, "AM-CORE-0002");
        assert!(
            database
                .lock()
                .await
                .list_games()
                .expect("list games")
                .is_empty(),
            "rejected mutation must not reach SQLite"
        );
    }

    async fn round_trip(
        database: &Arc<Mutex<Database>>,
        state: &Arc<AtomicU8>,
        command: IpcCommand,
    ) -> IpcResponse {
        let (mut client, mut server) = duplex(64 * 1024);
        let request = IpcEnvelope::new(IpcRequest::new(command));
        let server_database = Arc::clone(database);
        let server_state = Arc::clone(state);
        let notify = Notify::new();
        let active_processes = Arc::new(Mutex::new(HashSet::new()));
        let shutdown_when_idle = Arc::new(AtomicBool::new(false));
        let session_outbox = Arc::new(Mutex::new(
            SessionOutbox::open(":memory:").expect("session outbox opens"),
        ));
        let server_active_processes = Arc::clone(&active_processes);
        let server_shutdown_when_idle = Arc::clone(&shutdown_when_idle);
        let server_session_outbox = Arc::clone(&session_outbox);
        let server_task = tokio::spawn(async move {
            serve_database_connection(
                &mut server,
                &server_state,
                &server_database,
                &notify,
                &notify,
                &server_active_processes,
                &server_shutdown_when_idle,
                &server_session_outbox,
            )
            .await
            .expect("serve IPC request");
        });

        write_message(&mut client, &request)
            .await
            .expect("write IPC request");
        let response = read_message(&mut client).await.expect("read IPC response");
        server_task.await.expect("IPC server task");
        response
    }

    #[tokio::test]
    async fn running_core_supports_detected_game_add_list_and_remove_over_ipc() {
        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let state = Arc::new(AtomicU8::new(super::STATE_RUNNING));

        let added = round_trip(
            &database,
            &state,
            IpcCommand::AddDetectedGame {
                name: "Dota 2".to_owned(),
                platform: "Steam".to_owned(),
                platform_id: Some("570".to_owned()),
                install_path: "/games/dota2".to_owned(),
                executable: Some("game/bin/win64/dota2.exe".to_owned()),
            },
        )
        .await;
        let added_game = match added.result.expect("detected game is added") {
            amethys_ipc::IpcResponsePayload::GameAdded { game } => game,
            other => panic!("unexpected add response: {other:?}"),
        };
        assert_eq!(added_game.name, "Dota 2");
        assert_eq!(added_game.platform_id.as_deref(), Some("570"));
        assert_eq!(
            added_game.catalogue_game_id.as_deref(),
            None,
            "an unknown storefront identity must not be guessed as an Amethys catalogue ID",
        );

        let listed = round_trip(&database, &state, IpcCommand::ListGames).await;
        let games = match listed.result.expect("game library is listed") {
            amethys_ipc::IpcResponsePayload::Games { games } => games,
            other => panic!("unexpected list response: {other:?}"),
        };
        assert_eq!(games, vec![*added_game.clone()]);

        let removed = round_trip(
            &database,
            &state,
            IpcCommand::RemoveGame {
                id: added_game.id.clone(),
            },
        )
        .await;
        assert_eq!(
            removed.result,
            Ok(amethys_ipc::IpcResponsePayload::GameRemoved { removed: true })
        );

        let listed_after_remove = round_trip(&database, &state, IpcCommand::ListGames).await;
        assert_eq!(
            listed_after_remove.result,
            Ok(amethys_ipc::IpcResponsePayload::Games { games: Vec::new() })
        );
    }

    #[tokio::test]
    async fn importing_the_same_platform_game_twice_is_idempotent_over_ipc() {
        let root = std::env::temp_dir().join(format!(
            "amethys-platform-move-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let original_path = root.join("original");
        let moved_path = root.join("moved");
        std::fs::create_dir_all(&original_path).expect("create original installation");
        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let state = Arc::new(AtomicU8::new(super::STATE_RUNNING));

        let first = round_trip(
            &database,
            &state,
            IpcCommand::AddDetectedGame {
                name: "Original name".to_owned(),
                platform: "Steam".to_owned(),
                platform_id: Some("570".to_owned()),
                install_path: original_path.to_string_lossy().into_owned(),
                executable: None,
            },
        )
        .await;
        let first_game = match first.result.expect("first import succeeds") {
            amethys_ipc::IpcResponsePayload::GameAdded { game } => game,
            other => panic!("unexpected first import response: {other:?}"),
        };

        // Simulate a second discovered installation for the same platform
        // identity. Keep the primary path stable and retain the new copy.
        std::fs::rename(&original_path, &moved_path).expect("move installation directory");
        let second = round_trip(
            &database,
            &state,
            IpcCommand::AddDetectedGame {
                name: "Updated name".to_owned(),
                platform: "steam".to_owned(),
                platform_id: Some("570".to_owned()),
                install_path: moved_path.to_string_lossy().into_owned(),
                executable: Some("game.exe".to_owned()),
            },
        )
        .await;
        let second_game = match second.result.expect("repeat import is idempotent") {
            amethys_ipc::IpcResponsePayload::GameAdded { game } => game,
            other => panic!("unexpected repeat import response: {other:?}"),
        };

        assert_eq!(second_game.id, first_game.id);
        assert_eq!(second_game.platform_id.as_deref(), Some("570"));
        assert_eq!(second_game.name, "Updated name");
        assert_eq!(
            second_game.install_path,
            original_path.to_string_lossy().into_owned(),
            "a newly discovered copy must not silently replace the primary installation",
        );
        assert!(
            second_game
                .install_locations
                .iter()
                .any(|path| same_install_path(path, &moved_path.to_string_lossy())),
            "the additional installation must be retained",
        );
        assert_eq!(second_game.executable, None);
        let games = database
            .lock()
            .await
            .list_games()
            .expect("list imported games");
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, first_game.id);
        assert_eq!(games[0].name, "Updated name");

        // A later scan may report the same secondary installation through a
        // lexical alias. It must not create another local_game_locations row.
        let secondary_alias = moved_path.join(".");
        let repeated_alias = round_trip(
            &database,
            &state,
            IpcCommand::AddDetectedGame {
                name: "Updated name".to_owned(),
                platform: "Steam".to_owned(),
                platform_id: Some("570".to_owned()),
                install_path: secondary_alias.to_string_lossy().into_owned(),
                executable: None,
            },
        )
        .await;
        assert!(
            repeated_alias.result.is_ok(),
            "re-importing a secondary path alias should succeed"
        );
        let locations = database
            .lock()
            .await
            .list_game_locations(&first_game.id)
            .expect("list all registered locations");
        assert_eq!(
            locations.len(),
            2,
            "primary and secondary paths should each have exactly one database row"
        );
        assert_eq!(
            games[0].install_path,
            original_path.to_string_lossy().into_owned()
        );
        let locations = database
            .lock()
            .await
            .list_game_locations(&games[0].id)
            .expect("list all installations");
        assert!(
            locations
                .iter()
                .any(|path| same_install_path(path, &moved_path.to_string_lossy())),
            "the secondary installation must survive persistence",
        );
        drop(database);
        std::fs::remove_dir_all(root).expect("remove installation fixture");
    }

    #[tokio::test]
    async fn detected_import_with_platform_id_reuses_legacy_entry_at_same_path() {
        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let state = Arc::new(AtomicU8::new(super::STATE_RUNNING));

        let root = std::env::temp_dir().join(format!(
            "amethys-legacy-upgrade-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create legacy installation");
        let install_path = root.to_string_lossy().into_owned();

        let legacy = round_trip(
            &database,
            &state,
            IpcCommand::AddDetectedGame {
                name: "Legacy game".to_owned(),
                platform: "Steam".to_owned(),
                platform_id: None,
                install_path: install_path.clone(),
                executable: Some("legacy.exe".to_owned()),
            },
        )
        .await;
        let legacy_game = match legacy.result.expect("legacy import succeeds") {
            amethys_ipc::IpcResponsePayload::GameAdded { game } => game,
            other => panic!("unexpected legacy import response: {other:?}"),
        };

        let detected = round_trip(
            &database,
            &state,
            IpcCommand::AddDetectedGame {
                name: "Detected game".to_owned(),
                platform: "steam".to_owned(),
                platform_id: Some("12345".to_owned()),
                install_path: install_path.clone(),
                executable: Some("detected.exe".to_owned()),
            },
        )
        .await;
        let detected_game = match detected.result.expect("detected import succeeds") {
            amethys_ipc::IpcResponsePayload::GameAdded { game } => game,
            other => panic!("unexpected detected import response: {other:?}"),
        };

        assert_eq!(detected_game.id, legacy_game.id);
        assert_eq!(detected_game.platform_id.as_deref(), Some("12345"));
        assert_eq!(detected_game.name, "Detected game");
        assert_eq!(detected_game.install_path, install_path);
        assert_eq!(detected_game.executable.as_deref(), Some("detected.exe"));

        // Once upgraded, the stable source ID must find the same library row.
        // A non-existent replacement path must not overwrite the valid saved path.
        let moved = round_trip(
            &database,
            &state,
            IpcCommand::AddDetectedGame {
                name: "Detected game renamed".to_owned(),
                platform: "Steam".to_owned(),
                platform_id: Some("12345".to_owned()),
                install_path: "/games/moved".to_owned(),
                executable: Some("moved.exe".to_owned()),
            },
        )
        .await;
        let moved_game = match moved.result.expect("reimport by platform ID succeeds") {
            amethys_ipc::IpcResponsePayload::GameAdded { game } => game,
            other => panic!("unexpected moved import response: {other:?}"),
        };
        assert_eq!(moved_game.id, legacy_game.id);
        assert_eq!(moved_game.name, "Detected game renamed");
        assert_eq!(moved_game.install_path, install_path);
        assert_eq!(moved_game.executable.as_deref(), Some("detected.exe"));

        let games = database
            .lock()
            .await
            .list_games()
            .expect("list imported games");
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].platform_id.as_deref(), Some("12345"));
        assert_eq!(games[0].install_path, install_path);
        assert_eq!(games[0].name, "Detected game renamed");
        assert_eq!(games[0].executable.as_deref(), Some("detected.exe"));
        drop(database);
        std::fs::remove_dir_all(root).expect("remove legacy installation fixture");
    }

    #[tokio::test]
    async fn repeated_import_without_platform_id_refreshes_metadata_in_place() {
        let root = std::env::temp_dir().join(format!(
            "amethys-legacy-refresh-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create installation directory");
        let install_path = root.to_string_lossy().into_owned();
        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let state = Arc::new(AtomicU8::new(super::STATE_RUNNING));

        let first = round_trip(
            &database,
            &state,
            IpcCommand::AddDetectedGame {
                name: "Old display name".to_owned(),
                platform: "Legacy".to_owned(),
                platform_id: None,
                install_path: install_path.clone(),
                executable: None,
            },
        )
        .await;
        let first_game = match first.result.expect("first import succeeds") {
            amethys_ipc::IpcResponsePayload::GameAdded { game } => game,
            other => panic!("unexpected first import response: {other:?}"),
        };

        let second = round_trip(
            &database,
            &state,
            IpcCommand::AddDetectedGame {
                name: "Updated display name".to_owned(),
                platform: "legacy".to_owned(),
                platform_id: None,
                install_path: install_path.clone(),
                executable: Some("updated.exe".to_owned()),
            },
        )
        .await;
        let second_game = match second.result.expect("repeat import succeeds") {
            amethys_ipc::IpcResponsePayload::GameAdded { game } => game,
            other => panic!("unexpected repeat import response: {other:?}"),
        };

        assert_eq!(second_game.id, first_game.id);
        assert_eq!(second_game.name, "Updated display name");
        assert_eq!(second_game.install_path, install_path);
        assert_eq!(second_game.executable.as_deref(), Some("updated.exe"));
        let games = database.lock().await.list_games().expect("list games");
        assert_eq!(games.len(), 1);
        drop(database);
        std::fs::remove_dir_all(root).expect("remove installation fixture");
    }

    #[tokio::test]
    async fn detected_import_without_platform_id_reuses_existing_installation_path() {
        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let state = Arc::new(AtomicU8::new(super::STATE_RUNNING));

        let import = || {
            round_trip(
                &database,
                &state,
                IpcCommand::AddDetectedGame {
                    name: "Legacy launcher game".to_owned(),
                    platform: "Legacy".to_owned(),
                    platform_id: None,
                    install_path: "/games/legacy".to_owned(),
                    executable: None,
                },
            )
        };
        let first = import().await;
        let second = import().await;
        let extract_game = |response: IpcResponse| match response.result.expect("import succeeds") {
            amethys_ipc::IpcResponsePayload::GameAdded { game } => game,
            other => panic!("unexpected import response: {other:?}"),
        };
        let first_game = extract_game(first);
        let second_game = extract_game(second);

        assert_eq!(first_game.id, second_game.id);
        let games = database
            .lock()
            .await
            .list_games()
            .expect("list imported games");
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].install_path, "/games/legacy");
    }

    #[tokio::test]
    async fn detected_import_does_not_merge_same_path_from_another_platform() {
        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let state = Arc::new(AtomicU8::new(super::STATE_RUNNING));

        let import = |platform: &str| {
            round_trip(
                &database,
                &state,
                IpcCommand::AddDetectedGame {
                    name: format!("{platform} game"),
                    platform: platform.to_owned(),
                    platform_id: None,
                    install_path: "/games/shared".to_owned(),
                    executable: None,
                },
            )
        };
        let first = import("Platform A").await;
        let second = import("Platform B").await;
        let extract_id = |response: IpcResponse| match response.result.expect("import succeeds") {
            amethys_ipc::IpcResponsePayload::GameAdded { game } => game.id,
            other => panic!("unexpected import response: {other:?}"),
        };

        assert_ne!(extract_id(first), extract_id(second));
        let games = database
            .lock()
            .await
            .list_games()
            .expect("list imported games");
        assert_eq!(games.len(), 2);
    }

    #[tokio::test]
    async fn invalid_game_metadata_is_rejected_without_partial_database_write() {
        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let state = Arc::new(AtomicU8::new(super::STATE_RUNNING));

        let response = round_trip(
            &database,
            &state,
            IpcCommand::AddGame {
                name: "   ".to_owned(),
                platform: "Steam".to_owned(),
                install_path: "/games/invalid".to_owned(),
                executable: None,
            },
        )
        .await;

        assert!(
            response.result.is_err(),
            "invalid metadata must be rejected"
        );
        assert!(
            database
                .lock()
                .await
                .list_games()
                .expect("list games")
                .is_empty(),
            "invalid metadata must not create a database row"
        );
    }

    #[tokio::test]
    async fn concurrent_detected_game_imports_with_same_platform_identity_are_idempotent() {
        let database = Arc::new(Mutex::new(
            Database::open(":memory:").expect("database opens"),
        ));
        let state = Arc::new(AtomicU8::new(super::STATE_RUNNING));

        let first = round_trip(
            &database,
            &state,
            IpcCommand::AddDetectedGame {
                name: "Original name".to_owned(),
                platform: "Steam".to_owned(),
                platform_id: Some("570".to_owned()),
                install_path: "/games/original".to_owned(),
                executable: None,
            },
        );
        let second = round_trip(
            &database,
            &state,
            IpcCommand::AddDetectedGame {
                name: "Second observation".to_owned(),
                platform: "steam".to_owned(),
                platform_id: Some("570".to_owned()),
                install_path: "/games/second-observation".to_owned(),
                executable: None,
            },
        );

        let (first, second) = tokio::join!(first, second);
        let extract_game =
            |response: IpcResponse| match response.result.expect("concurrent import succeeds") {
                amethys_ipc::IpcResponsePayload::GameAdded { game } => game,
                other => panic!("unexpected import response: {other:?}"),
            };
        let first_game = extract_game(first);
        let second_game = extract_game(second);

        assert_eq!(first_game.id, second_game.id);
        let games = database
            .lock()
            .await
            .list_games()
            .expect("list imported games");
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, first_game.id);
    }
    #[test]
    fn catalogue_identity_linking_requires_an_exact_storefront_id() {
        let detail = amethys_catalog::remote::CatalogGameDetail {
            amethys_id: 42,
            igdb_id: None,
            name: "Example Game".to_owned(),
            developer: None,
            publisher: None,
            slug: Some("example-game".to_owned()),
            summary: None,
            release_date: None,
            cover_url: None,
            genres: Vec::new(),
            source_ids: Vec::new(),
            stores: vec![amethys_catalog::remote::CatalogStoreIdentity {
                store: "steam".to_owned(),
                external_id: Some("12345".to_owned()),
                name: None,
                url: None,
            }],
            promotions: Vec::new(),
            prices: Vec::new(),
        };
        assert!(super::catalogue_identity_matches("steam", "12345", &detail));
        assert!(!super::catalogue_identity_matches(
            "steam", "99999", &detail
        ));
        assert!(!super::catalogue_identity_matches("epic", "12345", &detail));
    }
}
