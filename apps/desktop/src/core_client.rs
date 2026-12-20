//! Thin client for the existing Amethys Core IPC service.
//! The UI never opens SQLite directly: the agent remains the owner of the database.

use amethys_ipc::{
    send_request, transport, IpcCatalogGameDetail, IpcCatalogSearchEntry, IpcCommand, IpcGameEntry,
    IpcGameSessionEvent, IpcRequest, IpcResponse, IpcResponsePayload,
};

const MAX_DEBUG_LOG_MESSAGE_CHARS: usize = 4096;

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

fn sanitize_debug_log_message(message: &str) -> String {
    message
        .chars()
        .filter(|character| !character.is_control() || *character == '\t')
        .map(|character| if character == '\t' { ' ' } else { character })
        .take(MAX_DEBUG_LOG_MESSAGE_CHARS)
        .collect()
}

/// Appends bounded storefront diagnostics beneath the validated per-user data directory.
pub(crate) fn store_debug_log(message: &str) {
    let Ok(data_directory) = amethys_config::prepare_data_directory() else {
        return;
    };
    let directory = data_directory.join("logs");
    match std::fs::create_dir(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return,
    }
    let Ok(metadata) = std::fs::symlink_metadata(&directory) else {
        return;
    };
    if is_link_or_reparse_point(&metadata) || !metadata.is_dir() {
        return;
    }

    let path = directory.join("store-debug.log");
    if let Ok(metadata) = std::fs::symlink_metadata(&path) {
        if is_link_or_reparse_point(&metadata) || !metadata.is_file() {
            return;
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open the reparse point itself so a junction/symlink cannot redirect
        // the append outside the validated per-user log directory.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW prevents a symlink swap between the metadata check and open.
        const O_NOFOLLOW: i32 = 0o400000;
        options.custom_flags(O_NOFOLLOW);
    }
    let Ok(mut file) = options.open(path) else {
        return;
    };
    let Ok(metadata) = file.metadata() else {
        return;
    };
    if is_link_or_reparse_point(&metadata) || !metadata.is_file() {
        return;
    }
    use std::io::Write;
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    let message = sanitize_debug_log_message(message);
    let _ = writeln!(file, "[{timestamp}] {message}");
}
/// Reads the real local library through the same IPC protocol used by Amethys clients.
pub fn list_games() -> Result<Vec<IpcGameEntry>, String> {
    // Missing executable discovery belongs to Amethys Core startup, where it
    // runs in the background instead of delaying the desktop library view.
    list_games_with_timeouts(
        std::time::Duration::from_secs(5),
        std::time::Duration::from_secs(15),
    )
}

fn list_games_with_timeouts(
    connect_timeout: std::time::Duration,
    request_timeout: std::time::Duration,
) -> Result<Vec<IpcGameEntry>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            crate::locale::tf(
                "core.impossible_de_demarrer_le_client_ipc",
                &[("error", &(error).to_string())],
            )
        })?;

    runtime.block_on(async {
        #[cfg(windows)]
        let mut stream = tokio::time::timeout(
            connect_timeout,
            transport::connect(r"\\.\pipe\amethys-core"),
        )
        .await
        .map_err(|_| {
            crate::locale::tf(
                "core.delai_depasse_lors_de_la_connexion",
                &[(
                    "n1",
                    &(format!("{:.1}", connect_timeout.as_secs_f32())).to_string(),
                )],
            )
        })?
        .map_err(|error| error.to_string())?;

        #[cfg(unix)]
        let mut stream = {
            let directory = amethys_config::data_directory().map_err(|error| {
                crate::locale::tf(
                    "core.dossier_de_donnees_amethys_indisponible",
                    &[("error", &(error).to_string())],
                )
            })?;
            tokio::time::timeout(
                connect_timeout,
                transport::connect(directory.join("amethys.sock")),
            )
            .await
            .map_err(|_| {
                crate::locale::tf(
                    "core.delai_depasse_lors_de_la_connexion",
                    &[(
                        "n1",
                        &(format!("{:.1}", connect_timeout.as_secs_f32())).to_string(),
                    )],
                )
            })?
            .map_err(|error| error.to_string())?
        };

        let response = tokio::time::timeout(
            request_timeout,
            send_request(&mut stream, IpcRequest::new(IpcCommand::ListGames)),
        )
        .await
        .map_err(|_| {
            crate::locale::tf(
                "core.amethys_core_n_a_pas_repondu",
                &[(
                    "n1",
                    &(format!("{:.1}", request_timeout.as_secs_f32())).to_string(),
                )],
            )
        })?
        .map_err(|error| error.to_string())?;

        match response.result {
            Ok(IpcResponsePayload::Games { games }) => Ok(games),
            Ok(other) => Err(crate::locale::tf(
                "core.reponse_ipc_inattendue",
                &[("other", &(format!("{:?}", other)).to_string())],
            )),
            Err(error) => Err(format!("{} : {}", error.code, error.message)),
        }
    })
}

/// Finds an executable's relative location in any registered game installation.
/// Lexical matching preserves recovery when the original installation no longer exists.
fn executable_relative_to_known_install(
    game: &IpcGameEntry,
    executable: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let resolved = executable
        .canonicalize()
        .unwrap_or_else(|_| executable.to_path_buf());
    for location in std::iter::once(&game.install_path).chain(game.install_locations.iter()) {
        let known_root = std::path::Path::new(location);
        if let Ok(relative) = executable.strip_prefix(known_root) {
            return Some(relative.to_path_buf());
        }
        if let Ok(canonical_root) = known_root.canonicalize() {
            if let Ok(relative) = resolved.strip_prefix(&canonical_root) {
                return Some(relative.to_path_buf());
            }
        }
    }
    None
}

/// Resolves the selected installation directory without requiring a configured executable.
fn resolve_install_root(install_path: &str) -> Result<std::path::PathBuf, String> {
    let root = std::path::Path::new(install_path)
        .canonicalize()
        .map_err(|error| {
            crate::locale::tf(
                "core.dossier_du_jeu_indisponible",
                &[("error", &(error).to_string())],
            )
        })?;
    if !root.is_dir() {
        return Err(crate::locale::t("core.le_chemin_d_installation_n_est"));
    }
    Ok(root)
}

/// Resolves a configured executable and guarantees it remains inside the selected game installation.
fn resolve_launch_executable(
    game: &IpcGameEntry,
) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    use std::path::Path;

    let executable = game
        .executable
        .as_deref()
        .ok_or_else(|| crate::locale::t("core.aucun_executable_n_est_configure_pour"))?;
    let root = resolve_install_root(&game.install_path)?;

    let configured = Path::new(executable);
    let candidate = if configured.is_absolute() {
        // Older library entries may store an absolute executable path rooted
        // in the primary installation. When another known copy is selected,
        // preserve the executable's relative location inside that copy.
        if configured.starts_with(&root) {
            configured.to_path_buf()
        } else {
            match executable_relative_to_known_install(game, configured) {
                Some(path) => root.join(path),
                None => configured.to_path_buf(),
            }
        }
    } else {
        let trimmed = executable.trim();
        let mut components = trimmed.split(['/', '\\']);
        let Some(first) = components.next() else {
            return Err(crate::locale::t("core.chemin_d_executable_relatif_non_sur"));
        };
        if trimmed.is_empty()
            || trimmed.starts_with('/')
            || trimmed.starts_with('\\')
            || !components
                .chain(std::iter::once(first))
                .all(|component| !component.contains(':') && component != "." && component != "..")
        {
            return Err(crate::locale::t("core.chemin_d_executable_relatif_non_sur"));
        }
        root.join(trimmed)
    };
    let resolved = candidate.canonicalize().map_err(|error| {
        crate::locale::tf(
            "core.executable_introuvable_ou_inaccessible",
            &[("error", &(error).to_string())],
        )
    })?;
    if !resolved.starts_with(&root) {
        return Err(crate::locale::t("core.l_executable_se_trouve_en_dehors"));
    }
    if !is_executable_file(&resolved)? {
        return Err(crate::locale::t("core.le_fichier_configure_n_a_pas"));
    }
    Ok((root, resolved))
}

/// Checks the operating-system execute bit on Unix instead of treating every
/// regular file as launchable. Windows process creation uses its own executable
/// resolution rules, so the regular-file check above remains authoritative there.
fn is_executable_file(path: &std::path::Path) -> Result<bool, String> {
    let metadata = std::fs::metadata(path).map_err(|error| {
        crate::locale::tf(
            "core.impossible_de_verifier_l_executable",
            &[("error", &(error).to_string())],
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }
    #[cfg(windows)]
    {
        let windows_executable = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("exe") || extension.eq_ignore_ascii_case("com")
            });
        Ok(metadata.is_file() && windows_executable)
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(metadata.is_file())
    }
}

/// Returns the reason a game cannot currently be launched, using the exact
/// same dispatch eligibility checks as launch_game. None means a launch path is ready.
pub fn launch_block_reason(game: &IpcGameEntry) -> Option<String> {
    #[cfg(any(windows, target_os = "linux"))]
    if steam_launch_app_id(game).is_some() {
        return resolve_install_root(&game.install_path).err();
    }
    resolve_launch_executable(game).err()
}

/// Whether the configured launch path currently passes the same checks as launch.
pub fn can_launch(game: &IpcGameEntry) -> bool {
    launch_block_reason(game).is_none()
}

/// Describes how a launch request was dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// The configured executable was started directly.
    Executable { process_id: u32 },
    /// The Steam URI handler was asked to start the game through the official client.
    Steam,
}

/// Returns a Steam AppID only when the game has one unambiguous registered installation.
///
/// Steam's URI protocol launches the installation selected by the Steam client, not an
/// arbitrary secondary copy managed by Amethys. Multi-install entries therefore keep
/// using their selected executable so the user's selected path is respected.
#[cfg(any(windows, target_os = "linux", test))]
fn steam_launch_app_id(game: &IpcGameEntry) -> Option<u32> {
    // `install_path` is the primary location; `install_locations` contains
    // secondary locations only. Any secondary entry makes this multi-install.
    if !game.platform.trim().eq_ignore_ascii_case("steam") || !game.install_locations.is_empty() {
        return None;
    }
    game.platform_id
        .as_deref()?
        .parse::<u32>()
        .ok()
        .filter(|app_id| *app_id != 0)
}

/// Resolves a system executable only from an explicitly trusted system directory.
#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn resolve_system_executable(
    candidate: &std::path::Path,
    trusted_root: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    if !candidate.is_absolute() || !trusted_root.is_absolute() {
        return Err(crate::locale::t("core.chemin_systeme_non_absolu"));
    }
    let root = trusted_root.canonicalize().map_err(|error| {
        crate::locale::tf(
            "core.dossier_systeme_indisponible",
            &[("error", &(error).to_string())],
        )
    })?;
    let executable = candidate.canonicalize().map_err(|error| {
        crate::locale::tf(
            "core.executable_systeme_indisponible",
            &[("error", &(error).to_string())],
        )
    })?;
    if !executable.starts_with(&root) || !is_executable_file(&executable)? {
        return Err(crate::locale::t("core.l_executable_systeme_ne_se_trouve"));
    }
    Ok(executable)
}

/// Starts a Steam game through the registered official URI handler.
///
/// The AppID is numeric and comes from Steam's app manifest discovery, so it cannot
/// inject shell arguments. System URI handlers are resolved from fixed OS directories,
/// never through the caller-controlled PATH. No DRM, licence, account or anti-cheat checks are bypassed.
#[cfg(any(windows, target_os = "linux"))]
fn launch_via_steam(app_id: u32) -> Result<(), String> {
    let uri = format!("steam://run/{app_id}");

    #[cfg(windows)]
    let spawn_result = {
        // Do not search PATH for Explorer: resolve it beneath Windows System32.
        let system_root = std::env::var_os("SystemRoot")
            .or_else(|| std::env::var_os("WINDIR"))
            .map(std::path::PathBuf::from)
            .ok_or_else(|| crate::locale::t("core.le_dossier_systeme_windows_est_introuvable"))?;
        let system32 = system_root.join("System32");
        let explorer = resolve_system_executable(&system32.join("explorer.exe"), &system32)?;
        std::process::Command::new(explorer).arg(&uri).spawn()
    };

    #[cfg(target_os = "linux")]
    let spawn_result = {
        // /bin is commonly a symlink to /usr/bin; canonicalize the trusted root
        // and executable before starting either desktop URI handler.
        let trusted_root = std::path::Path::new("/usr/bin");
        let xdg_open = resolve_system_executable(&trusted_root.join("xdg-open"), trusted_root);
        let gio = resolve_system_executable(&trusted_root.join("gio"), trusted_root);
        match xdg_open {
            Ok(program) => match std::process::Command::new(program)
                .arg(&uri)
                .env("PATH", "/usr/bin:/bin")
                .spawn()
            {
                Ok(child) => Ok(child),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    let program = gio?;
                    std::process::Command::new(program)
                        .args(["open", &uri])
                        .env("PATH", "/usr/bin:/bin")
                        .spawn()
                }
                Err(error) => Err(error),
            },
            Err(_) => {
                let program = gio?;
                std::process::Command::new(program)
                    .args(["open", &uri])
                    .env("PATH", "/usr/bin:/bin")
                    .spawn()
            }
        }
    };

    spawn_result.map(|_| ()).map_err(|error| {
        crate::locale::tf(
            "core.impossible_de_transmettre_la_demande_de",
            &[("error", &(error).to_string())],
        )
    })
}

/// Starts a game through its official Steam client when eligible, otherwise through its validated executable.
pub fn launch_game(game: &IpcGameEntry) -> Result<LaunchOutcome, String> {
    #[cfg(any(windows, target_os = "linux"))]
    if let Some(app_id) = steam_launch_app_id(game) {
        // Steam resolves the executable itself. Only require the selected install
        // directory to exist; older metadata may not contain a usable executable path.
        resolve_install_root(&game.install_path)?;
        launch_via_steam(app_id)?;
        return Ok(LaunchOutcome::Steam);
    }

    // Core owns the Child handle and waits for process exit. This keeps
    // supervision alive when the desktop window closes but Core remains running.
    let _ = resolve_launch_executable(game)?;
    launch_game_via_core(&game.id, &game.install_path)
}

fn core_request(
    request: IpcRequest,
    request_timeout: std::time::Duration,
) -> Result<IpcResponse, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            crate::locale::tf(
                "core.impossible_de_demarrer_le_client_ipc",
                &[("error", &(error).to_string())],
            )
        })?;
    runtime.block_on(async {
        #[cfg(windows)]
        let mut stream = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            transport::connect(r"\\.\pipe\amethys-core"),
        )
        .await
        .map_err(|_| crate::locale::t("core.amethys_core_ne_repond_pas"))?
        .map_err(|error| error.to_string())?;

        #[cfg(unix)]
        let mut stream = {
            let directory = amethys_config::data_directory().map_err(|error| {
                crate::locale::tf(
                    "core.dossier_de_donnees_amethys_indisponible",
                    &[("error", &(error).to_string())],
                )
            })?;
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                transport::connect(directory.join("amethys.sock")),
            )
            .await
            .map_err(|_| crate::locale::t("core.amethys_core_ne_repond_pas"))?
            .map_err(|error| error.to_string())?
        };

        tokio::time::timeout(request_timeout, send_request(&mut stream, request))
            .await
            .map_err(|_| crate::locale::t("core.amethys_core_n_a_pas_repondu_2"))?
            .map_err(|error| error.to_string())
    })
}

fn launch_game_via_core(game_id: &str, install_path: &str) -> Result<LaunchOutcome, String> {
    let response = core_request(
        IpcRequest::new(IpcCommand::StartGame {
            id: game_id.to_owned(),
            install_path: install_path.to_owned(),
        }),
        std::time::Duration::from_secs(15),
    )?;
    match response.result {
        Ok(IpcResponsePayload::GameProcessStarted { process_id, .. }) => {
            Ok(LaunchOutcome::Executable { process_id })
        }
        Ok(other) => Err(crate::locale::tf(
            "core.reponse_ipc_de_lancement_inattendue",
            &[("other", &(format!("{:?}", other)).to_string())],
        )),
        Err(error) => Err(format!("{} : {}", error.code, error.message)),
    }
}

/// Reads completed local sessions that still need account-server acknowledgement.
pub fn list_pending_game_sessions(limit: usize) -> Result<Vec<IpcGameSessionEvent>, String> {
    let response = core_request(
        IpcRequest::new(IpcCommand::ListPendingGameSessions { limit }),
        std::time::Duration::from_secs(10),
    )?;
    match response.result {
        Ok(IpcResponsePayload::PendingGameSessions { sessions }) => Ok(sessions),
        Ok(other) => Err(crate::locale::tf(
            "core.reponse_ipc_de_sessions_inattendue",
            &[("other", &(format!("{:?}", other)).to_string())],
        )),
        Err(error) => Err(format!("{} : {}", error.code, error.message)),
    }
}

/// Acknowledges an outbox entry only after the remote account API accepted it.
pub fn acknowledge_game_session(
    session_id: uuid::Uuid,
    delivered_at_unix: i64,
) -> Result<bool, String> {
    let response = core_request(
        IpcRequest::new(IpcCommand::AcknowledgeGameSession {
            session_id,
            delivered_at_unix,
        }),
        std::time::Duration::from_secs(10),
    )?;
    match response.result {
        Ok(IpcResponsePayload::GameSessionAcknowledged { acknowledged }) => Ok(acknowledged),
        Ok(other) => Err(crate::locale::tf(
            "core.reponse_ipc_d_accuse_de_session",
            &[("other", &(format!("{:?}", other)).to_string())],
        )),
        Err(error) => Err(format!("{} : {}", error.code, error.message)),
    }
}

/// Checks the IPC transport without touching SQLite. This distinguishes a
/// reachable Core from a Core whose database is busy or stalled.
fn ping_core_with_timeout(timeout: std::time::Duration) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            crate::locale::tf(
                "core.impossible_de_demarrer_le_client_ipc",
                &[("error", &(error).to_string())],
            )
        })?;

    runtime.block_on(async {
        #[cfg(windows)]
        let mut stream =
            tokio::time::timeout(timeout, transport::connect(r"\\.\pipe\amethys-core"))
                .await
                .map_err(|_| {
                    crate::locale::tf(
                        "core.delai_depasse_lors_de_la_connexion",
                        &[("n1", &(format!("{:.1}", timeout.as_secs_f32())).to_string())],
                    )
                })?
                .map_err(|error| error.to_string())?;

        #[cfg(unix)]
        let mut stream = {
            let directory = amethys_config::data_directory().map_err(|error| {
                crate::locale::tf(
                    "core.dossier_de_donnees_amethys_indisponible",
                    &[("error", &(error).to_string())],
                )
            })?;
            tokio::time::timeout(timeout, transport::connect(directory.join("amethys.sock")))
                .await
                .map_err(|_| {
                    crate::locale::tf(
                        "core.delai_depasse_lors_de_la_connexion",
                        &[("n1", &(format!("{:.1}", timeout.as_secs_f32())).to_string())],
                    )
                })?
                .map_err(|error| error.to_string())?
        };

        let response = tokio::time::timeout(
            timeout,
            send_request(&mut stream, IpcRequest::new(IpcCommand::Ping)),
        )
        .await
        .map_err(|_| {
            crate::locale::tf(
                "core.amethys_core_n_a_pas_repondu_3",
                &[("n1", &(format!("{:.1}", timeout.as_secs_f32())).to_string())],
            )
        })?
        .map_err(|error| error.to_string())?;

        match response.result {
            Ok(IpcResponsePayload::Pong) => Ok(()),
            Ok(other) => Err(crate::locale::tf(
                "core.reponse_ping_ipc_inattendue",
                &[("other", &(format!("{:?}", other)).to_string())],
            )),
            Err(error) => Err(format!("{} : {}", error.code, error.message)),
        }
    })
}

/// Removes one saved library entry through the Core-owned storage service.
pub fn remove_game(id: &str) -> Result<bool, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            crate::locale::tf(
                "core.impossible_de_demarrer_le_client_ipc",
                &[("error", &(error).to_string())],
            )
        })?;

    runtime.block_on(async {
        #[cfg(windows)]
        let mut stream = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            transport::connect(r"\\.\pipe\amethys-core"),
        )
        .await
        .map_err(|_| crate::locale::t("core.delai_depasse_lors_de_la_connexion_2"))?
        .map_err(|error| error.to_string())?;

        #[cfg(unix)]
        let mut stream = {
            let directory = amethys_config::data_directory().map_err(|error| {
                crate::locale::tf(
                    "core.dossier_de_donnees_amethys_indisponible",
                    &[("error", &(error).to_string())],
                )
            })?;
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                transport::connect(directory.join("amethys.sock")),
            )
            .await
            .map_err(|_| crate::locale::t("core.delai_depasse_lors_de_la_connexion_2"))?
            .map_err(|error| error.to_string())?
        };

        let response = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            send_request(
                &mut stream,
                IpcRequest::new(IpcCommand::RemoveGame { id: id.to_owned() }),
            ),
        )
        .await
        .map_err(|_| crate::locale::t("core.amethys_core_n_a_pas_repondu_4"))?
        .map_err(|error| error.to_string())?;

        match response.result {
            Ok(IpcResponsePayload::GameRemoved { removed }) => Ok(removed),
            Ok(other) => Err(crate::locale::tf(
                "core.reponse_ipc_inattendue",
                &[("other", &(format!("{:?}", other)).to_string())],
            )),
            Err(error) => Err(format!("{} : {}", error.code, error.message)),
        }
    })
}

/// Imports one discovered installation through the Core-owned database.
pub fn add_detected_game(
    detected: &amethys_discovery::DetectedGame,
) -> Result<IpcGameEntry, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            crate::locale::tf(
                "core.impossible_de_demarrer_le_client_ipc",
                &[("error", &(error).to_string())],
            )
        })?;

    runtime.block_on(async {
        #[cfg(windows)]
        let mut stream = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            transport::connect(r"\\.\pipe\amethys-core"),
        )
        .await
        .map_err(|_| crate::locale::t("core.delai_depasse_lors_de_la_connexion_3"))?
        .map_err(|error| error.to_string())?;

        #[cfg(unix)]
        let mut stream = {
            let directory = amethys_config::data_directory().map_err(|error| {
                crate::locale::tf(
                    "core.dossier_de_donnees_amethys_indisponible",
                    &[("error", &(error).to_string())],
                )
            })?;
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                transport::connect(directory.join("amethys.sock")),
            )
            .await
            .map_err(|_| crate::locale::t("core.delai_depasse_lors_de_la_connexion_3"))?
            .map_err(|error| error.to_string())?
        };

        let response = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            send_request(
                &mut stream,
                IpcRequest::new(IpcCommand::AddDetectedGame {
                    name: detected.name.clone(),
                    platform: detected.platform.to_owned(),
                    platform_id: detected.platform_id.clone(),
                    install_path: detected.install_path.to_string_lossy().into_owned(),
                    executable: amethys_discovery::resolve_game_executable(detected)
                        .map(|path| path.to_string_lossy().into_owned()),
                }),
            ),
        )
        .await
        .map_err(|_| crate::locale::t("core.amethys_core_n_a_pas_repondu_4"))?
        .map_err(|error| error.to_string())?;

        match response.result {
            Ok(IpcResponsePayload::GameAdded { game }) => Ok(*game),
            Ok(other) => Err(crate::locale::tf(
                "core.reponse_ipc_inattendue",
                &[("other", &(format!("{:?}", other)).to_string())],
            )),
            Err(error) => Err(format!("{} : {}", error.code, error.message)),
        }
    })
}

/// Saves the executable path for an existing library entry through Core IPC.
pub fn set_game_executable(id: &str, executable: &str) -> Result<IpcGameEntry, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            crate::locale::tf(
                "core.impossible_de_demarrer_le_client_ipc",
                &[("error", &(error).to_string())],
            )
        })?;

    runtime.block_on(async {
        #[cfg(windows)]
        let mut stream = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            transport::connect(r"\\.\pipe\amethys-core"),
        )
        .await
        .map_err(|_| crate::locale::t("core.delai_depasse_lors_de_la_connexion_2"))?
        .map_err(|error| error.to_string())?;

        #[cfg(unix)]
        let mut stream = {
            let directory = amethys_config::data_directory().map_err(|error| {
                crate::locale::tf(
                    "core.dossier_de_donnees_amethys_indisponible",
                    &[("error", &(error).to_string())],
                )
            })?;
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                transport::connect(directory.join("amethys.sock")),
            )
            .await
            .map_err(|_| crate::locale::t("core.delai_depasse_lors_de_la_connexion_2"))?
            .map_err(|error| error.to_string())?
        };

        let response = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            send_request(
                &mut stream,
                IpcRequest::new(IpcCommand::SetGameExecutable {
                    id: id.to_owned(),
                    executable: executable.to_owned(),
                }),
            ),
        )
        .await
        .map_err(|_| crate::locale::t("core.amethys_core_n_a_pas_repondu_4"))?
        .map_err(|error| error.to_string())?;

        match response.result {
            Ok(IpcResponsePayload::GameAdded { game }) => Ok(*game),
            Ok(other) => Err(crate::locale::tf(
                "core.reponse_ipc_inattendue",
                &[("other", &(format!("{:?}", other)).to_string())],
            )),
            Err(error) => Err(format!("{} : {}", error.code, error.message)),
        }
    })
}

/// Resolves an executable location only after replacing the OS-provided path
/// with its canonical target and confirming that target is a regular file.
fn canonical_executable_path(candidate: &std::path::Path) -> Option<std::path::PathBuf> {
    let resolved = candidate.canonicalize().ok()?;
    std::fs::symlink_metadata(&resolved)
        .ok()?
        .file_type()
        .is_file()
        .then_some(resolved)
}

/// Accepts only a regular executable physically contained by a trusted root.
fn validated_agent_executable(
    candidate: &std::path::Path,
    trusted_root: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let metadata = std::fs::symlink_metadata(candidate).ok()?;
    if !metadata.file_type().is_file() {
        return None;
    }

    let trusted_root = trusted_root.canonicalize().ok()?;
    let resolved = candidate.canonicalize().ok()?;
    (resolved.is_file() && resolved.starts_with(trusted_root)).then_some(resolved)
}

/// Finds the agent beside a packaged launcher or in a verified Cargo workspace.
fn find_agent_executable(launcher_executable: &std::path::Path) -> Option<std::path::PathBuf> {
    let launcher = launcher_executable.canonicalize().ok()?;
    let directory = launcher.parent()?;
    #[cfg(windows)]
    let agent_name = "amethys-agent.exe";
    #[cfg(not(windows))]
    let agent_name = "amethys-agent";

    // A packaged build must keep the agent beside the launcher. Do not follow
    // a symlink out of the installation directory.
    let beside_launcher = directory.join(agent_name);
    if let Some(agent) = validated_agent_executable(&beside_launcher, directory) {
        return Some(agent);
    }

    // Development binaries may use the repository-level target directory.
    // Only search it when the ancestor is an actual Amethys Cargo workspace.
    let profile = directory
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .filter(|name| *name == "debug" || *name == "release")
        .unwrap_or("debug");
    for ancestor in directory.ancestors() {
        if !ancestor.join("Cargo.toml").is_file()
            || !ancestor.join("apps/agent/Cargo.toml").is_file()
        {
            continue;
        }
        let target_root = ancestor.join("target");
        let candidate = target_root.join(profile).join(agent_name);
        if let Some(agent) = validated_agent_executable(&candidate, &target_root) {
            return Some(agent);
        }
    }
    None
}

/// Returns the repository root only when this launcher is running from Cargo's
/// development target directory. Packaged installations must never invoke Cargo.
fn development_workspace_root(
    launcher_executable: &std::path::Path,
    manifest_directory: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let manifest_directory = manifest_directory.canonicalize().ok()?;
    let launcher_executable = launcher_executable.canonicalize().ok()?;

    // The desktop preview is a nested Cargo project (apps/desktop), while
    // the agent belongs to the repository workspace. Recognize both the
    // nested target directory and the shared workspace target directory.
    let workspace_root = manifest_directory.ancestors().find_map(|candidate| {
        (candidate.join("Cargo.toml").is_file()
            && candidate.join("apps/agent/Cargo.toml").is_file())
        .then(|| candidate.to_path_buf())
    })?;
    let target_roots = [
        manifest_directory.join("target"),
        workspace_root.join("target"),
    ];
    target_roots
        .iter()
        .filter_map(|target| target.canonicalize().ok())
        .any(|target| launcher_executable.starts_with(target))
        .then_some(workspace_root)
}

/// Process started by this desktop session only; an already-running external Core is never owned.
static OWNED_AGENT: std::sync::OnceLock<std::sync::Mutex<Option<std::process::Child>>> =
    std::sync::OnceLock::new();
static DESKTOP_SHUTTING_DOWN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn owned_agent() -> &'static std::sync::Mutex<Option<std::process::Child>> {
    OWNED_AGENT.get_or_init(|| std::sync::Mutex::new(None))
}

/// Starts a fresh desktop session and permits its background Core startup.
pub fn begin_desktop_session() {
    DESKTOP_SHUTTING_DOWN.store(false, std::sync::atomic::Ordering::Release);
}

/// Prevents background startup work from launching an agent during desktop shutdown.
pub fn begin_desktop_shutdown() {
    DESKTOP_SHUTTING_DOWN.store(true, std::sync::atomic::Ordering::Release);
}

/// Requests a graceful shutdown from any launcher-managed agent on this user's IPC endpoint.
fn request_managed_agent_shutdown() -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            crate::locale::tf(
                "core.impossible_de_demarrer_le_client_ipc",
                &[("error", &(error).to_string())],
            )
        })?;

    runtime.block_on(async {
        #[cfg(windows)]
        let mut stream = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            transport::connect(r"\\.\pipe\amethys-core"),
        )
        .await
        .map_err(|_| crate::locale::t("core.amethys_core_ne_repond_pas_a"))?
        .map_err(|error| error.to_string())?;

        #[cfg(unix)]
        let mut stream = {
            let directory = amethys_config::data_directory().map_err(|error| {
                crate::locale::tf(
                    "core.dossier_de_donnees_amethys_indisponible",
                    &[("error", &(error).to_string())],
                )
            })?;
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                transport::connect(directory.join("amethys.sock")),
            )
            .await
            .map_err(|_| crate::locale::t("core.amethys_core_ne_repond_pas_a"))?
            .map_err(|error| error.to_string())?
        };

        let response = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            send_request(&mut stream, IpcRequest::new(IpcCommand::Shutdown)),
        )
        .await
        .map_err(|_| crate::locale::t("core.amethys_core_n_a_pas_confirme"))?
        .map_err(|error| error.to_string())?;

        match response.result {
            Ok(IpcResponsePayload::Pong) => Ok(()),
            Ok(other) => Err(crate::locale::tf(
                "core.reponse_d_arret_ipc_inattendue",
                &[("other", &(format!("{:?}", other)).to_string())],
            )),
            Err(error) => Err(format!("{} : {}", error.code, error.message)),
        }
    })
}

/// Ends this desktop session while preserving the agent only when requested.
/// Agents started outside the launcher are never terminated by this setting.
pub fn finish_desktop_session(keep_agent_running: bool) {
    if keep_agent_running {
        // Dropping std::process::Child detaches it; it does not kill the process.
        // Do not set DESKTOP_SHUTTING_DOWN: a detached startup worker may still
        // need to finish launching Core after the window itself has closed.
        let child = owned_agent()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        drop(child);
        return;
    }

    begin_desktop_shutdown();
    let child = owned_agent()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    let shutdown_requested = request_managed_agent_shutdown().is_ok();
    if let Some(mut child) = child {
        if shutdown_requested {
            let _ = child.wait();
        } else {
            // Core may refuse shutdown while it supervises active games. Detach
            // rather than killing the supervisor and losing process lifecycle data.
            drop(child);
        }
    }
}

fn terminate_starting_agent(child: &mut std::process::Child) {
    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
    }
    let _ = child.wait();
}

/// Connects to an existing Core or owns the child it starts until the desktop closes.
pub fn list_games_or_start_agent() -> Result<Vec<IpcGameEntry>, String> {
    if DESKTOP_SHUTTING_DOWN.load(std::sync::atomic::Ordering::Acquire) {
        return Err(crate::locale::t("core.fermeture_d_amethys_en_cours"));
    }
    match ping_core_with_timeout(std::time::Duration::from_secs(5)) {
        Ok(()) => list_games(),
        Err(initial_error) => {
            if DESKTOP_SHUTTING_DOWN.load(std::sync::atomic::Ordering::Acquire) {
                return Err(crate::locale::t("core.fermeture_d_amethys_en_cours"));
            }
            let executable = std::env::current_exe().map_err(|error| {
                crate::locale::tf(
                    "core.impossible_de_localiser_le_launcher",
                    &[("error", &(error).to_string())],
                )
            })?;
            let executable = canonical_executable_path(&executable)
                .ok_or_else(|| crate::locale::t("core.le_chemin_du_launcher_ne_designe"))?;
            let is_development_workspace = development_workspace_root(
                &executable,
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
            )
            .is_some();
            // The launcher never invokes Cargo or another build tool at runtime.
            // It starts only a canonical agent binary inside the packaged
            // directory or a verified Amethys workspace target directory.
            let agent_path = find_agent_executable(&executable).ok_or_else(|| {
                if is_development_workspace {
                    crate::locale::tf(
                        "core.amethys_core_est_absent_du_workspace",
                        &[("initial_error", &(initial_error).to_string())],
                    )
                } else {
                    crate::locale::tf(
                        "core.amethys_core_est_inaccessible_et_amethys",
                        &[("initial_error", &(initial_error).to_string())],
                    )
                }
            })?;

            let mut command = std::process::Command::new(&agent_path);
            // Only agents spawned by this desktop session may be shut down by
            // the persisted "keep Core running" preference.
            command.env("AMETHYS_AGENT_LAUNCHER_MANAGED", "1");
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                command.creation_flags(CREATE_NO_WINDOW);
            }
            let mut child = command.spawn().map_err(|error| {
                crate::locale::tf(
                    "core.impossible_de_demarrer_amethys_core_depuis",
                    &[
                        ("n1", &(agent_path.display()).to_string()),
                        ("error", &(error).to_string()),
                    ],
                )
            })?;

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            let mut last_error = initial_error.clone();
            while std::time::Instant::now() < deadline {
                if DESKTOP_SHUTTING_DOWN.load(std::sync::atomic::Ordering::Acquire) {
                    terminate_starting_agent(&mut child);
                    return Err(crate::locale::t("core.fermeture_d_amethys_en_cours"));
                }
                match child.try_wait() {
                    Ok(Some(status)) => {
                        if ping_core_with_timeout(std::time::Duration::from_secs(2)).is_ok() {
                            return list_games();
                        }
                        return Err(crate::locale::tf(
                            "core.amethys_core_s_est_arrete_pendant",
                            &[
                                ("status", &(status).to_string()),
                                ("last_error", &(last_error).to_string()),
                            ],
                        ));
                    }
                    Ok(None) => {}
                    Err(error) => {
                        terminate_starting_agent(&mut child);
                        return Err(crate::locale::tf(
                            "core.impossible_de_verifier_le_processus_amethys",
                            &[("error", &(error).to_string())],
                        ));
                    }
                }

                match ping_core_with_timeout(std::time::Duration::from_secs(2)) {
                    Ok(()) => {
                        let mut owned = owned_agent()
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if DESKTOP_SHUTTING_DOWN.load(std::sync::atomic::Ordering::Acquire) {
                            drop(owned);
                            terminate_starting_agent(&mut child);
                            return Err(crate::locale::t("core.fermeture_d_amethys_en_cours"));
                        }
                        *owned = Some(child);
                        return list_games();
                    }
                    Err(error) => last_error = error,
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            terminate_starting_agent(&mut child);
            Err(crate::locale::tf(
                "core.amethys_core_a_demarre_mais_aucune",
                &[("last_error", &(last_error).to_string())],
            ))
        }
    }
}

/// Sends a Core command over the same local IPC endpoint used by the library.
fn send_core_command(
    command: IpcCommand,
    request_timeout: std::time::Duration,
) -> Result<IpcResponsePayload, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            crate::locale::tf(
                "core.impossible_de_demarrer_le_client_ipc",
                &[("error", &(error).to_string())],
            )
        })?;

    runtime.block_on(async {
        #[cfg(windows)]
        let mut stream = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            transport::connect(r"\\.\pipe\amethys-core"),
        )
        .await
        .map_err(|_| crate::locale::t("core.delai_depasse_lors_de_la_connexion_4"))?
        .map_err(|error| error.to_string())?;

        #[cfg(unix)]
        let mut stream = {
            let directory = amethys_config::data_directory().map_err(|error| {
                crate::locale::tf(
                    "core.dossier_de_donnees_amethys_indisponible",
                    &[("error", &(error).to_string())],
                )
            })?;
            tokio::time::timeout(
                std::time::Duration::from_secs(10),
                transport::connect(directory.join("amethys.sock")),
            )
            .await
            .map_err(|_| crate::locale::t("core.delai_depasse_lors_de_la_connexion_4"))?
            .map_err(|error| error.to_string())?
        };

        let response = tokio::time::timeout(
            request_timeout,
            send_request(&mut stream, IpcRequest::new(command)),
        )
        .await
        .map_err(|_| {
            crate::locale::tf(
                "core.amethys_core_n_a_pas_repondu",
                &[(
                    "n1",
                    &(format!("{:.0}", request_timeout.as_secs_f32())).to_string(),
                )],
            )
        })?
        .map_err(|error| error.to_string())?;

        response
            .result
            .map_err(|error| format!("{} : {}", error.code, error.message))
    })
}

/// Promotes a registered secondary installation to the primary launch location.
pub fn set_primary_game_location(id: &str, path: &str) -> Result<IpcGameEntry, String> {
    match send_core_command(
        IpcCommand::SetPrimaryGameLocation {
            id: id.to_owned(),
            path: path.to_owned(),
        },
        std::time::Duration::from_secs(30),
    )? {
        IpcResponsePayload::GameAdded { game } => Ok(*game),
        other => Err(crate::locale::tf(
            "core.reponse_ipc_inattendue",
            &[("other", &(format!("{:?}", other)).to_string())],
        )),
    }
}

/// Removes a registered secondary installation without deleting any game files.
pub fn remove_secondary_game_location(id: &str, path: &str) -> Result<IpcGameEntry, String> {
    match send_core_command(
        IpcCommand::RemoveSecondaryGameLocation {
            id: id.to_owned(),
            path: path.to_owned(),
        },
        std::time::Duration::from_secs(30),
    )? {
        IpcResponsePayload::GameAdded { game } => Ok(*game),
        other => Err(crate::locale::tf(
            "core.reponse_ipc_inattendue",
            &[("other", &(format!("{:?}", other)).to_string())],
        )),
    }
}

/// Downloads and verifies the public master-catalogue index through Core.
pub fn sync_master_catalog() -> Result<(String, u64), String> {
    match send_core_command(
        IpcCommand::SyncMasterCatalog,
        std::time::Duration::from_secs(180),
    )? {
        IpcResponsePayload::CatalogSynchronized {
            catalog_version,
            game_count,
        } => Ok((catalog_version, game_count)),
        other => Err(crate::locale::tf(
            "core.reponse_ipc_inattendue",
            &[("other", &(format!("{:?}", other)).to_string())],
        )),
    }
}

/// Searches the locally cached public catalogue without opening the database.
pub fn search_master_catalog(
    query: &str,
    limit: usize,
) -> Result<Vec<IpcCatalogSearchEntry>, String> {
    store_debug_log(&crate::locale::tf(
        "core.envoi_recherche_catalogue_query_limit",
        &[
            ("query", &(format!("{:?}", query)).to_string()),
            ("n1", &(limit.clamp(1, 500)).to_string()),
        ],
    ));
    let response = send_core_command(
        IpcCommand::SearchMasterCatalog {
            query: query.to_owned(),
            limit: limit.clamp(1, 500),
        },
        std::time::Duration::from_secs(30),
    );
    match response {
        Ok(IpcResponsePayload::CatalogSearchResults { games }) => {
            store_debug_log(&crate::locale::tf(
                "core.reponse_catalogue_query_resultats",
                &[
                    ("query", &(format!("{:?}", query)).to_string()),
                    ("n1", &(games.len()).to_string()),
                ],
            ));
            Ok(games)
        }
        Ok(other) => {
            store_debug_log(&crate::locale::tf(
                "core.reponse_ipc_inattendue",
                &[("other", &(format!("{:?}", other)).to_string())],
            ));
            Err(crate::locale::tf(
                "core.reponse_ipc_inattendue",
                &[("other", &(format!("{:?}", other)).to_string())],
            ))
        }
        Err(error) => {
            store_debug_log(&crate::locale::tf(
                "core.echec_recherche_query",
                &[
                    ("query", &(format!("{:?}", query)).to_string()),
                    ("error", &(error).to_string()),
                ],
            ));
            Err(error)
        }
    }
}

/// Searches the catalogue with an optional exact genre filter and explicit sort order.
pub fn search_master_catalog_filtered(
    query: &str,
    genre: Option<&str>,
    sort_by_name: bool,
    limit: usize,
) -> Result<Vec<IpcCatalogSearchEntry>, String> {
    store_debug_log(&crate::locale::tf(
        "core.recherche_filtree_query_genre_sort_by",
        &[
            ("query", &(format!("{:?}", query)).to_string()),
            ("genre", &(format!("{:?}", genre)).to_string()),
            ("sort_by_name", &(sort_by_name).to_string()),
            ("n1", &(limit.clamp(1, 500)).to_string()),
        ],
    ));
    match send_core_command(
        IpcCommand::SearchMasterCatalogFiltered {
            query: query.to_owned(),
            genre: genre.map(str::to_owned),
            sort_by_name,
            limit: limit.clamp(1, 500),
        },
        std::time::Duration::from_secs(30),
    )? {
        IpcResponsePayload::CatalogSearchResults { games } => Ok(games),
        other => Err(crate::locale::tf(
            "core.reponse_ipc_inattendue",
            &[("other", &(format!("{:?}", other)).to_string())],
        )),
    }
}

/// Builds a personalized storefront feed from the user's existing local library.
pub fn recommend_master_catalog(
    genres: Vec<String>,
    owned_ids: Vec<u64>,
    owned_names: Vec<String>,
    limit: usize,
) -> Result<Vec<IpcCatalogSearchEntry>, String> {
    match send_core_command(
        IpcCommand::SearchRecommendedCatalog {
            genres,
            owned_ids,
            owned_names,
            limit: limit.clamp(1, 500),
        },
        std::time::Duration::from_secs(30),
    )? {
        IpcResponsePayload::CatalogSearchResults { games } => Ok(games),
        other => Err(crate::locale::tf(
            "core.reponse_ipc_inattendue",
            &[("other", &(format!("{:?}", other)).to_string())],
        )),
    }
}

/// Lists current, recently verified promotions from the offline catalogue index.
pub fn search_master_catalog_promotions(
    limit: usize,
) -> Result<Vec<IpcCatalogSearchEntry>, String> {
    match send_core_command(
        IpcCommand::SearchPromotionsCatalog {
            limit: limit.clamp(1, 500),
        },
        std::time::Duration::from_secs(30),
    )? {
        IpcResponsePayload::CatalogSearchResults { games } => Ok(games),
        other => Err(crate::locale::tf(
            "core.reponse_ipc_inattendue",
            &[("other", &(format!("{:?}", other)).to_string())],
        )),
    }
}

/// Loads a single catalogue detail and its store identities through Core.
pub fn get_master_catalog_game(amethys_id: u64) -> Result<IpcCatalogGameDetail, String> {
    match send_core_command(
        IpcCommand::GetMasterCatalogGame { amethys_id },
        std::time::Duration::from_secs(60),
    )? {
        IpcResponsePayload::CatalogGameDetails { game } => Ok(*game),
        other => Err(crate::locale::tf(
            "core.reponse_ipc_inattendue",
            &[("other", &(format!("{:?}", other)).to_string())],
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(unix)]
    #[test]
    fn debug_log_path_guard_rejects_symbolic_links() {
        let root = std::env::temp_dir().join(format!(
            "amethys-debug-log-symlink-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("target.log");
        let link = root.join("store-debug.log");
        std::fs::write(&target, b"target").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let metadata = std::fs::symlink_metadata(&link).unwrap();
        assert!(is_link_or_reparse_point(&metadata));

        std::fs::remove_file(link).unwrap();
        std::fs::remove_file(target).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[cfg(unix)]
    fn mark_executable(path: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions).unwrap();
    }

    fn fixture() -> (std::path::PathBuf, IpcGameEntry) {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-launch-check-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/game.exe"), b"test executable").unwrap();
        #[cfg(unix)]
        mark_executable(&root.join("bin/game.exe"));
        let game = IpcGameEntry {
            id: "test-game".to_owned(),
            name: "Test Game".to_owned(),
            platform: "Tests".to_owned(),
            platform_id: None,
            catalogue_game_id: Some("3000".to_owned()),
            catalogue_metadata: None,
            install_path: root.to_string_lossy().into_owned(),
            install_locations: Vec::new(),
            executable: Some("bin/game.exe".to_owned()),
        };
        (root, game)
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn steam_launch_does_not_require_local_executable_metadata() {
        let (root, mut game) = fixture();
        game.platform = "Steam".to_owned();
        game.platform_id = Some("570".to_owned());
        game.executable = None;

        assert_eq!(launch_block_reason(&game), None);
        assert!(resolve_launch_executable(&game).is_err());

        game.install_path = root.join("missing-install").to_string_lossy().into_owned();
        assert!(launch_block_reason(&game).is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn steam_multi_install_fallback_still_requires_a_valid_executable() {
        let (root, mut game) = fixture();
        game.platform = "Steam".to_owned();
        game.platform_id = Some("570".to_owned());
        game.install_locations = vec![
            root.to_string_lossy().into_owned(),
            root.join("secondary").to_string_lossy().into_owned(),
        ];
        game.executable = None;

        assert_eq!(steam_launch_app_id(&game), None);
        assert!(launch_block_reason(&game).is_some());

        // With executable metadata present, a multi-install Steam entry must
        // fall back to the selected local copy instead of the Steam URI handler.
        game.executable = Some("bin/game.exe".to_owned());
        assert_eq!(launch_block_reason(&game), None);
        let (resolved_root, resolved_executable) = resolve_launch_executable(&game).unwrap();
        assert_eq!(resolved_root, root.canonicalize().unwrap());
        assert_eq!(
            resolved_executable,
            root.join("bin/game.exe").canonicalize().unwrap()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn steam_launch_requires_a_numeric_app_id_and_single_installation() {
        let (root, mut game) = fixture();
        game.platform = "Steam".to_owned();
        game.platform_id = Some("570".to_owned());
        assert_eq!(steam_launch_app_id(&game), Some(570));

        game.platform_id = Some("steam://run/570".to_owned());
        assert_eq!(steam_launch_app_id(&game), None);

        game.platform_id = Some("0".to_owned());
        assert_eq!(steam_launch_app_id(&game), None);

        // Restore a valid Steam identity before checking the single-install case.
        game.platform_id = Some("570".to_owned());

        // The primary path lives in install_path. A single secondary
        // location therefore means two physical installations.
        game.install_locations = vec![root.join("secondary").to_string_lossy().into_owned()];
        assert_eq!(steam_launch_app_id(&game), None);

        game.install_locations
            .push(root.join("tertiary").to_string_lossy().into_owned());
        assert_eq!(steam_launch_app_id(&game), None);

        game.install_locations.clear();
        assert_eq!(steam_launch_app_id(&game), Some(570));
        game.platform = "Epic Games".to_owned();
        assert_eq!(steam_launch_app_id(&game), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn absolute_executable_from_primary_install_resolves_in_selected_secondary_install() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "amethys-multi-install-{}-{nonce}",
            std::process::id()
        ));
        let primary = base.join("primary");
        let secondary = base.join("secondary");
        std::fs::create_dir_all(primary.join("bin")).unwrap();
        std::fs::create_dir_all(secondary.join("bin")).unwrap();
        std::fs::write(primary.join("bin/game.exe"), b"primary").unwrap();
        std::fs::write(secondary.join("bin/game.exe"), b"secondary").unwrap();
        #[cfg(unix)]
        {
            mark_executable(&primary.join("bin/game.exe"));
            mark_executable(&secondary.join("bin/game.exe"));
        }

        let game = IpcGameEntry {
            id: "multi-install".to_owned(),
            name: "Multi Install".to_owned(),
            platform: "Tests".to_owned(),
            platform_id: Some("42".to_owned()),
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: secondary.to_string_lossy().into_owned(),
            install_locations: vec![
                primary.to_string_lossy().into_owned(),
                secondary.to_string_lossy().into_owned(),
            ],
            executable: Some(primary.join("bin/game.exe").to_string_lossy().into_owned()),
        };

        let (resolved_root, resolved_executable) = resolve_launch_executable(&game).unwrap();
        assert_eq!(resolved_root, secondary.canonicalize().unwrap());
        assert_eq!(
            resolved_executable,
            secondary.join("bin/game.exe").canonicalize().unwrap()
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn launches_surviving_secondary_when_primary_install_is_missing() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "amethys-recover-secondary-{}-{nonce}",
            std::process::id()
        ));
        let missing_primary = base.join("old-primary");
        let secondary = base.join("secondary");
        std::fs::create_dir_all(secondary.join("bin")).unwrap();
        std::fs::write(secondary.join("bin/game.exe"), b"secondary").unwrap();
        #[cfg(unix)]
        mark_executable(&secondary.join("bin/game.exe"));

        let game = IpcGameEntry {
            id: "recoverable".to_owned(),
            name: "Recoverable".to_owned(),
            platform: "Tests".to_owned(),
            platform_id: Some("42".to_owned()),
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: missing_primary.to_string_lossy().into_owned(),
            install_locations: vec![
                missing_primary.to_string_lossy().into_owned(),
                secondary.to_string_lossy().into_owned(),
            ],
            executable: Some(
                missing_primary
                    .join("bin/game.exe")
                    .to_string_lossy()
                    .into_owned(),
            ),
        };

        let mut selected = game.clone();
        selected.install_path = secondary.to_string_lossy().into_owned();
        let (root, executable) = resolve_launch_executable(&selected).unwrap();
        assert_eq!(root, secondary.canonicalize().unwrap());
        assert_eq!(
            executable,
            secondary.join("bin/game.exe").canonicalize().unwrap()
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn canonical_executable_path_accepts_only_real_files() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-canonical-executable-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let executable = root.join(if cfg!(windows) { "agent.exe" } else { "agent" });
        std::fs::write(&executable, b"agent").unwrap();
        assert_eq!(
            canonical_executable_path(&executable),
            Some(executable.canonicalize().unwrap())
        );
        assert_eq!(canonical_executable_path(&root), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_agent_outside_packaged_launcher_directory() {
        let root =
            std::env::temp_dir().join(format!("amethys-agent-symlink-{}", std::process::id()));
        let launcher_dir = root.join("installed");
        let outside_dir = root.join("outside");
        std::fs::create_dir_all(&launcher_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();
        let launcher = launcher_dir.join("amethys-launcher");
        let agent = launcher_dir.join("amethys-agent");
        let outside_agent = outside_dir.join("amethys-agent");
        std::fs::write(&launcher, b"launcher").unwrap();
        std::fs::write(&outside_agent, b"outside agent").unwrap();
        std::os::unix::fs::symlink(&outside_agent, &agent).unwrap();

        assert_eq!(find_agent_executable(&launcher), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn development_workspace_is_detected_only_for_cargo_target_binaries() {
        let root =
            std::env::temp_dir().join(format!("amethys-dev-workspace-{}", std::process::id()));
        let manifest = root.join("apps/desktop");
        let target_launcher = manifest.join("target/release/amethys-launcher");
        std::fs::create_dir_all(target_launcher.parent().unwrap()).unwrap();
        std::fs::create_dir_all(root.join("apps/agent")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[workspace]").unwrap();
        std::fs::write(root.join("apps/agent/Cargo.toml"), "[package]").unwrap();
        std::fs::write(&target_launcher, b"launcher").unwrap();

        assert_eq!(
            development_workspace_root(&target_launcher, &manifest),
            Some(root.canonicalize().unwrap())
        );

        let shared_target_launcher = root.join("target/release/amethys-launcher");
        std::fs::create_dir_all(shared_target_launcher.parent().unwrap()).unwrap();
        std::fs::write(&shared_target_launcher, b"launcher").unwrap();
        assert_eq!(
            development_workspace_root(&shared_target_launcher, &manifest),
            Some(root.canonicalize().unwrap())
        );

        let installed_launcher = root.join("installed/amethys-launcher.exe");
        std::fs::create_dir_all(installed_launcher.parent().unwrap()).unwrap();
        std::fs::write(&installed_launcher, b"launcher").unwrap();
        assert_eq!(
            development_workspace_root(&installed_launcher, &manifest),
            None
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn finds_agent_in_parent_workspace_target_directory() {
        let root =
            std::env::temp_dir().join(format!("amethys-agent-search-{}", std::process::id()));
        let launcher_dir = root.join("prototypes/preview/target/release");
        let agent_dir = root.join("target/release");
        std::fs::create_dir_all(&launcher_dir).unwrap();
        std::fs::create_dir_all(&agent_dir).unwrap();
        std::fs::create_dir_all(root.join("apps/agent")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[workspace]").unwrap();
        std::fs::write(root.join("apps/agent/Cargo.toml"), "[package]").unwrap();
        let launcher = launcher_dir.join(if cfg!(windows) {
            "amethys-launcher.exe"
        } else {
            "amethys-launcher"
        });
        let agent = agent_dir.join(if cfg!(windows) {
            "amethys-agent.exe"
        } else {
            "amethys-agent"
        });
        std::fs::write(&launcher, b"launcher").unwrap();
        std::fs::write(&agent, b"agent").unwrap();

        assert_eq!(
            find_agent_executable(&launcher),
            Some(agent.canonicalize().unwrap())
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prefers_agent_beside_launcher() {
        let root = std::env::temp_dir().join(format!("amethys-agent-local-{}", std::process::id()));
        let directory = root.join("release");
        std::fs::create_dir_all(&directory).unwrap();
        let launcher = directory.join(if cfg!(windows) {
            "amethys-launcher.exe"
        } else {
            "amethys-launcher"
        });
        let agent = directory.join(if cfg!(windows) {
            "amethys-agent.exe"
        } else {
            "amethys-agent"
        });
        std::fs::write(&launcher, b"launcher").unwrap();
        std::fs::write(&agent, b"agent").unwrap();

        assert_eq!(
            find_agent_executable(&launcher),
            Some(agent.canonicalize().unwrap())
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn steam_app_id_rejects_non_numeric_or_zero_values() {
        let (root, mut game) = fixture();
        game.platform = "steam".to_owned();
        game.install_locations.clear();

        game.platform_id = Some("12345".to_owned());
        assert_eq!(steam_launch_app_id(&game), Some(12345));

        game.platform_id = Some("12345;whoami".to_owned());
        assert_eq!(steam_launch_app_id(&game), None);

        game.platform_id = Some("0".to_owned());
        assert_eq!(steam_launch_app_id(&game), None);

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn debug_log_messages_are_bounded_and_cannot_forge_lines() {
        let sanitized = sanitize_debug_log_message("safe\nforged\r\tline");
        assert_eq!(sanitized, "safeforged line");
        let oversized = "x".repeat(MAX_DEBUG_LOG_MESSAGE_CHARS + 100);
        assert_eq!(
            sanitize_debug_log_message(&oversized).len(),
            MAX_DEBUG_LOG_MESSAGE_CHARS
        );
    }

    #[test]
    fn resolves_executable_inside_install_root() {
        let (root, game) = fixture();
        let resolved = resolve_launch_executable(&game).unwrap();
        assert_eq!(resolved.0, root.canonicalize().unwrap());
        assert!(resolved.1.ends_with("bin/game.exe"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_parent_directory_traversal() {
        let (root, mut game) = fixture();
        game.executable = Some("../outside.exe".to_owned());
        assert!(resolve_launch_executable(&game).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn launch_block_reason_explains_missing_executable_configuration() {
        let (root, mut game) = fixture();
        game.executable = None;
        assert_eq!(
            launch_block_reason(&game).as_deref(),
            Some(crate::locale::t("core.aucun_executable_n_est_configure_pour").as_str())
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn launch_block_reason_explains_rejected_relative_path() {
        let (root, mut game) = fixture();
        game.executable = Some("../outside.exe".to_owned());
        assert_eq!(
            launch_block_reason(&game).as_deref(),
            Some(crate::locale::t("core.chemin_d_executable_relatif_non_sur").as_str())
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_absolute_executable_outside_install_root() {
        let (root, mut game) = fixture();
        let outside = root.parent().unwrap().join("outside-amethys-test.exe");
        std::fs::write(&outside, b"outside").unwrap();
        game.executable = Some(outside.to_string_lossy().into_owned());
        assert!(resolve_launch_executable(&game).is_err());
        std::fs::remove_file(outside).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_that_escapes_install_root() {
        let (root, mut game) = fixture();
        let outside = root
            .parent()
            .unwrap()
            .join(format!("amethys-outside-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("escape.exe"), b"outside").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("bin/linked")).unwrap();
        game.executable = Some("bin/linked/escape.exe".to_owned());
        assert!(resolve_launch_executable(&game).is_err());
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn rejects_non_executable_windows_file_extensions() {
        let (root, mut game) = fixture();
        let text_file = root.join("bin/readme.txt");
        std::fs::write(&text_file, b"not an executable").unwrap();
        game.executable = Some("bin/readme.txt".to_owned());

        let error = launch_block_reason(&game).expect("text file must not be launchable");
        assert!(error.contains("droits d'exécution"));

        game.executable = Some("bin/game.exe".to_owned());
        assert_eq!(launch_block_reason(&game), None);

        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rejects_regular_file_without_execute_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let (root, game) = fixture();
        let executable = root.join("bin/game.exe");
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o644);
        std::fs::set_permissions(&executable, permissions).unwrap();

        let error = launch_block_reason(&game).expect("non-executable file must be rejected");
        assert!(crate::locale::t(&error).contains("droits d'exécution"));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_missing_executable() {
        let (root, mut game) = fixture();
        game.executable = Some("bin/missing.exe".to_owned());
        assert!(resolve_launch_executable(&game).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn keeping_core_running_does_not_cancel_an_in_flight_startup() {
        super::begin_desktop_session();
        super::finish_desktop_session(true);
        assert!(
            !super::DESKTOP_SHUTTING_DOWN.load(std::sync::atomic::Ordering::Acquire),
            "the detached startup worker must be allowed to finish launching Core",
        );
    }
}
