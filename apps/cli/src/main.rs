use amethys_ipc::{IpcCommand, IpcCoreStatus, IpcRequest, IpcResponsePayload, send_request};
use std::error::Error;

#[cfg(any(unix, windows))]
use amethys_ipc::transport::{self, BoxedIpcStream};

fn print_help() {
    println!(
        "Amethys Launcher — contrôle en ligne de commande

USAGE:
    amethysctl <COMMANDE>

COMMANDES:
    ping                              Vérifie que le cœur Amethys répond
    status                            Affiche l'état du cœur
    games                             Liste la bibliothèque Amethys
    games list --platform <nom>       Filtre la bibliothèque par plateforme
    games list [--json]                Exporte la bibliothèque au format JSON versionné
    games locations <id> [--json]     Affiche les emplacements connus d'un jeu
    games list --platform <nom> --json Exporte un filtre de plateforme au format JSON
    games search <terme> [--json]     Recherche dans la bibliothèque Amethys
    games scan [--verbose|--json]      Détecte les jeux sans les importer
    games import <appid>              Importe un jeu Steam par son App ID
    games import <plateforme> <id>    Importe un jeu détecté par plateforme et ID
    games import-all                  Importe les jeux détectés non encore enregistrés
    games import-all --dry-run        Prévisualise les ajouts sans modifier la bibliothèque
    games import-all --dry-run --json Exporte le plan d'import au format JSON versionné
    games verify [--json]             Vérifie les chemins sans modifier les installations
    games launch <id>                 Lance via le client officiel si possible, sinon l'exécutable vérifié
    games set-executable <id> <chemin> Configure l'exécutable d'un jeu importé
    games set-primary-location <id> <chemin> Change la copie principale
    games remove-location <id> <chemin> Supprime une copie secondaire enregistrée
    games add <nom> <plateforme> <dossier> [exécutable]
    games remove <id>                 Retire un jeu de la bibliothèque Amethys
    catalog sync                      Télécharge et vérifie l'index catalogue mondial
    catalog search <terme> [--genre <genre>] [--sort name|relevance] [--limit N] [--json]
    catalog show <amethys-id> [--json] Affiche une fiche détaillée (texte ou JSON)
    catalog promotions [limite] [--json] Liste les promotions officielles vérifiées

OPTIONS:
    -h, --help                        Affiche cette aide
    -V, --version                     Affiche la version

ENVIRONNEMENT:
    AMETHYS_DATA_DIR                  Remplace le dossier de données par défaut
    AMETHYS_EA_LIBRARY_ROOTS          Racines EA personnalisées séparées par des points-virgules"
    );
}

/// Parses the optional, read-only import-plan mode for a batch import.
fn parse_import_all_arguments(arguments: &[String]) -> Result<Option<(bool, bool)>, &'static str> {
    if arguments.len() < 2 || arguments[0] != "games" || arguments[1] != "import-all" {
        return Ok(None);
    }

    let mut dry_run = false;
    let mut json = false;
    for argument in &arguments[2..] {
        match argument.as_str() {
            "--dry-run" if !dry_run => dry_run = true,
            "--json" if !json => json = true,
            "--dry-run" => {
                return Err("L'option --dry-run ne doit être indiquée qu'une seule fois.");
            }
            "--json" => return Err("L'option --json ne doit être indiquée qu'une seule fois."),
            _ => return Err("Utilisation : amethysctl games import-all [--dry-run [--json]]."),
        }
    }
    if json && !dry_run {
        return Err(
            "L'option --json nécessite --dry-run pour éviter de mélanger JSON et messages d'import.",
        );
    }

    Ok(Some((dry_run, json)))
}

fn parse_command(argument: Option<&str>) -> Result<IpcCommand, &'static str> {
    match argument {
        Some("ping") => Ok(IpcCommand::Ping),
        Some("status") => Ok(IpcCommand::GetStatus),
        Some("games") => Ok(IpcCommand::ListGames),
        Some("catalog-sync") => Ok(IpcCommand::SyncMasterCatalog),
        _ => Err(
            "Commande inconnue. Utilise « amethysctl --help » pour afficher les commandes disponibles.",
        ),
    }
}

#[cfg(unix)]
async fn connect_to_core() -> Result<BoxedIpcStream, Box<dyn Error>> {
    Ok(transport::connect(amethys_config::data_directory()?.join("amethys.sock")).await?)
}

#[cfg(windows)]
async fn connect_to_core() -> Result<BoxedIpcStream, Box<dyn Error>> {
    Ok(transport::connect(r"\\.\pipe\amethys-core").await?)
}

#[cfg(not(any(unix, windows)))]
async fn connect_to_core() -> Result<BoxedIpcStream, Box<dyn Error>> {
    Err("La communication locale avec Amethys n'est pas disponible sur ce système.".into())
}

/// Sends one local command with bounded connection and response times.
async fn request_core(command: IpcCommand) -> Result<amethys_ipc::IpcResponse, Box<dyn Error>> {
    let mut connection = tokio::time::timeout(std::time::Duration::from_secs(5), connect_to_core())
        .await
        .map_err(|_| {
            "Délai dépassé : impossible de se connecter au cœur Amethys après 5 secondes."
                .to_owned()
        })?
        .map_err(|error| format!("Connexion au cœur Amethys impossible : {error}"))?;

    let response = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        send_request(&mut connection, IpcRequest::new(command)),
    )
    .await
    .map_err(|_| "Le cœur Amethys n'a pas répondu dans le délai de 15 secondes.".to_owned())?
    .map_err(|error| format!("Échange IPC avec le cœur Amethys impossible : {error}"))?;

    Ok(response)
}

/// Formats a price from an explicit minor-unit exponent without conversion.
fn format_catalog_price_with_exponent(minor: u64, currency: &str, exponent: u8) -> String {
    if minor == 0 {
        return "Gratuit".to_owned();
    }
    let decimals = exponent.min(4) as u32;
    let divisor = 10_u64.pow(decimals);
    let whole = minor / divisor;
    if decimals == 0 {
        format!("{whole} {currency}")
    } else {
        format!(
            "{whole}.{:0width$} {currency}",
            minor % divisor,
            width = decimals as usize
        )
    }
}

/// Formats promotion amounts using the ISO currency's conventional minor unit.
fn format_catalog_price(minor: u64, currency: &str) -> String {
    let decimals = match currency {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX"
        | "UYI" | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        "CLF" | "UYW" => 4,
        _ => 2,
    };
    format_catalog_price_with_exponent(minor, currency, decimals)
}

fn status_label(status: IpcCoreStatus) -> &'static str {
    match status {
        IpcCoreStatus::Created => "créé, mais pas encore démarré",
        IpcCoreStatus::Running => "en fonctionnement",
        IpcCoreStatus::Stopping => "en cours d'arrêt",
        IpcCoreStatus::Stopped => "arrêté",
    }
}

const MAX_CLI_ARGUMENT_COUNT: usize = 64;
const MAX_CLI_ARGUMENT_BYTES: usize = 16 * 1024;

/// Converts OS arguments without panicking on non-Unicode input and rejects
/// pathological argument counts or lengths before command parsing.
fn collect_cli_arguments(
    arguments: impl IntoIterator<Item = std::ffi::OsString>,
) -> Result<Vec<String>, &'static str> {
    let mut collected = Vec::new();
    for argument in arguments {
        if collected.len() >= MAX_CLI_ARGUMENT_COUNT {
            return Err("Trop d'arguments pour une commande Amethys.");
        }
        let argument = argument
            .into_string()
            .map_err(|_| "Un argument de commande n'est pas encodé en UTF-8.")?;
        if argument.len() > MAX_CLI_ARGUMENT_BYTES {
            return Err("Un argument de commande dépasse la taille maximale autorisée.");
        }
        collected.push(argument);
    }
    Ok(collected)
}

fn parse_arguments(arguments: &[String]) -> Result<IpcCommand, &'static str> {
    match arguments {
        [command] => parse_command(Some(command)),
        [group, action] if group == "games" && action == "list" => Ok(IpcCommand::ListGames),
        [group, action] if group == "catalog" && action == "sync" => {
            Ok(IpcCommand::SyncMasterCatalog)
        }
        [group, action] if group == "catalog" && action == "promotions" => {
            Ok(IpcCommand::SearchPromotionsCatalog { limit: 50 })
        }
        [group, action, limit] if group == "catalog" && action == "promotions" => {
            let limit = limit
                .parse::<usize>()
                .map_err(|_| "La limite doit être un entier entre 1 et 500.")?;
            if !(1..=500).contains(&limit) {
                return Err("La limite doit être un entier entre 1 et 500.");
            }
            Ok(IpcCommand::SearchPromotionsCatalog { limit })
        }
        [group, action, query] if group == "catalog" && action == "search" => {
            Ok(IpcCommand::SearchMasterCatalog {
                query: query.clone(),
                limit: 50,
            })
        }
        [group, action, id] if group == "catalog" && action == "show" => {
            let amethys_id = id
                .parse::<u64>()
                .map_err(|_| "L'identifiant Amethys doit être un entier positif.")?;
            if amethys_id == 0 {
                return Err("L'identifiant Amethys doit être un entier positif.");
            }
            Ok(IpcCommand::GetMasterCatalogGame { amethys_id })
        }
        [group, action, name, platform, install_path] if group == "games" && action == "add" => {
            Ok(IpcCommand::AddGame {
                name: name.clone(),
                platform: platform.clone(),
                install_path: install_path.clone(),
                executable: None,
            })
        }
        [group, action, name, platform, install_path, executable]
            if group == "games" && action == "add" =>
        {
            Ok(IpcCommand::AddGame {
                name: name.clone(),
                platform: platform.clone(),
                install_path: install_path.clone(),
                executable: Some(executable.clone()),
            })
        }
        [group, action, id] if group == "games" && action == "remove" => {
            Ok(IpcCommand::RemoveGame { id: id.clone() })
        }
        [group, action, id, executable] if group == "games" && action == "set-executable" => {
            Ok(IpcCommand::SetGameExecutable {
                id: id.clone(),
                executable: executable.clone(),
            })
        }
        _ => Err(
            "Utilisation : amethysctl games add <nom> <plateforme> <dossier> [executable] | games set-executable <id> <chemin> | games set-primary-location <id> <chemin> | games remove-location <id> <chemin> | games remove <id> | games scan | games import <appid> | games import <plateforme> <id> | games import-all | games verify [--json]",
        ),
    }
}

/// Compares saved and detected installation paths after resolving aliases.
/// Windows paths are case-insensitive; other platforms retain native path rules.
fn same_install_location(saved: &str, detected: &std::path::Path) -> bool {
    let saved = std::path::Path::new(saved);
    let saved = saved.canonicalize().unwrap_or_else(|_| saved.to_path_buf());
    let detected = detected
        .canonicalize()
        .unwrap_or_else(|_| detected.to_path_buf());

    #[cfg(windows)]
    {
        saved
            .to_string_lossy()
            .eq_ignore_ascii_case(&detected.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        saved == detected
    }
}

fn game_is_already_imported(
    saved_games: &[amethys_ipc::IpcGameEntry],
    detected: &amethys_discovery::DetectedGame,
) -> bool {
    saved_games.iter().any(|saved| {
        if !saved.platform.eq_ignore_ascii_case(detected.platform) {
            return false;
        }

        match (&saved.platform_id, &detected.platform_id) {
            // A known platform identity is authoritative: a different ID must
            // not be hidden merely because a launcher reports the same path.
            (Some(saved_id), Some(detected_id)) => saved_id == detected_id,
            // Fall back to the installation path only when at least one
            // observation has no stable platform ID.
            _ => {
                same_install_location(&saved.install_path, &detected.install_path)
                    || saved
                        .install_locations
                        .iter()
                        .any(|location| same_install_location(location, &detected.install_path))
            }
        }
    })
}

async fn load_saved_games() -> Result<Vec<amethys_ipc::IpcGameEntry>, Box<dyn Error>> {
    let response = request_core(IpcCommand::ListGames).await.map_err(|error| {
        format!(
            "Impossible de joindre Amethys. Vérifie que le programme fonctionne. Détail : {error}"
        )
    })?;

    match response.result {
        Ok(IpcResponsePayload::Games { games }) => Ok(games),
        Err(remote_error) => Err(format!(
            "Impossible de vérifier la bibliothèque ({}): {}",
            remote_error.code, remote_error.message
        )
        .into()),
        Ok(_) => Err("Amethys a envoyé une réponse inattendue en lisant la bibliothèque.".into()),
    }
}

/// Parses the read-only installation-location lookup command.
fn parse_game_locations_arguments(
    arguments: &[String],
) -> Result<Option<(String, bool)>, &'static str> {
    if arguments.len() < 2 || arguments[0] != "games" || arguments[1] != "locations" {
        return Ok(None);
    }
    let values = &arguments[2..];
    let (id, json) = match values {
        [id] if !id.starts_with("--") => (id, false),
        [id, flag] if !id.starts_with("--") && flag == "--json" => (id, true),
        [flag, id] if flag == "--json" && !id.starts_with("--") => (id, true),
        _ => return Err("Utilisation : amethysctl games locations <id> [--json]."),
    };
    if id.trim().is_empty() {
        return Err("Indique l'identifiant local du jeu.");
    }
    Ok(Some((id.trim().to_owned(), json)))
}

fn unique_install_locations(game: &amethys_ipc::IpcGameEntry) -> Vec<String> {
    let mut locations = Vec::new();
    for path in std::iter::once(&game.install_path).chain(game.install_locations.iter()) {
        if !locations
            .iter()
            .any(|known: &String| same_install_location(known, std::path::Path::new(path)))
        {
            locations.push(path.clone());
        }
    }
    locations
}

fn build_game_locations_report(game: &amethys_ipc::IpcGameEntry) -> serde_json::Value {
    let locations = unique_install_locations(game);
    serde_json::json!({
        "schema_version": 1,
        "read_only": true,
        "game_id": game.id,
        "game_name": game.name,
        "primary_location": game.install_path,
        "total_locations": locations.len(),
        "locations": locations.iter().enumerate().map(|(index, path)| serde_json::json!({
            "path": path,
            "primary": index == 0,
        })).collect::<Vec<_>>(),
    })
}

/// Displays every known installation location for one local library entry.
async fn show_game_locations(id: &str, json_output: bool) -> Result<(), Box<dyn Error>> {
    let games = load_saved_games().await?;
    let game = games.iter().find(|game| game.id == id).ok_or_else(|| {
        format!("Aucun jeu de la bibliothèque ne correspond à l'identifiant « {id} ».")
    })?;
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&build_game_locations_report(game))?
        );
    } else {
        println!("{} ({})", game.name, game.id);
        let locations = unique_install_locations(game);
        for (index, path) in locations.iter().enumerate() {
            println!(
                "  {} {}",
                if index == 0 {
                    "Principale :"
                } else {
                    "Copie     :"
                },
                path
            );
        }
        println!("{} emplacement(s) enregistré(s).", locations.len());
    }
    Ok(())
}

/// Filters the saved library by platform name without changing stored entries.
fn filter_games_by_platform<'a>(
    games: &'a [amethys_ipc::IpcGameEntry],
    platform: &str,
) -> Vec<&'a amethys_ipc::IpcGameEntry> {
    let platform = platform.trim();
    if platform.is_empty() {
        return Vec::new();
    }
    games
        .iter()
        .filter(|game| game.platform.eq_ignore_ascii_case(platform))
        .collect()
}

/// Formats the primary and secondary install paths consistently for CLI output.
fn format_install_locations(game: &amethys_ipc::IpcGameEntry) -> String {
    let mut locations = Vec::with_capacity(1 + game.install_locations.len());
    for path in std::iter::once(&game.install_path).chain(game.install_locations.iter()) {
        if !locations
            .iter()
            .any(|known: &String| same_install_location(known, std::path::Path::new(path)))
        {
            locations.push(path.clone());
        }
    }
    if locations.len() <= 1 {
        return game.install_path.clone();
    }
    locations
        .iter()
        .enumerate()
        .map(|(index, path)| {
            format!(
                "{}: {}",
                if index == 0 { "principal" } else { "copie" },
                path
            )
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn build_games_list_report(games: &[amethys_ipc::IpcGameEntry]) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 1,
        "read_only": true,
        "total_games": games.len(),
        "games": games,
    })
}

fn print_games_json(games: &[amethys_ipc::IpcGameEntry]) -> Result<(), Box<dyn Error>> {
    println!(
        "{}",
        serde_json::to_string_pretty(&build_games_list_report(games))?
    );
    Ok(())
}

async fn list_games_json(platform: Option<&str>) -> Result<(), Box<dyn Error>> {
    let games = load_saved_games().await?;
    if let Some(platform) = platform {
        if platform.trim().is_empty() {
            return Err(
                "Indique une plateforme : amethysctl games list --platform <nom> --json.".into(),
            );
        }
        let matches = filter_games_by_platform(&games, platform)
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        return print_games_json(&matches);
    }
    print_games_json(&games)
}

async fn list_games_for_platform(platform: &str) -> Result<(), Box<dyn Error>> {
    if platform.trim().is_empty() {
        return Err("Indique une plateforme : amethysctl games list --platform <nom>.".into());
    }
    let games = load_saved_games().await?;
    let matches = filter_games_by_platform(&games, platform);
    if matches.is_empty() {
        println!(
            "Aucun jeu enregistré pour la plateforme « {} ».",
            platform.trim()
        );
        return Ok(());
    }
    println!(
        "{} jeu(x) enregistré(s) sur {} :",
        matches.len(),
        platform.trim()
    );
    for game in matches {
        println!(
            "- {}{} — {} — ID interne : {}",
            game.name,
            game.platform_id
                .as_deref()
                .map(|id| format!(" — ID {id}"))
                .unwrap_or_default(),
            format_install_locations(game),
            game.id
        );
    }
    Ok(())
}

/// Searches saved game metadata without requiring any launcher to be running.
/// Every query word must match somewhere in the combined game metadata.
fn search_saved_games<'a>(
    games: &'a [amethys_ipc::IpcGameEntry],
    query: &str,
) -> Vec<&'a amethys_ipc::IpcGameEntry> {
    let terms = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if terms.is_empty() {
        return Vec::new();
    }

    games
        .iter()
        .filter(|game| amethys_ipc::game_matches_search_query(game, query))
        .collect()
}

/// Parses the two supported positions for the optional JSON output flag.
/// Returns None when the arguments do not describe a library search.
fn parse_games_search_arguments(
    arguments: &[String],
) -> Result<Option<(String, bool)>, &'static str> {
    if arguments.len() < 2 || arguments[0] != "games" || arguments[1] != "search" {
        return Ok(None);
    }

    let values = &arguments[2..];
    let json_flag_count = values.iter().filter(|value| *value == "--json").count();
    if json_flag_count > 1 {
        return Err("L'option --json ne doit être indiquée qu'une seule fois.");
    }
    let json_at_start = values.first().is_some_and(|value| value == "--json");
    let json_at_end = values.last().is_some_and(|value| value == "--json");

    let (query_parts, json) = if json_at_start {
        (&values[1..], true)
    } else if json_at_end {
        (&values[..values.len() - 1], true)
    } else {
        if values.iter().any(|value| value == "--json") {
            return Err("Place l'option --json au début ou à la fin de la recherche.");
        }
        (values, false)
    };
    let query = query_parts.join(" ");
    if query.trim().is_empty() {
        return Err("Indique un terme : amethysctl games search <terme> [--json].");
    }

    Ok(Some((query.trim().to_owned(), json)))
}

/// Parses an optional bounded limit and JSON output for verified promotions.
fn parse_catalog_promotions_arguments(
    arguments: &[String],
) -> Result<Option<(usize, bool)>, &'static str> {
    if arguments.len() < 2 || arguments[0] != "catalog" || arguments[1] != "promotions" {
        return Ok(None);
    }

    let values = &arguments[2..];
    let json_flag_count = values.iter().filter(|value| *value == "--json").count();
    if json_flag_count > 1 {
        return Err("L'option --json ne doit être indiquée qu'une seule fois.");
    }
    let json_at_start = values.first().is_some_and(|value| value == "--json");
    let json_at_end = values.last().is_some_and(|value| value == "--json");
    let limit_values = if json_at_start {
        &values[1..]
    } else if json_at_end {
        &values[..values.len() - 1]
    } else {
        if values.iter().any(|value| value == "--json") {
            return Err("Place l'option --json au début ou à la fin de la commande.");
        }
        values
    };
    if limit_values.len() > 1 {
        return Err("Utilisation : amethysctl catalog promotions [limite] [--json].");
    }
    let limit = match limit_values.first() {
        Some(value) => value
            .parse::<usize>()
            .map_err(|_| "La limite doit être un entier entre 1 et 500.")?,
        None => 50,
    };
    if !(1..=500).contains(&limit) {
        return Err("La limite doit être un entier entre 1 et 500.");
    }

    Ok(Some((limit, json_at_start || json_at_end)))
}

fn build_catalog_promotions_report(
    games: &[amethys_ipc::IpcCatalogSearchEntry],
) -> serde_json::Value {
    let total_promotions = games
        .iter()
        .map(|game| game.promotions.len())
        .sum::<usize>();
    serde_json::json!({
        "schema_version": 1,
        "read_only": true,
        "total_games": games.len(),
        "total_promotions": total_promotions,
        "games": games,
    })
}

/// Parses a catalogue detail lookup with an optional JSON flag on either side.
fn parse_catalog_show_arguments(arguments: &[String]) -> Result<Option<(u64, bool)>, &'static str> {
    if arguments.len() < 2 || arguments[0] != "catalog" || arguments[1] != "show" {
        return Ok(None);
    }

    let values = &arguments[2..];
    if values.len() == 1 {
        let id = values[0]
            .parse::<u64>()
            .map_err(|_| "L'identifiant Amethys doit être un entier positif.")?;
        if id == 0 {
            return Err("L'identifiant Amethys doit être un entier positif.");
        }
        return Ok(Some((id, false)));
    }
    if values.len() != 2 {
        return Err("Utilisation : amethysctl catalog show <amethys-id> [--json].");
    }

    let (id, json) = if values[0] == "--json" {
        (&values[1], true)
    } else if values[1] == "--json" {
        (&values[0], true)
    } else {
        return Err("Utilisation : amethysctl catalog show <amethys-id> [--json].");
    };
    let id = id
        .parse::<u64>()
        .map_err(|_| "L'identifiant Amethys doit être un entier positif.")?;
    if id == 0 {
        return Err("L'identifiant Amethys doit être un entier positif.");
    }
    Ok(Some((id, json)))
}

fn build_catalog_game_detail_report(game: &amethys_ipc::IpcCatalogGameDetail) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 1,
        "read_only": true,
        "game": game,
    })
}

fn build_catalog_game_detail_text(game: &amethys_ipc::IpcCatalogGameDetail) -> String {
    use std::fmt::Write as _;

    let mut output = format!("{} (Amethys ID: {})\n", game.name, game.amethys_id);
    if let Some(slug) = game.slug.as_deref() {
        let _ = writeln!(output, "Slug : {slug}");
    }
    for (label, value) in [
        ("Développeur", game.developer.as_deref()),
        ("Éditeur", game.publisher.as_deref()),
    ] {
        if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
            let _ = writeln!(output, "{label} : {value}");
        }
    }
    if let Some(release_date) = game.release_date.as_deref() {
        let _ = writeln!(output, "Sortie : {release_date}");
    }
    if let Some(igdb_id) = game.igdb_id {
        let _ = writeln!(output, "IGDB ID : {igdb_id}");
    }
    if !game.genres.is_empty() {
        let _ = writeln!(output, "Genres : {}", game.genres.join(", "));
    }
    if let Some(summary) = game
        .summary
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        let _ = writeln!(output, "\nRésumé :\n{summary}");
    }
    if !game.source_ids.is_empty() {
        output.push_str("\nIdentités sources :\n");
        for identity in &game.source_ids {
            let _ = writeln!(output, "- {} : {}", identity.source, identity.external_id);
        }
    }
    if !game.stores.is_empty() {
        output.push_str("\nPlateformes et boutiques :\n");
        for store in &game.stores {
            let name = store.name.as_deref().unwrap_or(&store.store);
            let external_id = store
                .external_id
                .as_deref()
                .map(|value| format!(" (ID : {value})"))
                .unwrap_or_default();
            let url = store
                .url
                .as_deref()
                .map(|value| format!(" — {value}"))
                .unwrap_or_default();
            let _ = writeln!(output, "- {name}{external_id}{url}");
        }
    }
    if !game.prices.is_empty() {
        output.push_str("\nPrix régionaux vérifiés :\n");
        for price in &game.prices {
            let current = format_catalog_price_with_exponent(
                price.current_price_minor,
                &price.currency,
                price.minor_unit_exponent,
            );
            let regular = price
                .regular_price_minor
                .filter(|regular| *regular > price.current_price_minor)
                .map(|regular| {
                    format!(
                        " (prix normal : {})",
                        format_catalog_price_with_exponent(
                            regular,
                            &price.currency,
                            price.minor_unit_exponent,
                        )
                    )
                })
                .unwrap_or_default();
            let _ = writeln!(
                output,
                "- {} — {} ({}) : {}{} — vérifié le {} — source : {}\n  {}",
                price.store,
                price.region_country,
                price.currency,
                current,
                regular,
                price.checked_at,
                price.source,
                price.source_url,
            );
        }
    }
    if !game.promotions.is_empty() {
        output.push_str("\nPromotions officielles vérifiées :\n");
        for promotion in &game.promotions {
            let current = format_catalog_price(promotion.current_price_minor, &promotion.currency);
            let regular = format_catalog_price(promotion.regular_price_minor, &promotion.currency);
            let _ = writeln!(
                output,
                "- {} : {} au lieu de {} — valable jusqu'au {} (vérifié le {})\n  {}",
                promotion.store,
                current,
                regular,
                promotion.valid_until,
                promotion.checked_at,
                promotion.source_url
            );
        }
    }
    output
}

async fn show_catalog_game_text(amethys_id: u64) -> Result<(), Box<dyn Error>> {
    let response = request_core(IpcCommand::GetMasterCatalogGame { amethys_id }).await?;
    match response.result {
        Ok(IpcResponsePayload::CatalogGameDetails { game }) => {
            print!("{}", build_catalog_game_detail_text(&game));
            Ok(())
        }
        Err(error) => Err(format!(
            "Lecture de la fiche catalogue impossible ({}): {}",
            error.code, error.message
        )
        .into()),
        Ok(_) => Err("Amethys a envoyé une réponse inattendue pour la fiche catalogue.".into()),
    }
}

async fn show_catalog_game_json(amethys_id: u64) -> Result<(), Box<dyn Error>> {
    let response = request_core(IpcCommand::GetMasterCatalogGame { amethys_id }).await?;
    match response.result {
        Ok(IpcResponsePayload::CatalogGameDetails { game }) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&build_catalog_game_detail_report(&game))?
            );
            Ok(())
        }
        Err(error) => Err(format!(
            "Lecture de la fiche catalogue impossible ({}): {}",
            error.code, error.message
        )
        .into()),
        Ok(_) => Err("Amethys a envoyé une réponse inattendue pour la fiche catalogue.".into()),
    }
}

type CatalogSearchArguments = (String, usize, bool, Option<String>, bool);

/// Parses a multi-word catalogue query, bounded result limit and JSON output flag.
fn parse_catalog_search_arguments(
    arguments: &[String],
) -> Result<Option<CatalogSearchArguments>, &'static str> {
    if arguments.len() < 2 || arguments[0] != "catalog" || arguments[1] != "search" {
        return Ok(None);
    }

    let mut query_parts = Vec::new();
    let mut limit = 50usize;
    let mut json = false;
    let mut limit_seen = false;
    let mut genre = None;
    let mut genre_seen = false;
    let mut sort_by_name = false;
    let mut sort_seen = false;
    let mut index = 2;

    while index < arguments.len() {
        match arguments[index].as_str() {
            "--json" => {
                if json {
                    return Err("L'option --json ne doit être indiquée qu'une seule fois.");
                }
                json = true;
            }
            "--limit" => {
                if limit_seen || index + 1 >= arguments.len() {
                    return Err(
                        "Utilisation : amethysctl catalog search <terme> [--genre <genre>] [--sort name|relevance] [--limit 1..500] [--json].",
                    );
                }
                limit_seen = true;
                index += 1;
                limit = arguments[index]
                    .parse::<usize>()
                    .map_err(|_| "La limite doit être un entier entre 1 et 500.")?;
                if !(1..=500).contains(&limit) {
                    return Err("La limite doit être un entier entre 1 et 500.");
                }
            }
            "--genre" => {
                if genre_seen || index + 1 >= arguments.len() {
                    return Err("L'option --genre nécessite un genre et ne peut être répétée.");
                }
                genre_seen = true;
                index += 1;
                let value = arguments[index].trim();
                if value.is_empty() || value.starts_with("--") || value.len() > 80 {
                    return Err("Le genre doit contenir entre 1 et 80 caractères.");
                }
                genre = Some(value.to_owned());
            }
            "--sort" => {
                if sort_seen || index + 1 >= arguments.len() {
                    return Err(
                        "L'option --sort nécessite name ou relevance et ne peut être répétée.",
                    );
                }
                sort_seen = true;
                index += 1;
                sort_by_name = match arguments[index].as_str() {
                    "name" => true,
                    "relevance" => false,
                    _ => return Err("Le tri doit être name ou relevance."),
                };
            }
            value if value.starts_with("--") => {
                return Err("Option inconnue pour catalog search. Consulte --help.");
            }
            value => query_parts.push(value),
        }
        index += 1;
    }

    let query = query_parts.join(" ");
    if query.trim().is_empty() {
        return Err(
            "Indique un terme : amethysctl catalog search <terme> [--genre <genre>] [--sort name|relevance] [--limit 1..500] [--json].",
        );
    }
    Ok(Some((
        query.trim().to_owned(),
        limit,
        json,
        genre,
        sort_by_name,
    )))
}

fn build_catalog_search_report(
    games: &[amethys_ipc::IpcCatalogSearchEntry],
    query: &str,
    genre: Option<&str>,
    sort_by_name: bool,
) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 1,
        "read_only": true,
        "query": query,
        "genre_filter": genre,
        "sort": if sort_by_name { "name" } else { "relevance" },
        "total_results": games.len(),
        "games": games,
    })
}

fn filter_catalog_search_results(
    mut games: Vec<amethys_ipc::IpcCatalogSearchEntry>,
    genre: Option<&str>,
    sort_by_name: bool,
    limit: usize,
) -> Vec<amethys_ipc::IpcCatalogSearchEntry> {
    if let Some(genre) = genre {
        games.retain(|game| {
            game.genres
                .iter()
                .any(|candidate| candidate.trim().eq_ignore_ascii_case(genre.trim()))
        });
    }
    if sort_by_name {
        games.sort_by(|left, right| {
            left.name
                .to_lowercase()
                .cmp(&right.name.to_lowercase())
                .then_with(|| left.amethys_id.cmp(&right.amethys_id))
        });
    }
    games.truncate(limit);
    games
}

async fn search_catalog(
    query: &str,
    limit: usize,
    json_output: bool,
    genre: Option<&str>,
    sort_by_name: bool,
) -> Result<(), Box<dyn Error>> {
    // Core ranks the full cached index. When a local filter or alternate sort is
    // requested, retrieve the maximum bounded page before applying it locally.
    let response = request_core(IpcCommand::SearchMasterCatalogFiltered {
        query: query.to_owned(),
        genre: genre.map(str::to_owned),
        sort_by_name,
        limit,
    })
    .await?;

    match response.result {
        Ok(IpcResponsePayload::CatalogSearchResults { games }) => {
            let games = filter_catalog_search_results(games, genre, sort_by_name, limit);
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&build_catalog_search_report(
                        &games,
                        query,
                        genre,
                        sort_by_name,
                    ))?
                );
            } else if games.is_empty() {
                let filter_description = genre
                    .map(|value| format!(" dans le genre « {value} »"))
                    .unwrap_or_default();
                println!(
                    "Aucun résultat dans le catalogue mondial{filter_description} pour « {query} »."
                );
            } else {
                println!("Résultats du catalogue mondial pour « {query} » :");
                for game in games {
                    let genres = if game.genres.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", game.genres.join(", "))
                    };
                    println!("- {} (Amethys ID: {}){genres}", game.name, game.amethys_id);
                }
            }
            Ok(())
        }
        Err(error) => Err(format!(
            "Recherche du catalogue impossible ({}): {}",
            error.code, error.message
        )
        .into()),
        Ok(_) => Err("Amethys a envoyé une réponse inattendue pour la recherche catalogue.".into()),
    }
}

async fn list_catalog_promotions(limit: usize, json_output: bool) -> Result<(), Box<dyn Error>> {
    let response = request_core(IpcCommand::SearchPromotionsCatalog { limit }).await?;

    match response.result {
        Ok(IpcResponsePayload::CatalogSearchResults { games }) if json_output => {
            println!(
                "{}",
                serde_json::to_string_pretty(&build_catalog_promotions_report(&games))?
            );
            Ok(())
        }
        Ok(IpcResponsePayload::CatalogSearchResults { games }) if games.is_empty() => {
            println!("Aucune promotion officielle vérifiée actuellement.");
            Ok(())
        }
        Ok(IpcResponsePayload::CatalogSearchResults { games }) => {
            println!("Promotions officielles vérifiées :");
            for game in games {
                for promotion in game.promotions {
                    println!(
                        "- {} — {} : {} au lieu de {}",
                        game.name,
                        promotion.store,
                        format_catalog_price(promotion.current_price_minor, &promotion.currency,),
                        format_catalog_price(promotion.regular_price_minor, &promotion.currency,),
                    );
                    println!(
                        "  Valable jusqu'au {} · vérifié {}",
                        promotion
                            .valid_until
                            .get(..10)
                            .unwrap_or(&promotion.valid_until),
                        promotion
                            .checked_at
                            .get(..10)
                            .unwrap_or(&promotion.checked_at),
                    );
                    println!("  Source officielle : {}", promotion.source_url);
                }
            }
            Ok(())
        }
        Err(error) => Err(format!(
            "Lecture des promotions impossible ({}): {}",
            error.code, error.message
        )
        .into()),
        Ok(_) => Err("Amethys a envoyé une réponse inattendue pour les promotions.".into()),
    }
}

fn build_games_search_report(
    games: &[&amethys_ipc::IpcGameEntry],
    query: &str,
) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 1,
        "read_only": true,
        "query": query,
        "total_results": games.len(),
        "games": games,
    })
}

fn print_games_search_json(
    games: &[&amethys_ipc::IpcGameEntry],
    query: &str,
) -> Result<(), Box<dyn Error>> {
    println!(
        "{}",
        serde_json::to_string_pretty(&build_games_search_report(games, query))?
    );
    Ok(())
}

async fn search_library_json(query: &str) -> Result<(), Box<dyn Error>> {
    if query.trim().is_empty() {
        return Err(
            "Indique un terme à rechercher : amethysctl games search <terme> --json.".into(),
        );
    }
    let games = load_saved_games().await?;
    let matches = search_saved_games(&games, query);
    print_games_search_json(&matches, query.trim())
}

async fn search_library(query: &str) -> Result<(), Box<dyn Error>> {
    if query.trim().is_empty() {
        return Err("Indique un terme à rechercher : amethysctl games search <terme>.".into());
    }

    let games = load_saved_games().await?;
    let matches = search_saved_games(&games, query);
    if matches.is_empty() {
        println!("Aucun jeu ne correspond à « {} ».", query.trim());
        return Ok(());
    }

    println!("{} résultat(s) pour « {} » :", matches.len(), query.trim());
    for game in matches {
        println!(
            "- {} ({}){} — {} — ID interne : {}",
            game.name,
            game.platform,
            game.platform_id
                .as_deref()
                .map(|id| format!(" — ID {id}"))
                .unwrap_or_default(),
            format_install_locations(game),
            game.id,
        );
    }
    Ok(())
}

async fn import_one_detected_game(
    game: &amethys_discovery::DetectedGame,
    saved_games: &mut Vec<amethys_ipc::IpcGameEntry>,
) -> Result<bool, Box<dyn Error>> {
    if game_is_already_imported(saved_games, game) {
        println!(
            "{} est déjà présent dans la bibliothèque Amethys.",
            game.name
        );
        return Ok(false);
    }

    let command = IpcCommand::AddDetectedGame {
        name: game.name.clone(),
        platform: game.platform.to_owned(),
        platform_id: game.platform_id.clone(),
        install_path: game.install_path.to_string_lossy().into_owned(),
        executable: inferred_executable(game),
    };
    let response = request_core(command).await.map_err(|error| {
        format!(
            "Impossible de joindre Amethys. Vérifie que le programme fonctionne. Détail : {error}"
        )
    })?;
    match response.result {
        Ok(IpcResponsePayload::GameAdded { game }) => {
            println!("{} a été ajouté à la bibliothèque Amethys.", game.name);
            saved_games.push(*game);
            Ok(true)
        }
        Err(remote_error) => Err(format!(
            "Amethys n'a pas pu ajouter le jeu ({}): {}",
            remote_error.code, remote_error.message
        )
        .into()),
        Ok(_) => Err("Amethys a envoyé une réponse inattendue pendant l'ajout du jeu.".into()),
    }
}

async fn import_detected_games(
    detected_games: Vec<amethys_discovery::DetectedGame>,
) -> Result<(), Box<dyn Error>> {
    if detected_games.is_empty() {
        println!("Aucun jeu installé détecté à importer.");
        return Ok(());
    }

    let mut saved_games = load_saved_games().await?;
    let total = detected_games.len();
    let mut added = 0usize;
    let mut skipped = 0usize;
    let mut failures = Vec::new();

    for game in &detected_games {
        match import_one_detected_game(game, &mut saved_games).await {
            Ok(true) => added += 1,
            Ok(false) => skipped += 1,
            Err(error) => {
                eprintln!("Échec de l'import de {} : {error}", game.name);
                failures.push(game.name.clone());
            }
        }
    }

    println!(
        "Import terminé : {added} ajouté(s), {skipped} déjà présent(s), {} échec(s), sur {total} jeu(x) détecté(s).",
        failures.len()
    );

    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Certains jeux n'ont pas pu être importés : {}.",
            failures.join(", ")
        )
        .into())
    }
}

/// Lists the launcher adapters enabled for the current operating system.
#[cfg(test)]
fn supported_platforms() -> &'static [&'static str] {
    #[cfg(windows)]
    {
        &[
            "Steam",
            "Epic Games",
            "Heroic",
            "GOG Galaxy",
            "Amazon Games",
            "EA app",
            "Ubisoft Connect",
            "Battle.net",
            "Riot Games",
            "Xbox app",
        ]
    }
    #[cfg(target_os = "linux")]
    {
        &["Steam", "Heroic"]
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        &[]
    }
}

/// Builds a versioned, machine-readable report from actual local discovery results.
/// Source reports mean that a scanner returned; they do not yet certify that every
/// metadata file was readable (adapters are being upgraded to expose those errors).
fn build_scan_report(outcome: &amethys_discovery::DiscoveryOutcome) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 2,
        "read_only": true,
        "scan_complete": !outcome.cancelled
            && outcome.completed_sources == outcome.total_sources
            && outcome.sources.iter().all(|source| source.status == "completed"),
        "cancelled": outcome.cancelled,
        "completed_sources": outcome.completed_sources,
        "total_sources": outcome.total_sources,
        "source_report_semantics": "scanner_returned; not a guarantee that every metadata file was readable",
        "sources": outcome.sources.iter().map(|source| serde_json::json!({
            "source": source.source,
            "found": source.found,
            "status": source.status,
            "issues": source.issues,
        })).collect::<Vec<_>>(),
        "total_detected": outcome.games.len(),
        "detected_games": outcome.games.iter().map(|game| serde_json::json!({
            "name": game.name,
            "platform": game.platform,
            "platform_id": game.platform_id,
            "install_path": game.install_path.to_string_lossy(),
        })).collect::<Vec<_>>(),
    })
}

/// Builds a read-only import plan from real discovery results and the saved library.
fn build_import_plan_report(
    outcome: &amethys_discovery::DiscoveryOutcome,
    saved_games: &[amethys_ipc::IpcGameEntry],
) -> serde_json::Value {
    let mut known_games = saved_games.to_vec();
    let games = outcome
        .games
        .iter()
        .enumerate()
        .map(|(index, game)| {
            let already_imported = game_is_already_imported(saved_games, game);
            let duplicate_in_scan =
                !already_imported && game_is_already_imported(&known_games, game);
            if !already_imported && !duplicate_in_scan {
                known_games.push(amethys_ipc::IpcGameEntry {
                    id: format!("scan-preview-{index}"),
                    name: game.name.clone(),
                    platform: game.platform.to_owned(),
                    platform_id: game.platform_id.clone(),
                    catalogue_game_id: None,
                    catalogue_metadata: None,
                    install_path: game.install_path.to_string_lossy().into_owned(),
                    install_locations: Vec::new(),
                    executable: None,
                });
            }
            serde_json::json!({
                "name": game.name,
                "platform": game.platform,
                "platform_id": game.platform_id,
                "install_path": game.install_path.to_string_lossy(),
                "status": if already_imported {
                    "already_imported"
                } else if duplicate_in_scan {
                    "duplicate_in_scan"
                } else {
                    "ready_to_import"
                },
            })
        })
        .collect::<Vec<_>>();
    let already_imported = games
        .iter()
        .filter(|game| game["status"] == "already_imported")
        .count();
    let duplicate_in_scan = games
        .iter()
        .filter(|game| game["status"] == "duplicate_in_scan")
        .count();
    let ready_to_import = games.len() - already_imported - duplicate_in_scan;
    let source_issues = outcome
        .sources
        .iter()
        .map(|source| source.issues)
        .sum::<usize>();
    let incomplete_sources = outcome
        .sources
        .iter()
        .filter(|source| source.status != "completed")
        .count();

    serde_json::json!({
        "schema_version": 1,
        "read_only": true,
        "scan_complete": !outcome.cancelled
            && outcome.completed_sources == outcome.total_sources
            && incomplete_sources == 0,
        "cancelled": outcome.cancelled,
        "completed_sources": outcome.completed_sources,
        "total_sources": outcome.total_sources,
        "incomplete_sources": incomplete_sources,
        "source_issues": source_issues,
        "total_detected": games.len(),
        "already_imported": already_imported,
        "duplicate_in_scan": duplicate_in_scan,
        "ready_to_import": ready_to_import,
        "games": games,
        "sources": outcome.sources.iter().map(|source| serde_json::json!({
            "source": source.source,
            "status": source.status,
            "found": source.found,
            "issues": source.issues,
        })).collect::<Vec<_>>(),
    })
}

async fn preview_import_plan(
    outcome: amethys_discovery::DiscoveryOutcome,
    json_output: bool,
) -> Result<(), Box<dyn Error>> {
    let saved_games = load_saved_games().await?;
    let report = build_import_plan_report(&outcome, &saved_games);
    if json_output {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!(
        "Prévisualisation sans modification : {} ajout(s) possible(s), {} déjà présent(s), {} doublon(s) dans le scan, {} jeu(x) détecté(s).",
        report["ready_to_import"].as_u64().unwrap_or(0),
        report["already_imported"].as_u64().unwrap_or(0),
        report["duplicate_in_scan"].as_u64().unwrap_or(0),
        report["total_detected"].as_u64().unwrap_or(0),
    );
    for game in report["games"].as_array().into_iter().flatten() {
        println!(
            "- [{}] {} ({}) — {}",
            match game["status"].as_str().unwrap_or_default() {
                "already_imported" => "DÉJÀ PRÉSENT",
                "duplicate_in_scan" => "DOUBLON DU SCAN",
                _ => "À IMPORTER",
            },
            game["name"].as_str().unwrap_or("Jeu inconnu"),
            game["platform"].as_str().unwrap_or("Plateforme inconnue"),
            game["install_path"].as_str().unwrap_or(""),
        );
    }
    if report["scan_complete"] != true {
        println!(
            "Attention : détection partielle ({}/{} sources terminées, {} anomalie(s)). Le plan ne couvre que les résultats détectés.",
            report["completed_sources"].as_u64().unwrap_or(0),
            report["total_sources"].as_u64().unwrap_or(0),
            report["source_issues"].as_u64().unwrap_or(0),
        );
    }
    println!("Aucun jeu n'a été importé et aucune installation n'a été modifiée.");
    Ok(())
}

fn print_scan_json(outcome: &amethys_discovery::DiscoveryOutcome) -> Result<(), Box<dyn Error>> {
    let report = build_scan_report(outcome);
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

/// Prints detected games and the exact set of source scanners that returned.
fn print_scan_results(outcome: &amethys_discovery::DiscoveryOutcome, verbose: bool) {
    let games = &outcome.games;
    if games.is_empty() {
        println!("Aucun jeu installé n'a été détecté dans les plateformes prises en charge.");
    } else {
        println!("Jeux détectés (aucun ajout automatique) :");
        for game in games {
            println!(
                "- {} [{}]{} — {}",
                game.name,
                game.platform,
                game.platform_id
                    .as_deref()
                    .map(|id| format!(" — ID {id}"))
                    .unwrap_or_default(),
                game.install_path.display()
            );
        }
        println!("Total : {} jeu(x) détecté(s).", games.len());
    }

    if verbose {
        println!("\nProgression des sources :");
        for source in &outcome.sources {
            println!(
                "- {} : {} — {} jeu(x) détecté(s), {} anomalie(s)",
                source.source, source.status, source.found, source.issues
            );
        }
        println!(
            "Sources terminées : {}/{}{}",
            outcome.completed_sources,
            outcome.total_sources,
            if outcome.cancelled {
                " (scan annulé, résultats partiels)"
            } else {
                ""
            }
        );
        println!(
            "Les statuts détaillés sont disponibles pour Epic Games et Heroic ; les autres adaptateurs restent en validation de remontée d'erreurs."
        );
        println!("Aucun jeu fictif n'est ajouté et aucune installation n'est modifiée.");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathCheck {
    Available,
    Missing,
    WrongType,
    Inaccessible,
    InvalidPath,
    Error,
}

impl PathCheck {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Missing => "missing",
            Self::WrongType => "wrong_type",
            Self::Inaccessible => "inaccessible",
            Self::InvalidPath => "invalid_path",
            Self::Error => "error",
        }
    }

    const fn is_available(self) -> bool {
        matches!(self, Self::Available)
    }
}

/// Inspects a path without opening, changing, or creating its contents.
fn inspect_path(path: &std::path::Path, expect_directory: bool) -> PathCheck {
    match std::fs::metadata(path) {
        Ok(metadata) if expect_directory && metadata.is_dir() => PathCheck::Available,
        Ok(metadata) if !expect_directory && metadata.is_file() => PathCheck::Available,
        Ok(_) => PathCheck::WrongType,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => PathCheck::Missing,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            PathCheck::Inaccessible
        }
        Err(_) => PathCheck::Error,
    }
}

/// Rejects relative executable paths that could escape the registered game directory.
fn is_safe_relative_executable(executable: &str) -> bool {
    let trimmed = executable.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }

    // Check both separator styles so Windows metadata is validated consistently
    // even when fixtures are evaluated on a non-Windows CI runner.
    let mut components = trimmed.split(['/', '\\']);
    let Some(first) = components.next() else {
        return false;
    };
    components
        .chain(std::iter::once(first))
        .all(|component| !component.contains(':') && component != "." && component != "..")
}

/// Resolves a configured executable and guarantees it stays inside the registered install.
/// Finds an executable's path relative to any registered installation.
/// Lexical matching is intentionally attempted before canonicalization so a
/// missing primary directory can still identify the executable in a surviving copy.
fn executable_relative_to_known_install(
    game: &amethys_ipc::IpcGameEntry,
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

fn resolve_launch_executable(
    game: &amethys_ipc::IpcGameEntry,
) -> Result<std::path::PathBuf, String> {
    let executable = game
        .executable
        .as_deref()
        .ok_or_else(|| "Aucun exécutable n'est configuré pour ce jeu.".to_owned())?;
    let root = std::path::Path::new(&game.install_path)
        .canonicalize()
        .map_err(|error| format!("Dossier du jeu indisponible : {error}"))?;
    if !root.is_dir() {
        return Err("Le chemin d'installation n'est pas un dossier.".to_owned());
    }

    let configured = std::path::Path::new(executable);
    let candidate = if configured.is_absolute() {
        executable_relative_to_known_install(game, configured)
            .map(|path| root.join(path))
            .unwrap_or_else(|| configured.to_path_buf())
    } else {
        if !is_safe_relative_executable(executable) {
            return Err("Chemin d'exécutable relatif non sûr.".to_owned());
        }
        root.join(configured)
    };
    let resolved = candidate
        .canonicalize()
        .map_err(|error| format!("Exécutable introuvable ou inaccessible : {error}"))?;
    if !resolved.starts_with(&root) {
        return Err(
            "L'exécutable se trouve en dehors du dossier du jeu ; démarrage refusé.".to_owned(),
        );
    }
    if !resolved.is_file() {
        return Err("Le chemin configuré ne désigne pas un fichier exécutable.".to_owned());
    }
    Ok(resolved)
}

fn inspect_game_executable(game: &amethys_ipc::IpcGameEntry) -> Option<PathCheck> {
    let executable = game.executable.as_deref()?;
    let install_root = std::path::Path::new(&game.install_path);
    let canonical_root = match install_root.canonicalize() {
        Ok(path) if path.is_dir() => path,
        Ok(_) => return Some(PathCheck::WrongType),
        Err(_) => return Some(inspect_path(install_root, true)),
    };
    let executable_path = std::path::Path::new(executable);
    let candidate = if executable_path.is_absolute() {
        executable_relative_to_known_install(game, executable_path)
            .map(|path| canonical_root.join(path))
            .unwrap_or_else(|| executable_path.to_path_buf())
    } else {
        if !is_safe_relative_executable(executable) {
            return Some(PathCheck::InvalidPath);
        }
        canonical_root.join(executable_path)
    };
    let canonical_executable = match candidate.canonicalize() {
        Ok(path) => path,
        Err(_) => {
            // A missing executable outside the game directory is still an
            // invalid configuration, not merely a missing in-game file.
            // An absolute path containing ".." cannot be safely classified
            // from an existing ancestor once an earlier component is missing:
            // the unresolved traversal may escape the installation root.
            // Existing paths are canonicalized above, so valid in-root paths
            // with parent components remain accepted.
            if candidate.is_absolute()
                && candidate
                    .components()
                    .any(|component| component == std::path::Component::ParentDir)
            {
                return Some(PathCheck::InvalidPath);
            }

            // Resolve the nearest existing ancestor so symlinked parents are
            // handled consistently without creating or modifying anything.
            let mut ancestor = candidate.as_path();
            while let Some(parent) = ancestor.parent() {
                if let Ok(canonical_parent) = parent.canonicalize() {
                    if !canonical_parent.starts_with(&canonical_root) {
                        return Some(PathCheck::InvalidPath);
                    }
                    return Some(inspect_path(&candidate, false));
                }
                ancestor = parent;
            }
            return Some(PathCheck::Missing);
        }
    };
    if !canonical_executable.starts_with(&canonical_root) {
        return Some(PathCheck::InvalidPath);
    }
    Some(inspect_path(&canonical_executable, false))
}

/// Creates a versioned, read-only report of saved installation directories and
/// configured executables. Directory availability remains separate from executable status.
fn build_verify_report(games: &[amethys_ipc::IpcGameEntry]) -> serde_json::Value {
    let entries = games
        .iter()
        .map(|game| {
            let mut unique_locations = Vec::new();
            for install_path in
                std::iter::once(&game.install_path).chain(game.install_locations.iter())
            {
                if !unique_locations.iter().any(|known: &String| {
                    same_install_location(known, std::path::Path::new(install_path))
                }) {
                    unique_locations.push(install_path.clone());
                }
            }
            let installations = unique_locations
                .iter()
                .enumerate()
                .map(|(index, install_path)| {
                    let mut candidate = game.clone();
                    candidate.install_path = install_path.clone();
                    // Resolve an absolute executable against the original set of
                    // known installations before replacing the primary path. This
                    // lets each secondary copy reuse the same safe relative path.
                    if let Some(executable) = game.executable.as_deref() {
                        let executable_path = std::path::Path::new(executable);
                        if executable_path.is_absolute() {
                            if let Some(relative) =
                                executable_relative_to_known_install(game, executable_path)
                            {
                                candidate.executable =
                                    Some(relative.to_string_lossy().into_owned());
                            }
                        }
                    }
                    let directory_status = inspect_path(std::path::Path::new(install_path), true);
                    let executable_status = inspect_game_executable(&candidate);
                    let executable_label = executable_status
                        .map(PathCheck::as_str)
                        .unwrap_or("not_configured");
                    let healthy = directory_status.is_available()
                        && executable_status.is_none_or(PathCheck::is_available);
                    let steam_handoff_ready = steam_launch_app_id(
                        &game.platform,
                        game.platform_id.as_deref(),
                        unique_locations.len(),
                    )
                    .is_some();
                    let launch_ready = directory_status.is_available()
                        && (steam_handoff_ready
                            || executable_status.is_some_and(PathCheck::is_available));
                    serde_json::json!({
                        "kind": if index == 0 { "primary" } else { "secondary" },
                        "install_path": install_path,
                        "directory_available": directory_status.is_available(),
                        "directory_status": directory_status.as_str(),
                        "executable_status": executable_label,
                        "healthy": healthy,
                        "launch_ready": launch_ready,
                    })
                })
                .collect::<Vec<_>>();
            let primary = &installations[0];
            let installation_count = installations.len();
            let available_installations = installations
                .iter()
                .filter(|entry| entry["directory_available"] == true)
                .count();
            let missing_installations = installation_count - available_installations;
            let directory_available = available_installations > 0;
            let primary_available = primary["directory_available"] == true;
            let state = match (
                primary_available,
                available_installations == 0,
                missing_installations > 0,
            ) {
                (_, true, _) => "all_installations_missing",
                (false, false, _) => "primary_missing_secondary_available",
                (true, false, true) => "primary_available_some_copies_missing",
                (true, false, false) => "all_installations_available",
            };
            let healthy = installations.iter().any(|entry| entry["healthy"] == true);
            let launch_ready = installations
                .iter()
                .any(|entry| entry["launch_ready"] == true);
            serde_json::json!({
                "id": game.id,
                "name": game.name,
                "platform": game.platform,
                "platform_id": game.platform_id,
                "install_path": game.install_path,
                "installations": installations,
                "installation_state": state,
                "installation_count": installation_count,
                "available_installations": available_installations,
                "missing_installations": missing_installations,
                "directory_available": directory_available,
                "primary_directory_available": primary["directory_available"],
                "directory_status": primary["directory_status"],
                "executable": game.executable,
                "executable_status": primary["executable_status"],
                "healthy": healthy,
                "launch_ready": launch_ready,
            })
        })
        .collect::<Vec<_>>();
    let available = entries
        .iter()
        .filter(|entry| entry["directory_available"] == true)
        .count();
    let healthy = entries
        .iter()
        .filter(|entry| entry["healthy"] == true)
        .count();
    let launch_ready = entries
        .iter()
        .filter(|entry| entry["launch_ready"] == true)
        .count();
    let issues = entries.len() - healthy;
    let total_installations = entries
        .iter()
        .map(|entry| entry["installation_count"].as_u64().unwrap_or(0) as usize)
        .sum::<usize>();
    let available_installations = entries
        .iter()
        .map(|entry| entry["available_installations"].as_u64().unwrap_or(0) as usize)
        .sum::<usize>();
    json_verify_summary(VerifySummary {
        total: games.len(),
        available,
        healthy,
        launch_ready,
        issues,
        total_installations,
        available_installations,
        games: entries,
    })
}

struct VerifySummary {
    total: usize,
    available: usize,
    healthy: usize,
    launch_ready: usize,
    issues: usize,
    total_installations: usize,
    available_installations: usize,
    games: Vec<serde_json::Value>,
}

fn json_verify_summary(summary: VerifySummary) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 5,
        "read_only": true,
        "total_games": summary.total,
        "available": summary.available,
        "missing": summary.total - summary.available,
        "healthy": summary.healthy,
        "launch_ready": summary.launch_ready,
        "issues": summary.issues,
        "total_installations": summary.total_installations,
        "available_installations": summary.available_installations,
        "missing_installations": summary.total_installations - summary.available_installations,
        "installation_issues": summary.total_installations - summary.available_installations,
        "games": summary.games,
    })
}

fn steam_launch_app_id(
    platform: &str,
    platform_id: Option<&str>,
    installation_count: usize,
) -> Option<u32> {
    if !platform.trim().eq_ignore_ascii_case("steam") || installation_count > 1 {
        return None;
    }
    platform_id?
        .parse::<u32>()
        .ok()
        .filter(|app_id| *app_id != 0)
}

#[cfg(any(windows, target_os = "linux"))]
fn launch_via_steam(app_id: u32) -> Result<(), String> {
    let uri = format!("steam://run/{app_id}");

    #[cfg(windows)]
    let result = std::process::Command::new("explorer.exe").arg(&uri).spawn();

    #[cfg(target_os = "linux")]
    let result = match std::process::Command::new("xdg-open").arg(&uri).spawn() {
        Ok(child) => Ok(child),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::process::Command::new("gio")
                .args(["open", &uri])
                .spawn()
        }
        Err(error) => Err(error),
    };

    result.map(|_| ()).map_err(|error| {
        format!("Impossible de transmettre la demande de lancement à Steam : {error}")
    })
}

fn resolve_install_root(install_path: &str) -> Result<std::path::PathBuf, String> {
    let root = std::path::Path::new(install_path)
        .canonicalize()
        .map_err(|error| format!("Dossier du jeu indisponible : {error}"))?;
    if !root.is_dir() {
        return Err("Le chemin d'installation n'est pas un dossier.".to_owned());
    }
    Ok(root)
}

async fn launch_saved_game(id: &str) -> Result<(), Box<dyn Error>> {
    if id.trim().is_empty() {
        return Err("Indique l'identifiant du jeu : amethysctl games launch <id>.".into());
    }
    let games = load_saved_games().await?;
    let game = games
        .iter()
        .find(|game| game.id == id)
        .ok_or_else(|| "Aucun jeu ne correspond à cet identifiant.".to_owned())?;
    #[cfg(any(windows, target_os = "linux"))]
    if let Some(app_id) = steam_launch_app_id(
        &game.platform,
        game.platform_id.as_deref(),
        game.install_locations.len().max(1),
    ) {
        resolve_install_root(&game.install_path)
            .map_err(|error| format!("Impossible de démarrer « {} » : {error}", game.name))?;
        launch_via_steam(app_id)
            .map_err(|error| format!("Impossible de démarrer « {} » : {error}", game.name))?;
        println!("Demande de lancement transmise à Steam pour {}.", game.name);
        return Ok(());
    }

    let executable = resolve_launch_executable(game)
        .map_err(|error| format!("Impossible de démarrer « {} » : {error}", game.name))?;
    let install_root = resolve_install_root(&game.install_path)
        .map_err(|error| format!("Impossible de démarrer « {} » : {error}", game.name))?;
    let child = std::process::Command::new(&executable)
        .current_dir(&install_root)
        .spawn()
        .map_err(|error| format!("Le système n'a pas pu démarrer le jeu : {error}"))?;
    println!(
        "Démarrage demandé : {} (processus {}).",
        game.name,
        child.id()
    );
    Ok(())
}

async fn verify_saved_games(json_output: bool) -> Result<(), Box<dyn Error>> {
    let games = load_saved_games().await?;
    let report = build_verify_report(&games);
    let total = games.len();
    let available = report["available"].as_u64().unwrap_or(0) as usize;
    let healthy = report["healthy"].as_u64().unwrap_or(0) as usize;
    let issues = total - healthy;
    let missing = total - available;
    let missing_installations = report["missing_installations"].as_u64().unwrap_or(0) as usize;

    if json_output {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else if games.is_empty() {
        println!("Aucun jeu enregistré à vérifier.");
    } else {
        for entry in report["games"].as_array().into_iter().flatten() {
            let name = entry["name"].as_str().unwrap_or("Jeu inconnu");
            let platform = entry["platform"].as_str().unwrap_or("Plateforme inconnue");
            let state = entry["installation_state"].as_str().unwrap_or("unknown");
            println!(
                "[{}] {} ({}) — état : {} — {}/{} installation(s) disponible(s)",
                if entry["launch_ready"] == true {
                    "PRÊT"
                } else if entry["healthy"] == true {
                    "À CONFIGURER"
                } else {
                    "ATTENTION"
                },
                name,
                platform,
                state,
                entry["available_installations"].as_u64().unwrap_or(0),
                entry["installation_count"].as_u64().unwrap_or(0)
            );
            for installation in entry["installations"].as_array().into_iter().flatten() {
                println!(
                    "       {} — dossier : {} — exécutable : {} — {}",
                    installation["kind"].as_str().unwrap_or("copie"),
                    installation["directory_status"]
                        .as_str()
                        .unwrap_or("unknown"),
                    installation["executable_status"]
                        .as_str()
                        .unwrap_or("not_configured"),
                    installation["install_path"].as_str().unwrap_or("")
                );
            }
        }
        println!(
            "Vérification terminée : {healthy}/{total} jeu(x) cohérent(s), {issues} anomalie(s)."
        );
        println!("  {available}/{total} jeu(x) avec au moins une installation disponible.");
        println!(
            "  {} installation(s) disponible(s) sur {} ; {} copie(s) manquante(s).",
            report["available_installations"].as_u64().unwrap_or(0),
            report["total_installations"].as_u64().unwrap_or(0),
            missing_installations
        );
        println!("  Aucun fichier n'a été modifié.");
    }

    if missing > 0 || issues > 0 || missing_installations > 0 {
        Err(format!(
            "{issues} jeu(x) nécessitent une vérification ; {missing_installations} installation(s) sont manquantes."
        )
        .into())
    } else {
        Ok(())
    }
}

fn inferred_executable(game: &amethys_discovery::DetectedGame) -> Option<String> {
    amethys_discovery::resolve_game_executable(game).map(|path| path.to_string_lossy().into_owned())
}
async fn import_detected_game(platform: &str, platform_id: &str) -> Result<(), Box<dyn Error>> {
    let game = amethys_discovery::discover_all_games()
        .into_iter()
        .find(|game| {
            game.platform.eq_ignore_ascii_case(platform)
                && game.platform_id.as_deref() == Some(platform_id)
        })
        .ok_or_else(|| format!(
            "Aucun jeu installé de la plateforme « {platform} » ne correspond à l'identifiant {platform_id}. Lance « amethysctl games scan » pour voir les jeux détectés."
        ))?;

    import_detected_games(vec![game]).await
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let arguments = collect_cli_arguments(std::env::args_os().skip(1))?;
    if arguments.is_empty() || arguments.as_slice() == ["--help"] || arguments.as_slice() == ["-h"]
    {
        print_help();
        return Ok(());
    }
    if arguments.as_slice() == ["--version"] || arguments.as_slice() == ["-V"] {
        println!("Amethys Launcher {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if arguments.as_slice() == ["games", "list", "--json"] {
        return list_games_json(None).await;
    }
    if arguments.len() == 5
        && arguments[0] == "games"
        && arguments[1] == "list"
        && arguments[2] == "--platform"
        && arguments[4] == "--json"
    {
        return list_games_json(Some(&arguments[3])).await;
    }
    if arguments.len() == 4
        && arguments[0] == "games"
        && arguments[1] == "list"
        && arguments[2] == "--platform"
    {
        return list_games_for_platform(&arguments[3]).await;
    }
    if arguments.len() == 3
        && arguments[0] == "games"
        && arguments[1] == "list"
        && arguments[2] == "--platform"
    {
        return Err("Indique une plateforme : amethysctl games list --platform <nom>.".into());
    }
    if let Some((id, json)) = parse_game_locations_arguments(&arguments)? {
        return show_game_locations(&id, json).await;
    }
    if let Some((query, json)) = parse_games_search_arguments(&arguments)? {
        return if json {
            search_library_json(&query).await
        } else {
            search_library(&query).await
        };
    }
    if let Some((amethys_id, json_output)) = parse_catalog_show_arguments(&arguments)? {
        return if json_output {
            show_catalog_game_json(amethys_id).await
        } else {
            show_catalog_game_text(amethys_id).await
        };
    }
    if let Some((limit, json)) = parse_catalog_promotions_arguments(&arguments)? {
        return list_catalog_promotions(limit, json).await;
    }
    if let Some((query, limit, json, genre, sort_by_name)) =
        parse_catalog_search_arguments(&arguments)?
    {
        return search_catalog(&query, limit, json, genre.as_deref(), sort_by_name).await;
    }
    if let [group, action, id] = arguments.as_slice() {
        if group == "games" && action == "launch" {
            return launch_saved_game(id).await;
        }
    }
    if let [group, action, id, path] = arguments.as_slice() {
        let command = if group == "games" && action == "set-primary-location" {
            Some(IpcCommand::SetPrimaryGameLocation {
                id: id.clone(),
                path: path.clone(),
            })
        } else if group == "games" && action == "remove-location" {
            Some(IpcCommand::RemoveSecondaryGameLocation {
                id: id.clone(),
                path: path.clone(),
            })
        } else {
            None
        };
        if let Some(command) = command {
            let response = request_core(command).await?;
            return match response.result {
                Ok(IpcResponsePayload::GameAdded { game }) => {
                    println!(
                        "Bibliothèque mise à jour pour {} : installation principale {} ({} emplacement(s) enregistré(s)).",
                        game.name,
                        game.install_path,
                        game.install_locations.len()
                    );
                    Ok(())
                }
                Err(error) => Err(format!(
                    "Modification impossible ({}): {}",
                    error.code, error.message
                )
                .into()),
                Ok(_) => Err("Réponse inattendue du cœur Amethys.".into()),
            };
        }
    }
    if let [group, action, id, executable] = arguments.as_slice() {
        if group == "games" && action == "set-executable" {
            let response = request_core(IpcCommand::SetGameExecutable {
                id: id.clone(),
                executable: executable.clone(),
            })
            .await?;
            return match response.result {
                Ok(IpcResponsePayload::GameAdded { game }) => {
                    println!("Exécutable configuré pour {}.", game.name);
                    Ok(())
                }
                Err(error) => Err(format!(
                    "Configuration impossible ({}): {}",
                    error.code, error.message
                )
                .into()),
                Ok(_) => Err("Réponse inattendue du cœur Amethys.".into()),
            };
        }
    }
    if let Some((dry_run, json_output)) = parse_import_all_arguments(&arguments)? {
        if dry_run {
            let outcome = amethys_discovery::discover_all_games_with_progress(
                &std::sync::atomic::AtomicBool::new(false),
                |_| {},
            );
            return preview_import_plan(outcome, json_output).await;
        }
        return import_detected_games(amethys_discovery::discover_all_games()).await;
    }
    if arguments.as_slice() == ["games", "verify"] {
        return verify_saved_games(false).await;
    }
    if arguments.as_slice() == ["games", "verify", "--json"] {
        return verify_saved_games(true).await;
    }
    if let [group, action, app_id] = arguments.as_slice() {
        if group == "games" && action == "import" {
            // Backward-compatible shorthand: a single identifier means Steam.
            return import_detected_game("Steam", app_id).await;
        }
    }
    if let [group, action, platform, platform_id] = arguments.as_slice() {
        if group == "games" && action == "import" {
            return import_detected_game(platform, platform_id).await;
        }
    }
    if arguments.as_slice() == ["games", "scan"]
        || arguments.as_slice() == ["games", "scan", "--verbose"]
        || arguments.as_slice() == ["games", "scan", "--json"]
    {
        let outcome = amethys_discovery::discover_all_games_with_progress(
            &std::sync::atomic::AtomicBool::new(false),
            |_| {},
        );
        if arguments
            .last()
            .is_some_and(|argument| argument == "--json")
        {
            return print_scan_json(&outcome);
        }
        print_scan_results(&outcome, arguments.len() == 3);
        return Ok(());
    }

    let command = parse_arguments(&arguments)?;

    let response = request_core(command.clone()).await.map_err(|error| {
        format!(
            "Impossible de joindre Amethys. Vérifie que le programme fonctionne. Détail : {error}"
        )
    })?;

    match response.result {
        Err(remote_error) => Err(format!(
            "Amethys a renvoyé une erreur ({}): {}",
            remote_error.code, remote_error.message
        )
        .into()),
        Ok(IpcResponsePayload::Pong) if command == IpcCommand::Ping => {
            println!("Amethys fonctionne et répond correctement.");
            Ok(())
        }
        Ok(IpcResponsePayload::CoreStatus { state }) if command == IpcCommand::GetStatus => {
            println!("État d'Amethys : {}.", status_label(state));
            Ok(())
        }
        Ok(IpcResponsePayload::Games { games }) if command == IpcCommand::ListGames => {
            if games.is_empty() {
                println!("Aucun jeu enregistré dans la bibliothèque.");
            } else {
                println!("Jeux enregistrés :");
                for game in games {
                    println!(
                        "- {} ({}){} — {} — ID interne : {}",
                        game.name,
                        game.platform,
                        game.platform_id
                            .as_deref()
                            .map(|id| format!(" — ID {id}"))
                            .unwrap_or_default(),
                        format_install_locations(&game),
                        game.id
                    );
                }
            }
            Ok(())
        }
        Ok(IpcResponsePayload::GameAdded { game }) => {
            println!("Jeu ajouté : {} (identifiant : {}).", game.name, game.id);
            Ok(())
        }
        Ok(IpcResponsePayload::GameRemoved { removed: true }) => {
            println!("Jeu supprimé de la bibliothèque.");
            Ok(())
        }
        Ok(IpcResponsePayload::CatalogSynchronized {
            catalog_version,
            game_count,
        }) => {
            println!(
                "Catalogue mondial synchronisé : {game_count} jeux (version {catalog_version})."
            );
            Ok(())
        }
        Ok(IpcResponsePayload::CatalogGameDetails { game }) => {
            println!(
                "{} (Amethys ID: {}, IGDB ID: {})",
                game.name,
                game.amethys_id,
                game.igdb_id
                    .map_or_else(|| "non renseigné".to_string(), |id| id.to_string())
            );
            if let Some(date) = game.release_date {
                println!("Sortie : {date}");
            }
            if !game.genres.is_empty() {
                println!("Genres : {}", game.genres.join(", "));
            }
            if let Some(summary) = game.summary {
                println!("\n{summary}");
            }
            if let Some(cover) = game.cover_url {
                println!("\nCouverture : {cover}");
            }
            if !game.promotions.is_empty() {
                println!("\nPromotions vérifiées :");
                for promotion in &game.promotions {
                    let current =
                        format_catalog_price(promotion.current_price_minor, &promotion.currency);
                    let regular =
                        format_catalog_price(promotion.regular_price_minor, &promotion.currency);
                    println!(
                        "- {} : {} au lieu de {} (jusqu'au {}, vérifié {})\n  {}",
                        promotion.store,
                        current,
                        regular,
                        promotion
                            .valid_until
                            .get(..10)
                            .unwrap_or(&promotion.valid_until),
                        promotion
                            .checked_at
                            .get(..10)
                            .unwrap_or(&promotion.checked_at),
                        promotion.source_url,
                    );
                }
            }
            if !game.stores.is_empty() {
                println!("\nBoutiques :");
                for store in game.stores {
                    let identity = store
                        .external_id
                        .map(|id| format!(" — ID {id}"))
                        .unwrap_or_default();
                    let url = store.url.map(|url| format!(" — {url}")).unwrap_or_default();
                    println!("- {}{}{}", store.name.unwrap_or(store.store), identity, url);
                }
            }
            Ok(())
        }
        Ok(IpcResponsePayload::CatalogSearchResults { games })
            if matches!(command, IpcCommand::SearchPromotionsCatalog { .. }) =>
        {
            if games.is_empty() {
                println!("Aucune promotion officielle vérifiée actuellement.");
            } else {
                println!("Promotions officielles vérifiées :");
                for game in games {
                    for promotion in game.promotions {
                        println!(
                            "- {} — {} : {} au lieu de {}",
                            game.name,
                            promotion.store,
                            format_catalog_price(
                                promotion.current_price_minor,
                                &promotion.currency,
                            ),
                            format_catalog_price(
                                promotion.regular_price_minor,
                                &promotion.currency,
                            ),
                        );
                        println!(
                            "  Valable jusqu'au {} · vérifié {}",
                            promotion
                                .valid_until
                                .get(..10)
                                .unwrap_or(&promotion.valid_until),
                            promotion
                                .checked_at
                                .get(..10)
                                .unwrap_or(&promotion.checked_at),
                        );
                        println!("  Source officielle : {}", promotion.source_url);
                    }
                }
            }
            Ok(())
        }
        Ok(IpcResponsePayload::CatalogSearchResults { games }) => {
            if games.is_empty() {
                println!("Aucun résultat dans le catalogue mondial.");
            } else {
                println!("Résultats du catalogue mondial :");
                for game in games {
                    println!("- {} (Amethys ID: {})", game.name, game.amethys_id);
                }
            }
            Ok(())
        }
        Ok(IpcResponsePayload::GameRemoved { removed: false }) => {
            Err("Aucun jeu ne correspond à cet identifiant.".into())
        }
        Ok(_) => Err("Amethys a envoyé une réponse inattendue.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PathCheck, build_catalog_game_detail_report, build_catalog_game_detail_text,
        collect_cli_arguments,
        build_catalog_promotions_report, build_catalog_search_report, build_game_locations_report,
        build_games_list_report, build_games_search_report, filter_catalog_search_results,
        format_catalog_price, inspect_path, parse_arguments, parse_catalog_promotions_arguments,
        parse_catalog_search_arguments, parse_catalog_show_arguments, parse_command,
        parse_game_locations_arguments, parse_import_all_arguments, resolve_launch_executable,
        same_install_location, status_label, steam_launch_app_id,
    };
    use amethys_ipc::{IpcCommand, IpcCoreStatus};

    #[test]
    fn cli_arguments_rejects_too_many_arguments() {
        let arguments = (0..=super::MAX_CLI_ARGUMENT_COUNT)
            .map(|index| std::ffi::OsString::from(format!("arg-{index}")));
        assert!(collect_cli_arguments(arguments).is_err());
    }

    #[test]
    fn cli_arguments_rejects_oversized_argument() {
        let argument = "x".repeat(super::MAX_CLI_ARGUMENT_BYTES + 1);
        assert!(collect_cli_arguments([std::ffi::OsString::from(argument)]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn cli_arguments_reject_non_utf8_without_panicking() {
        use std::os::unix::ffi::OsStringExt;

        let invalid = std::ffi::OsString::from_vec(vec![0xff, 0xfe]);
        assert!(collect_cli_arguments([invalid]).is_err());
    }

    #[test]
    fn steam_launch_app_id_requires_one_installation_and_numeric_identity() {
        assert_eq!(steam_launch_app_id("Steam", Some("570"), 1), Some(570));
        assert_eq!(steam_launch_app_id("Steam", Some("0"), 1), None);
        assert_eq!(
            steam_launch_app_id("Steam", Some("steam://run/570"), 1),
            None
        );
        assert_eq!(steam_launch_app_id("Steam", Some("570"), 2), None);
        assert_eq!(steam_launch_app_id("Epic Games", Some("570"), 1), None);
    }

    #[test]
    fn verify_report_marks_single_install_steam_game_ready_without_executable() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-verify-steam-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let game = amethys_ipc::IpcGameEntry {
            id: "steam-no-exe".to_owned(),
            name: "Steam game".to_owned(),
            platform: "Steam".to_owned(),
            platform_id: Some("570".to_owned()),
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: root.to_string_lossy().into_owned(),
            install_locations: vec![root.to_string_lossy().into_owned()],
            executable: None,
        };

        let report = super::build_verify_report(&[game]);
        assert_eq!(report["launch_ready"], 1);
        assert_eq!(report["games"][0]["launch_ready"], true);
        assert_eq!(
            report["games"][0]["installations"][0]["executable_status"],
            "not_configured"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_price_format_uses_the_currency_minor_unit_precision() {
        assert_eq!(format_catalog_price(0, "EUR"), "Gratuit");
        assert_eq!(format_catalog_price(1_234, "JPY"), "1234 JPY");
        assert_eq!(format_catalog_price(12_345, "EUR"), "123.45 EUR");
        assert_eq!(format_catalog_price(12_345, "KWD"), "12.345 KWD");
        assert_eq!(format_catalog_price(12_345, "CLF"), "1.2345 CLF");
        assert_eq!(format_catalog_price(1_234, "UYI"), "1234 UYI");
    }

    #[test]
    fn games_list_json_report_is_versioned_read_only_and_preserves_all_installation_fields() {
        let game = amethys_ipc::IpcGameEntry {
            id: "local-game-1".to_owned(),
            name: "Example Game".to_owned(),
            platform: "Steam".to_owned(),
            platform_id: Some("570".to_owned()),
            catalogue_game_id: Some("42".to_owned()),
            catalogue_metadata: None,
            install_path: "/games/example".to_owned(),
            install_locations: vec!["/games/example-copy".to_owned()],
            executable: Some("bin/game".to_owned()),
        };

        let report = build_games_list_report(std::slice::from_ref(&game));
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["total_games"], 1);
        assert_eq!(report["games"][0]["id"], "local-game-1");
        assert_eq!(report["games"][0]["platform_id"], "570");
        assert_eq!(report["games"][0]["catalogue_game_id"], "42");
        assert_eq!(
            report["games"][0]["install_locations"][0],
            "/games/example-copy"
        );
        assert_eq!(report["games"][0]["executable"], "bin/game");
    }

    #[test]
    fn games_locations_arguments_accept_json_on_either_side_of_the_id() {
        assert_eq!(
            parse_game_locations_arguments(&["games".into(), "locations".into(), "game-1".into()]),
            Ok(Some(("game-1".into(), false)))
        );
        assert_eq!(
            parse_game_locations_arguments(&[
                "games".into(),
                "locations".into(),
                "game-1".into(),
                "--json".into()
            ]),
            Ok(Some(("game-1".into(), true)))
        );
        assert_eq!(
            parse_game_locations_arguments(&[
                "games".into(),
                "locations".into(),
                "--json".into(),
                "game-1".into()
            ]),
            Ok(Some(("game-1".into(), true)))
        );
    }

    #[test]
    fn games_locations_arguments_reject_missing_ids_and_unknown_options() {
        for arguments in [
            vec!["games".into(), "locations".into()],
            vec!["games".into(), "locations".into(), "--json".into()],
            vec![
                "games".into(),
                "locations".into(),
                "game-1".into(),
                "--yaml".into(),
            ],
            vec![
                "games".into(),
                "locations".into(),
                "game-1".into(),
                "--json".into(),
                "--json".into(),
            ],
        ] {
            assert!(parse_game_locations_arguments(&arguments).is_err());
        }
    }

    #[test]
    fn games_locations_json_report_marks_primary_and_secondary_copies() {
        let game = amethys_ipc::IpcGameEntry {
            id: "local-game-1".into(),
            name: "Example Game".into(),
            platform: "Steam".into(),
            platform_id: Some("570".into()),
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/main".into(),
            install_locations: vec!["/games/main".into(), "/games/backup".into()],
            executable: Some("game.exe".into()),
        };
        let report = build_game_locations_report(&game);
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["total_locations"], 2);
        assert_eq!(report["locations"][0]["path"], "/games/main");
        assert_eq!(report["locations"][0]["primary"], true);
        assert_eq!(report["locations"][1]["path"], "/games/backup");
        assert_eq!(report["locations"][1]["primary"], false);
    }

    #[test]
    fn games_list_json_report_handles_an_empty_library() {
        let report = build_games_list_report(&[]);
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["total_games"], 0);
        assert_eq!(report["games"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn games_search_json_report_is_versioned_read_only_and_preserves_query_and_results() {
        let game = amethys_ipc::IpcGameEntry {
            id: "local-game-1".to_owned(),
            name: "Example Game".to_owned(),
            platform: "Steam".to_owned(),
            platform_id: Some("570".to_owned()),
            catalogue_game_id: Some("42".to_owned()),
            catalogue_metadata: None,
            install_path: "/games/example".to_owned(),
            install_locations: vec!["/games/example-copy".to_owned()],
            executable: Some("bin/game".to_owned()),
        };
        let matches = vec![&game];

        let report = build_games_search_report(&matches, "example game");
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["query"], "example game");
        assert_eq!(report["total_results"], 1);
        assert_eq!(report["games"][0]["id"], "local-game-1");
        assert_eq!(
            report["games"][0]["install_locations"][0],
            "/games/example-copy"
        );
    }

    #[test]
    fn games_search_json_report_handles_no_matches() {
        let report = build_games_search_report(&[], "missing");
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["query"], "missing");
        assert_eq!(report["total_results"], 0);
        assert_eq!(report["games"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn game_search_arguments_accept_json_flag_before_or_after_query() {
        let trailing = vec![
            "games".into(),
            "search".into(),
            "smoke".into(),
            "game".into(),
            "--json".into(),
        ];
        assert_eq!(
            super::parse_games_search_arguments(&trailing),
            Ok(Some(("smoke game".into(), true)))
        );

        let leading = vec![
            "games".into(),
            "search".into(),
            "--json".into(),
            "smoke".into(),
            "game".into(),
        ];
        assert_eq!(
            super::parse_games_search_arguments(&leading),
            Ok(Some(("smoke game".into(), true)))
        );

        let plain = vec![
            "games".into(),
            "search".into(),
            "smoke".into(),
            "game".into(),
        ];
        assert_eq!(
            super::parse_games_search_arguments(&plain),
            Ok(Some(("smoke game".into(), false)))
        );
    }

    #[test]
    fn game_search_arguments_reject_missing_query_and_ambiguous_json_flag() {
        for arguments in [
            vec!["games".into(), "search".into()],
            vec!["games".into(), "search".into(), "--json".into()],
            vec![
                "games".into(),
                "search".into(),
                "smoke".into(),
                "--json".into(),
                "--json".into(),
            ],
            vec![
                "games".into(),
                "search".into(),
                "smoke".into(),
                "--json".into(),
                "game".into(),
            ],
        ] {
            assert!(
                super::parse_games_search_arguments(&arguments).is_err(),
                "arguments should be rejected: {arguments:?}"
            );
        }
    }

    #[test]
    fn catalog_promotions_arguments_accept_default_and_bounded_json_limits() {
        assert_eq!(
            parse_catalog_promotions_arguments(&["catalog".into(), "promotions".into()]),
            Ok(Some((50, false)))
        );
        assert_eq!(
            parse_catalog_promotions_arguments(&[
                "catalog".into(),
                "promotions".into(),
                "100".into(),
                "--json".into(),
            ]),
            Ok(Some((100, true)))
        );
        assert_eq!(
            parse_catalog_promotions_arguments(&[
                "catalog".into(),
                "promotions".into(),
                "--json".into(),
                "125".into(),
            ]),
            Ok(Some((125, true)))
        );
    }

    #[test]
    fn catalog_promotions_arguments_reject_invalid_limits_and_duplicate_flags() {
        for arguments in [
            vec!["catalog".into(), "promotions".into(), "0".into()],
            vec!["catalog".into(), "promotions".into(), "501".into()],
            vec!["catalog".into(), "promotions".into(), "many".into()],
            vec![
                "catalog".into(),
                "promotions".into(),
                "50".into(),
                "--json".into(),
                "--json".into(),
            ],
            vec![
                "catalog".into(),
                "promotions".into(),
                "50".into(),
                "100".into(),
            ],
        ] {
            assert!(
                parse_catalog_promotions_arguments(&arguments).is_err(),
                "arguments should be rejected: {arguments:?}"
            );
        }
    }

    #[test]
    fn catalog_promotions_json_report_counts_verified_offer_records() {
        let game = amethys_ipc::IpcCatalogSearchEntry {
            amethys_id: 570,
            name: "Example Game".into(),
            slug: Some("example-game".into()),
            genres: vec!["Action".into()],
            cover_url: None,
            cover_cache_path: None,
            promotions: vec![amethys_ipc::IpcCatalogPromotion {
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
            }],
            prices: Vec::new(),
        };

        let report = build_catalog_promotions_report(std::slice::from_ref(&game));
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["total_games"], 1);
        assert_eq!(report["total_promotions"], 1);
        assert_eq!(report["games"][0]["promotions"][0]["currency"], "EUR");
    }

    #[test]
    fn catalog_promotions_json_report_handles_no_verified_offers() {
        let report = build_catalog_promotions_report(&[]);
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["total_games"], 0);
        assert_eq!(report["total_promotions"], 0);
        assert_eq!(report["games"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn catalog_search_arguments_accept_multiple_terms_and_json_flag_positions() {
        let trailing = vec![
            "catalog".into(),
            "search".into(),
            "clair".into(),
            "obscur".into(),
            "--json".into(),
        ];
        assert_eq!(
            parse_catalog_search_arguments(&trailing),
            Ok(Some(("clair obscur".into(), 50, true, None, false)))
        );

        let leading = vec![
            "catalog".into(),
            "search".into(),
            "--json".into(),
            "clair".into(),
            "obscur".into(),
        ];
        assert_eq!(
            parse_catalog_search_arguments(&leading),
            Ok(Some(("clair obscur".into(), 50, true, None, false)))
        );

        let plain = vec![
            "catalog".into(),
            "search".into(),
            "clair".into(),
            "obscur".into(),
        ];
        assert_eq!(
            parse_catalog_search_arguments(&plain),
            Ok(Some(("clair obscur".into(), 50, false, None, false)))
        );
    }

    #[test]
    fn catalog_search_arguments_support_custom_bounded_limits_and_option_order() {
        for arguments in [
            vec![
                "catalog".into(),
                "search".into(),
                "clair".into(),
                "--limit".into(),
                "125".into(),
                "--json".into(),
            ],
            vec![
                "catalog".into(),
                "search".into(),
                "--json".into(),
                "--limit".into(),
                "125".into(),
                "clair".into(),
            ],
            vec![
                "catalog".into(),
                "search".into(),
                "clair".into(),
                "--json".into(),
                "--limit".into(),
                "125".into(),
            ],
        ] {
            assert_eq!(
                parse_catalog_search_arguments(&arguments),
                Ok(Some(("clair".into(), 125, true, None, false))),
            );
        }
        for limit in ["0", "501", "many"] {
            let arguments = vec![
                "catalog".into(),
                "search".into(),
                "clair".into(),
                "--limit".into(),
                limit.into(),
            ];
            assert!(parse_catalog_search_arguments(&arguments).is_err());
        }
        assert!(
            parse_catalog_search_arguments(&[
                "catalog".into(),
                "search".into(),
                "clair".into(),
                "--limit".into(),
                "10".into(),
                "--limit".into(),
                "20".into()
            ])
            .is_err()
        );
    }

    #[test]
    fn catalog_search_arguments_parse_genre_and_sort_options_in_any_order() {
        let arguments = vec![
            "catalog".into(),
            "search".into(),
            "clair".into(),
            "--genre".into(),
            "Action RPG".into(),
            "--sort".into(),
            "name".into(),
            "--limit".into(),
            "25".into(),
            "--json".into(),
        ];
        assert_eq!(
            parse_catalog_search_arguments(&arguments),
            Ok(Some((
                "clair".into(),
                25,
                true,
                Some("Action RPG".into()),
                true
            )))
        );
    }

    #[test]
    fn catalog_search_arguments_reject_invalid_genres_and_sort_options() {
        for arguments in [
            vec![
                "catalog".into(),
                "search".into(),
                "game".into(),
                "--genre".into(),
            ],
            vec![
                "catalog".into(),
                "search".into(),
                "game".into(),
                "--genre".into(),
                "".into(),
            ],
            vec![
                "catalog".into(),
                "search".into(),
                "game".into(),
                "--genre".into(),
                "Action".into(),
                "--genre".into(),
                "RPG".into(),
            ],
            vec![
                "catalog".into(),
                "search".into(),
                "game".into(),
                "--sort".into(),
            ],
            vec![
                "catalog".into(),
                "search".into(),
                "game".into(),
                "--sort".into(),
                "price".into(),
            ],
            vec![
                "catalog".into(),
                "search".into(),
                "game".into(),
                "--sort".into(),
                "name".into(),
                "--sort".into(),
                "relevance".into(),
            ],
        ] {
            assert!(
                parse_catalog_search_arguments(&arguments).is_err(),
                "arguments should be rejected: {arguments:?}"
            );
        }
    }

    #[test]
    fn catalog_search_filter_matches_genres_case_insensitively_and_sorts_stably() {
        let game = |amethys_id, name: &str, genres: &[&str]| amethys_ipc::IpcCatalogSearchEntry {
            amethys_id,
            name: name.into(),
            slug: None,
            genres: genres.iter().map(|genre| (*genre).into()).collect(),
            cover_url: None,
            cover_cache_path: None,
            promotions: Vec::new(),
            prices: Vec::new(),
        };
        let results = filter_catalog_search_results(
            vec![
                game(3, "Zulu", &["Action"]),
                game(2, "alpha", &["RPG", "ACTION"]),
                game(1, "Beta", &["Adventure"]),
            ],
            Some("action"),
            true,
            1,
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].amethys_id, 2);
    }

    #[test]
    fn catalog_search_arguments_reject_empty_queries_and_repeated_flags() {
        for arguments in [
            vec!["catalog".into(), "search".into()],
            vec!["catalog".into(), "search".into(), "--json".into()],
            vec![
                "catalog".into(),
                "search".into(),
                "--json".into(),
                "clair".into(),
                "--json".into(),
            ],
        ] {
            assert!(
                parse_catalog_search_arguments(&arguments).is_err(),
                "arguments should be rejected: {arguments:?}"
            );
        }
    }

    #[test]
    fn catalog_show_arguments_accept_json_before_or_after_a_positive_id() {
        assert_eq!(
            parse_catalog_show_arguments(&["catalog".into(), "show".into(), "123".into()]),
            Ok(Some((123, false))),
        );
        assert_eq!(
            parse_catalog_show_arguments(&[
                "catalog".into(),
                "show".into(),
                "123".into(),
                "--json".into()
            ]),
            Ok(Some((123, true))),
        );
        assert_eq!(
            parse_catalog_show_arguments(&[
                "catalog".into(),
                "show".into(),
                "--json".into(),
                "123".into()
            ]),
            Ok(Some((123, true))),
        );
        for arguments in [
            vec!["catalog".into(), "show".into(), "0".into()],
            vec!["catalog".into(), "show".into(), "abc".into()],
            vec!["catalog".into(), "show".into(), "--json".into()],
            vec![
                "catalog".into(),
                "show".into(),
                "123".into(),
                "--json".into(),
                "--json".into(),
            ],
            vec![
                "catalog".into(),
                "show".into(),
                "123".into(),
                "unexpected".into(),
            ],
        ] {
            assert!(
                parse_catalog_show_arguments(&arguments).is_err(),
                "{arguments:?}"
            );
        }
    }

    #[test]
    fn catalog_game_detail_text_displays_regional_prices_with_source_precision() {
        let game = amethys_ipc::IpcCatalogGameDetail {
            amethys_id: 321,
            igdb_id: None,
            name: "Regional Price Fixture".into(),
            developer: None,
            publisher: None,
            slug: None,
            summary: None,
            release_date: None,
            cover_url: None,
            cover_cache_path: None,
            genres: Vec::new(),
            source_ids: Vec::new(),
            stores: Vec::new(),
            promotions: Vec::new(),
            prices: vec![amethys_ipc::IpcCatalogPrice {
                price_id: "steam-fr-kwd".into(),
                store: "steam".into(),
                external_id: "570".into(),
                region_country: "FR".into(),
                currency: "KWD".into(),
                current_price_minor: 12_345,
                regular_price_minor: Some(19_999),
                minor_unit_exponent: 3,
                checked_at: "2026-12-03T10:00:00Z".into(),
                source: "official-store".into(),
                source_url: "https://store.steampowered.com/app/570/".into(),
            }],
        };

        let text = build_catalog_game_detail_text(&game);
        assert!(text.contains("Prix régionaux vérifiés"));
        assert!(text.contains("FR (KWD) : 12.345 KWD"));
        assert!(text.contains("prix normal : 19.999 KWD"));
        assert!(text.contains("official-store"));
        assert!(text.contains("https://store.steampowered.com/app/570/"));
    }

    #[test]
    fn catalog_game_detail_text_includes_available_metadata_and_omits_missing_fields() {
        let game = amethys_ipc::IpcCatalogGameDetail {
            amethys_id: 123,
            igdb_id: Some(456),
            name: "Example Game".into(),
            developer: Some("Example Studio".into()),
            publisher: Some("Example Publisher".into()),
            slug: Some("example-game".into()),
            summary: Some("A catalogue summary".into()),
            release_date: Some("2026-01-02".into()),
            cover_url: None,
            cover_cache_path: None,
            genres: vec!["RPG".into(), "Adventure".into()],
            source_ids: vec![amethys_ipc::IpcCatalogSourceIdentity {
                source: "igdb".into(),
                external_id: "456".into(),
            }],
            stores: vec![amethys_ipc::IpcCatalogStoreIdentity {
                store: "steam".into(),
                external_id: Some("570".into()),
                name: Some("Steam".into()),
                url: Some("https://store.steampowered.com/app/570/".into()),
            }],
            promotions: Vec::new(),
            prices: Vec::new(),
        };

        let text = build_catalog_game_detail_text(&game);
        assert!(text.contains("Example Game (Amethys ID: 123)"));
        assert!(text.contains("Genres : RPG, Adventure"));
        assert!(text.contains("Développeur : Example Studio"));
        assert!(text.contains("Éditeur : Example Publisher"));
        assert!(text.contains("igdb : 456"));
        assert!(text.contains("Steam (ID : 570)"));
        assert!(text.contains("A catalogue summary"));
        assert!(!text.contains("Promotions officielles vérifiées"));
    }

    #[test]
    fn catalog_game_detail_json_report_is_versioned_read_only_and_preserves_optional_metadata() {
        let game = amethys_ipc::IpcCatalogGameDetail {
            amethys_id: 123,
            igdb_id: Some(456),
            name: "Example Game".into(),
            developer: Some("Example Studio".into()),
            publisher: Some("Example Publisher".into()),
            slug: Some("example-game".into()),
            summary: Some("A catalogue summary".into()),
            release_date: None,
            cover_url: Some("https://images.igdb.com/example.jpg".into()),
            cover_cache_path: None,
            genres: vec!["RPG".into()],
            source_ids: vec![amethys_ipc::IpcCatalogSourceIdentity {
                source: "igdb".into(),
                external_id: "456".into(),
            }],
            stores: Vec::new(),
            promotions: Vec::new(),
            prices: Vec::new(),
        };
        let report = build_catalog_game_detail_report(&game);
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["game"]["amethys_id"], 123);
        assert_eq!(report["game"]["igdb_id"], 456);
        assert_eq!(report["game"]["developer"], "Example Studio");
        assert_eq!(report["game"]["publisher"], "Example Publisher");
        assert_eq!(report["game"]["summary"], "A catalogue summary");
        assert_eq!(report["game"]["release_date"], serde_json::Value::Null);
        assert_eq!(report["game"]["genres"][0], "RPG");
        assert_eq!(report["game"]["source_ids"][0]["external_id"], "456");
    }

    #[test]
    fn catalog_search_json_report_is_versioned_read_only_and_preserves_metadata() {
        let game = amethys_ipc::IpcCatalogSearchEntry {
            amethys_id: 1001,
            name: "Clair Obscur: Expedition 33".into(),
            slug: Some("clair-obscur-expedition-33".into()),
            genres: vec!["RPG".into(), "Adventure".into()],
            cover_url: Some("https://catalog.example/covers/1001.jpg".into()),
            cover_cache_path: None,
            promotions: Vec::new(),
            prices: Vec::new(),
        };

        let report = build_catalog_search_report(
            std::slice::from_ref(&game),
            "clair obscur",
            Some("Action"),
            true,
        );
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["query"], "clair obscur");
        assert_eq!(report["genre_filter"], "Action");
        assert_eq!(report["sort"], "name");
        assert_eq!(report["total_results"], 1);
        assert_eq!(report["games"][0]["amethys_id"], 1001);
        assert_eq!(report["games"][0]["genres"][0], "RPG");
        assert_eq!(report["games"][0]["slug"], "clair-obscur-expedition-33");
    }

    #[test]
    fn catalog_search_json_report_handles_no_results() {
        let report = build_catalog_search_report(&[], "missing", None, false);
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["query"], "missing");
        assert_eq!(report["total_results"], 0);
        assert_eq!(report["games"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn catalog_promotions_command_accepts_a_bounded_optional_limit() {
        assert_eq!(
            parse_arguments(&["catalog".into(), "promotions".into()]),
            Ok(IpcCommand::SearchPromotionsCatalog { limit: 50 })
        );
        assert_eq!(
            parse_arguments(&["catalog".into(), "promotions".into(), "125".into()]),
            Ok(IpcCommand::SearchPromotionsCatalog { limit: 125 })
        );
        assert!(parse_arguments(&["catalog".into(), "promotions".into(), "0".into()]).is_err());
        assert!(parse_arguments(&["catalog".into(), "promotions".into(), "501".into()]).is_err());
    }

    #[test]
    fn catalog_price_format_respects_zero_and_three_decimal_currencies() {
        assert_eq!(format_catalog_price(1299, "EUR"), "12.99 EUR");
        assert_eq!(format_catalog_price(1299, "JPY"), "1299 JPY");
        assert_eq!(format_catalog_price(1299, "KWD"), "1.299 KWD");
        assert_eq!(format_catalog_price(12345, "CLF"), "1.2345 CLF");
    }

    #[test]
    fn import_all_arguments_support_a_safe_dry_run_and_json_output() {
        assert_eq!(
            parse_import_all_arguments(&["games".into(), "import-all".into()]),
            Ok(Some((false, false)))
        );
        assert_eq!(
            parse_import_all_arguments(&["games".into(), "import-all".into(), "--dry-run".into(),]),
            Ok(Some((true, false)))
        );
        assert_eq!(
            parse_import_all_arguments(&[
                "games".into(),
                "import-all".into(),
                "--json".into(),
                "--dry-run".into(),
            ]),
            Ok(Some((true, true)))
        );
        assert_eq!(
            parse_import_all_arguments(&[
                "games".into(),
                "import-all".into(),
                "--dry-run".into(),
                "--json".into(),
            ]),
            Ok(Some((true, true)))
        );
    }

    #[test]
    fn import_all_arguments_reject_json_without_dry_run_and_unknown_or_repeated_flags() {
        for arguments in [
            vec!["games".into(), "import-all".into(), "--json".into()],
            vec![
                "games".into(),
                "import-all".into(),
                "--dry-run".into(),
                "--dry-run".into(),
            ],
            vec![
                "games".into(),
                "import-all".into(),
                "--dry-run".into(),
                "--json".into(),
                "--json".into(),
            ],
            vec!["games".into(), "import-all".into(), "--force".into()],
        ] {
            assert!(
                parse_import_all_arguments(&arguments).is_err(),
                "arguments should be rejected: {arguments:?}"
            );
        }
    }

    #[test]
    fn import_plan_report_is_read_only_and_counts_existing_and_new_games() {
        let saved = amethys_ipc::IpcGameEntry {
            id: "saved-1".into(),
            name: "Existing Game".into(),
            platform: "Steam".into(),
            platform_id: Some("10".into()),
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/existing".into(),
            install_locations: Vec::new(),
            executable: None,
        };
        let outcome = amethys_discovery::DiscoveryOutcome {
            games: vec![
                amethys_discovery::DetectedGame {
                    name: "Existing Game".into(),
                    platform: "Steam",
                    platform_id: Some("10".into()),
                    install_path: std::path::PathBuf::from("/another/path"),
                },
                amethys_discovery::DetectedGame {
                    name: "New Game".into(),
                    platform: "Steam",
                    platform_id: Some("20".into()),
                    install_path: std::path::PathBuf::from("/games/new"),
                },
                amethys_discovery::DetectedGame {
                    name: "Second copy".into(),
                    platform: "steam",
                    platform_id: Some("20".into()),
                    install_path: std::path::PathBuf::from("/games/new-copy"),
                },
                amethys_discovery::DetectedGame {
                    name: "Distinct identity".into(),
                    platform: "Steam",
                    platform_id: Some("21".into()),
                    install_path: std::path::PathBuf::from("/games/new"),
                },
            ],
            cancelled: false,
            completed_sources: 2,
            total_sources: 2,
            sources: vec![
                amethys_discovery::DiscoverySourceReport {
                    source: "Steam".into(),
                    found: 1,
                    status: "completed",
                    issues: 0,
                },
                amethys_discovery::DiscoverySourceReport {
                    source: "Epic Games".into(),
                    found: 1,
                    status: "completed",
                    issues: 0,
                },
            ],
        };

        let report = super::build_import_plan_report(&outcome, &[saved]);
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["scan_complete"], true);
        assert_eq!(report["total_detected"], 4);
        assert_eq!(report["already_imported"], 1);
        assert_eq!(report["duplicate_in_scan"], 1);
        assert_eq!(report["ready_to_import"], 2);
        assert_eq!(report["games"][0]["status"], "already_imported");
        assert_eq!(report["games"][1]["status"], "ready_to_import");
        assert_eq!(report["games"][2]["status"], "duplicate_in_scan");
        assert_eq!(report["games"][3]["status"], "ready_to_import");
    }

    #[test]
    fn import_plan_report_marks_partial_discovery_instead_of_claiming_completeness() {
        let outcome = amethys_discovery::DiscoveryOutcome {
            games: Vec::new(),
            cancelled: false,
            completed_sources: 1,
            total_sources: 2,
            sources: vec![amethys_discovery::DiscoverySourceReport {
                source: "Steam".into(),
                found: 0,
                status: "unavailable",
                issues: 1,
            }],
        };

        let report = super::build_import_plan_report(&outcome, &[]);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["scan_complete"], false);
        assert_eq!(report["incomplete_sources"], 1);
        assert_eq!(report["source_issues"], 1);
    }

    #[test]
    fn matches_imported_games_by_platform_and_platform_identifier() {
        let saved = amethys_ipc::IpcGameEntry {
            id: "local-id".to_owned(),
            name: "Example".to_owned(),
            platform: "Steam".to_owned(),
            platform_id: Some("570".to_owned()),
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/example".to_owned(),
            install_locations: Vec::new(),
            executable: None,
        };
        let same_game = amethys_discovery::DetectedGame {
            platform_id: Some("570".to_owned()),
            name: "Renamed Example".to_owned(),
            install_path: std::path::PathBuf::from("/different/path"),
            platform: "steam",
        };
        let other_store = amethys_discovery::DetectedGame {
            platform_id: Some("570".to_owned()),
            name: "Other Store Game".to_owned(),
            install_path: std::path::PathBuf::from("/different/path"),
            platform: "Epic Games",
        };

        assert!(super::game_is_already_imported(
            std::slice::from_ref(&saved),
            &same_game
        ));
        assert!(!super::game_is_already_imported(
            std::slice::from_ref(&saved),
            &other_store
        ));

        // A matching path is not enough to merge two distinct, known
        // platform identities: both identifiers are authoritative.
        let same_path_different_id = amethys_discovery::DetectedGame {
            platform_id: Some("999".to_owned()),
            name: "Example".to_owned(),
            install_path: std::path::PathBuf::from("/games/example"),
            platform: "Steam",
        };
        assert!(!super::game_is_already_imported(
            std::slice::from_ref(&saved),
            &same_path_different_id
        ));

        let different_path_different_id = amethys_discovery::DetectedGame {
            platform_id: Some("999".to_owned()),
            name: "Example".to_owned(),
            install_path: std::path::PathBuf::from("/another/game"),
            platform: "Steam",
        };
        assert!(!super::game_is_already_imported(
            &[saved],
            &different_path_different_id
        ));
    }

    #[test]
    fn recognizes_installation_path_aliases_without_merging_distinct_paths() {
        let root = std::env::temp_dir().join(format!(
            "amethys-cli-path-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let install = root.join("Installed Game");
        let other = root.join("Other Game");
        std::fs::create_dir_all(&install).expect("create install");
        std::fs::create_dir_all(&other).expect("create other install");

        let alias = install.join("..").join("Installed Game");
        assert!(same_install_location(&alias.to_string_lossy(), &install));
        assert!(!same_install_location(&other.to_string_lossy(), &install));

        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn verify_report_checks_primary_and_secondary_installations_independently() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-verify-multi-{}-{nonce}",
            std::process::id()
        ));
        let primary = root.join("primary");
        let secondary = root.join("secondary");
        std::fs::create_dir_all(primary.join("bin")).expect("primary directory");
        std::fs::create_dir_all(secondary.join("bin")).expect("secondary directory");
        let executable = primary.join("bin/game.exe");
        std::fs::write(&executable, b"primary").expect("primary executable");
        std::fs::write(secondary.join("bin/game.exe"), b"secondary").expect("secondary executable");
        let game = amethys_ipc::IpcGameEntry {
            id: "multi".to_owned(),
            name: "Multi".to_owned(),
            platform: "Test".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: primary.to_string_lossy().into_owned(),
            install_locations: vec![secondary.to_string_lossy().into_owned()],
            executable: Some(executable.to_string_lossy().into_owned()),
        };

        let report = super::build_verify_report(&[game]);
        let installations = report["games"][0]["installations"]
            .as_array()
            .expect("installations");
        assert_eq!(installations.len(), 2);
        assert_eq!(installations[0]["kind"], "primary");
        assert_eq!(installations[0]["launch_ready"], true);
        assert_eq!(installations[1]["kind"], "secondary");
        assert_eq!(installations[1]["launch_ready"], true);
        assert_eq!(report["launch_ready"], 1);

        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn verification_recovers_when_primary_install_is_missing_but_secondary_survives() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-verify-recovery-{}-{nonce}",
            std::process::id()
        ));
        let missing_primary = root.join("old-primary");
        let secondary = root.join("surviving-copy");
        std::fs::create_dir_all(secondary.join("bin")).expect("secondary directory");
        std::fs::write(secondary.join("bin/game.exe"), b"secondary").expect("secondary executable");
        let game = amethys_ipc::IpcGameEntry {
            id: "recoverable".to_owned(),
            name: "Recoverable".to_owned(),
            platform: "Test".to_owned(),
            platform_id: None,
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

        let report = super::build_verify_report(&[game]);
        let entry = &report["games"][0];
        assert_eq!(
            entry["installation_state"],
            "primary_missing_secondary_available"
        );
        assert_eq!(entry["available_installations"], 1);
        assert_eq!(entry["missing_installations"], 1);
        assert_eq!(entry["launch_ready"], true);
        assert_eq!(report["available_installations"], 1);
        assert_eq!(report["missing_installations"], 1);
        assert_eq!(report["installation_issues"], 1);

        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn cli_lists_primary_and_secondary_paths_without_duplicates() {
        let game = amethys_ipc::IpcGameEntry {
            id: "multi".to_owned(),
            name: "Multi".to_owned(),
            platform: "Test".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/main".to_owned(),
            install_locations: vec!["/games/main".to_owned(), "/games/backup".to_owned()],
            executable: None,
        };
        let formatted = super::format_install_locations(&game);
        assert!(formatted.contains("principal: /games/main"));
        assert!(formatted.contains("copie: /games/backup"));
        assert_eq!(formatted.matches("/games/main").count(), 1);
    }

    #[test]
    fn verifies_installation_paths_without_modifying_them() {
        let root = std::env::temp_dir().join(format!(
            "amethys-verify-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create installation directory");
        let existing = root.to_string_lossy().into_owned();
        let missing = root.join("missing-game").to_string_lossy().into_owned();

        assert_eq!(
            inspect_path(std::path::Path::new(&existing), true),
            PathCheck::Available
        );
        assert_eq!(
            inspect_path(std::path::Path::new(&missing), true),
            PathCheck::Missing
        );
        assert!(
            root.is_dir(),
            "verification must leave the installation untouched"
        );

        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn verification_rejects_a_file_where_an_installation_directory_is_expected() {
        let root = std::env::temp_dir().join(format!(
            "amethys-verify-file-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create test root");
        let file = root.join("not-a-game-folder.exe");
        std::fs::write(&file, b"sentinel").expect("create regular file");

        assert_eq!(inspect_path(&file, true), PathCheck::WrongType);
        assert_eq!(std::fs::read(&file).expect("file remains"), b"sentinel");

        std::fs::remove_dir_all(root).expect("remove test root");
    }

    #[test]
    fn launch_resolution_rejects_paths_outside_the_installation() {
        let root = std::env::temp_dir().join(format!(
            "amethys-launch-resolve-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let install = root.join("game");
        std::fs::create_dir_all(install.join("bin")).expect("create installation");
        let executable = install.join("bin/game.exe");
        std::fs::write(&executable, b"game").expect("create executable fixture");
        let make_game = |path: &str| amethys_ipc::IpcGameEntry {
            id: "game-1".to_owned(),
            name: "Example".to_owned(),
            platform: "Test".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: install.to_string_lossy().into_owned(),
            install_locations: Vec::new(),
            executable: Some(path.to_owned()),
        };

        assert_eq!(
            resolve_launch_executable(&make_game("bin/game.exe")).expect("valid executable"),
            executable.canonicalize().expect("canonical executable")
        );
        assert!(resolve_launch_executable(&make_game("../outside.exe")).is_err());
        assert!(resolve_launch_executable(&make_game("bin/missing.exe")).is_err());

        let outside = root.join("outside.exe");
        std::fs::write(&outside, b"outside").expect("create outside executable");
        assert!(resolve_launch_executable(&make_game(&outside.to_string_lossy())).is_err());

        #[cfg(unix)]
        {
            let link = install.join("bin/outside-link.exe");
            std::os::unix::fs::symlink(&outside, &link).expect("create external symlink");
            assert!(resolve_launch_executable(&make_game("bin/outside-link.exe")).is_err());
            std::fs::remove_file(link).expect("remove symlink");
        }

        #[cfg(windows)]
        {
            let outside_directory = root.join("outside-directory");
            std::fs::create_dir_all(&outside_directory).expect("create external directory");
            std::fs::write(outside_directory.join("game.exe"), b"outside")
                .expect("create external executable");
            let junction = install.join("bin/outside-junction");
            let output = std::process::Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "New-Item -ItemType Junction -Path $env:AMETHYS_JUNCTION -Target $env:AMETHYS_TARGET | Out-Null",
                ])
                .env("AMETHYS_JUNCTION", &junction)
                .env("AMETHYS_TARGET", &outside_directory)
                .output()
                .expect("create external directory junction");
            assert!(
                output.status.success(),
                "failed to create external junction: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                resolve_launch_executable(&make_game("bin/outside-junction/game.exe")).is_err(),
                "launch resolution must reject an executable reached through an external junction"
            );
        }

        assert_eq!(
            std::fs::read(&executable).expect("game file remains"),
            b"game"
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn verification_json_report_is_versioned_and_read_only() {
        let root = std::env::temp_dir().join(format!(
            "amethys-verify-json-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create installation");
        let game = amethys_ipc::IpcGameEntry {
            id: "game-1".to_owned(),
            name: "Example".to_owned(),
            platform: "Steam".to_owned(),
            platform_id: Some("123".to_owned()),
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: root.to_string_lossy().into_owned(),
            install_locations: Vec::new(),
            executable: None,
        };
        let report = super::build_verify_report(&[game]);
        assert_eq!(report["schema_version"], 5);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["total_games"], 1);
        assert_eq!(report["available"], 1);
        assert_eq!(report["missing"], 0);
        assert_eq!(report["healthy"], 1);
        // A Steam AppID is sufficient for the official client handoff.
        assert_eq!(report["launch_ready"], 1);
        assert_eq!(report["issues"], 0);
        assert_eq!(report["games"][0]["directory_available"], true);
        assert_eq!(report["games"][0]["directory_status"], "available");
        assert_eq!(report["games"][0]["executable_status"], "not_configured");
        assert_eq!(report["games"][0]["healthy"], true);
        assert_eq!(report["games"][0]["launch_ready"], true);
        std::fs::remove_dir_all(root).expect("remove test installation");
    }

    #[test]
    fn verification_checks_configured_executables_without_modifying_them() {
        let root = std::env::temp_dir().join(format!(
            "amethys-verify-executable-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("bin")).expect("create install and bin");
        std::fs::write(root.join("bin/game.exe"), b"sentinel").expect("create executable fixture");
        let make_game = |executable: &str| amethys_ipc::IpcGameEntry {
            id: "game-exe".to_owned(),
            name: "Example".to_owned(),
            platform: "Test".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: root.to_string_lossy().into_owned(),
            install_locations: Vec::new(),
            executable: Some(executable.to_owned()),
        };
        let present = super::build_verify_report(&[make_game("bin/game.exe")]);
        assert_eq!(present["games"][0]["executable_status"], "available");
        assert_eq!(present["games"][0]["healthy"], true);
        assert_eq!(present["games"][0]["launch_ready"], true);
        assert_eq!(present["launch_ready"], 1);
        let missing = super::build_verify_report(&[make_game("bin/missing.exe")]);
        assert_eq!(missing["games"][0]["executable_status"], "missing");
        assert_eq!(missing["games"][0]["healthy"], false);

        let outside = root
            .parent()
            .expect("parent")
            .join(format!("amethys-verify-outside-{}.exe", std::process::id()));
        std::fs::write(&outside, b"outside").expect("create outside executable");
        let external = super::build_verify_report(&[make_game(&outside.to_string_lossy())]);
        assert_eq!(external["games"][0]["executable_status"], "invalid_path");
        assert_eq!(external["games"][0]["healthy"], false);
        std::fs::remove_file(&outside).expect("remove outside executable");

        let missing_outside = root.parent().expect("parent").join(format!(
            "amethys-verify-missing-outside-{}.exe",
            std::process::id()
        ));
        let external_missing =
            super::build_verify_report(&[make_game(&missing_outside.to_string_lossy())]);
        assert_eq!(
            external_missing["games"][0]["executable_status"], "invalid_path",
            "a missing absolute path outside the installation is still unsafe"
        );
        assert_eq!(external_missing["games"][0]["healthy"], false);

        let missing_traversal = root
            .join("missing-parent")
            .join("..")
            .join("..")
            .join("outside.exe");
        let traversal_report =
            super::build_verify_report(&[make_game(&missing_traversal.to_string_lossy())]);
        assert_eq!(
            traversal_report["games"][0]["executable_status"], "invalid_path",
            "an unresolved absolute traversal must not be classified as a harmless missing file"
        );
        assert_eq!(traversal_report["games"][0]["healthy"], false);

        #[cfg(unix)]
        {
            let link = root.join("bin/outside-link.exe");
            std::os::unix::fs::symlink(root.parent().unwrap().join("outside-target.exe"), &link)
                .expect("create symlink");
            let outside_target = root.parent().unwrap().join("outside-target.exe");
            std::fs::write(&outside_target, b"outside").expect("create symlink target");
            let symlinked = super::build_verify_report(&[make_game("bin/outside-link.exe")]);
            assert_eq!(symlinked["games"][0]["executable_status"], "invalid_path");
            assert_eq!(symlinked["games"][0]["healthy"], false);
            std::fs::remove_file(link).expect("remove symlink");
            std::fs::remove_file(outside_target).expect("remove symlink target");
        }

        assert_eq!(
            std::fs::read(root.join("bin/game.exe")).expect("fixture remains"),
            b"sentinel"
        );
        std::fs::remove_dir_all(root).expect("remove fixture");
    }

    #[test]
    fn verification_rejects_relative_executable_path_traversal() {
        let root = std::env::temp_dir().join(format!(
            "amethys-verify-traversal-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create installation root");
        let game = |executable: &str| amethys_ipc::IpcGameEntry {
            id: "game-path".to_owned(),
            name: "Example".to_owned(),
            platform: "Test".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: root.to_string_lossy().into_owned(),
            install_locations: Vec::new(),
            executable: Some(executable.to_owned()),
        };

        for unsafe_path in [
            "../outside.exe",
            r"..\\outside.exe",
            "bin/../../outside.exe",
            r"C:outside.exe",
            "bin/game.exe:alternate-stream",
            r"bin\\game.exe:alternate-stream",
        ] {
            assert_eq!(
                super::inspect_game_executable(&game(unsafe_path)),
                Some(super::PathCheck::InvalidPath),
                "must reject {unsafe_path}"
            );
        }
        assert!(super::is_safe_relative_executable("bin/game.exe"));
        std::fs::remove_dir_all(root).expect("remove installation root");
    }

    #[test]
    fn verification_distinguishes_missing_paths_from_non_directories() {
        let root = std::env::temp_dir().join(format!(
            "amethys-verify-status-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create fixture");
        let file = root.join("not-a-directory");
        std::fs::write(&file, b"sentinel").expect("create file");
        let missing = root.join("missing");
        assert_eq!(
            super::inspect_path(&missing, true),
            super::PathCheck::Missing
        );
        assert_eq!(
            super::inspect_path(&file, true),
            super::PathCheck::WrongType
        );
        std::fs::remove_dir_all(root).expect("remove fixture");
    }

    #[test]
    fn scan_json_report_has_a_versioned_read_only_schema() {
        let game = amethys_discovery::DetectedGame {
            platform_id: Some("123".to_owned()),
            name: "Example".to_owned(),
            install_path: std::path::PathBuf::from("/games/example"),
            platform: "Steam",
        };
        let outcome = amethys_discovery::DiscoveryOutcome {
            games: vec![game],
            cancelled: false,
            completed_sources: 2,
            total_sources: 2,
            sources: vec![
                amethys_discovery::DiscoverySourceReport {
                    source: "Steam".to_owned(),
                    found: 1,
                    status: "completed",
                    issues: 0,
                },
                amethys_discovery::DiscoverySourceReport {
                    source: "Heroic".to_owned(),
                    found: 0,
                    status: "degraded",
                    issues: 1,
                },
            ],
        };
        let report = super::build_scan_report(&outcome);
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["scan_complete"], false);
        assert_eq!(report["cancelled"], false);
        assert_eq!(report["completed_sources"], 2);
        assert_eq!(report["total_sources"], 2);
        assert_eq!(report["total_detected"], 1);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["sources"][0]["source"], "Steam");
        assert_eq!(report["sources"][0]["found"], 1);
        assert_eq!(report["sources"][1]["found"], 0);
        assert_eq!(report["sources"][1]["status"], "degraded");
        assert_eq!(report["sources"][1]["issues"], 1);
        assert_eq!(report["detected_games"][0]["name"], "Example");
        assert_eq!(report["detected_games"][0]["platform"], "Steam");
        assert_eq!(report["detected_games"][0]["platform_id"], "123");
        assert_eq!(
            report["detected_games"][0]["install_path"],
            "/games/example"
        );
    }

    #[test]
    fn scan_summary_includes_platforms_supported_on_current_os() {
        let platforms = super::supported_platforms();

        #[cfg(windows)]
        let expected: &[&str] = &[
            "Steam",
            "Epic Games",
            "Heroic",
            "GOG Galaxy",
            "Amazon Games",
            "EA app",
            "Ubisoft Connect",
            "Battle.net",
            "Riot Games",
            "Xbox app",
        ];
        // macOS is intentionally excluded from the 0.1 support matrix until
        // discovery can be validated on physical Mac hardware.
        #[cfg(target_os = "macos")]
        let expected: &[&str] = &[];
        #[cfg(target_os = "linux")]
        let expected: &[&str] = &["Steam", "Heroic"];

        for platform in expected {
            assert!(
                platforms
                    .iter()
                    .any(|supported| supported.eq_ignore_ascii_case(platform)),
                "scan summary must include {platform} on this operating system"
            );
        }
        assert_eq!(platforms.len(), expected.len());
    }

    #[test]
    fn detected_import_does_not_merge_different_platform_ids_at_the_same_path() {
        let saved = amethys_ipc::IpcGameEntry {
            id: "steam-1".to_owned(),
            name: "First game".to_owned(),
            platform: "Steam".to_owned(),
            platform_id: Some("100".to_owned()),
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/shared".to_owned(),
            install_locations: Vec::new(),
            executable: None,
        };
        let detected = amethys_discovery::DetectedGame {
            name: "Second game".to_owned(),
            platform: "Steam",
            platform_id: Some("200".to_owned()),
            install_path: std::path::PathBuf::from("/games/shared"),
        };

        assert!(!super::game_is_already_imported(&[saved], &detected));
    }

    #[test]
    fn detected_import_recognizes_secondary_installations_when_platform_identity_is_missing() {
        let root = std::env::temp_dir().join(format!(
            "amethys-secondary-dedup-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let primary = root.join("primary");
        let secondary = root.join("secondary");
        std::fs::create_dir_all(&primary).expect("primary install");
        std::fs::create_dir_all(&secondary).expect("secondary install");

        let saved = amethys_ipc::IpcGameEntry {
            id: "steam-1".to_owned(),
            name: "Example".to_owned(),
            platform: "Steam".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: primary.to_string_lossy().into_owned(),
            install_locations: vec![secondary.to_string_lossy().into_owned()],
            executable: None,
        };
        let detected = amethys_discovery::DetectedGame {
            name: "Example".to_owned(),
            platform: "steam",
            platform_id: Some("100".to_owned()),
            install_path: secondary.clone(),
        };

        assert!(super::game_is_already_imported(&[saved], &detected));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn detected_import_falls_back_to_path_when_platform_id_is_missing() {
        let saved = amethys_ipc::IpcGameEntry {
            id: "steam-1".to_owned(),
            name: "Example".to_owned(),
            platform: "Steam".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/example".to_owned(),
            install_locations: Vec::new(),
            executable: None,
        };
        let detected = amethys_discovery::DetectedGame {
            name: "Example".to_owned(),
            platform: "steam",
            platform_id: Some("100".to_owned()),
            install_path: std::path::PathBuf::from("/games/example"),
        };

        assert!(super::game_is_already_imported(&[saved], &detected));
    }

    #[test]
    fn filters_library_by_platform_case_insensitively() {
        let games = vec![
            amethys_ipc::IpcGameEntry {
                id: "steam-1".to_owned(),
                name: "Example".to_owned(),
                platform: "Steam".to_owned(),
                platform_id: Some("10".to_owned()),
                catalogue_game_id: None,
                catalogue_metadata: None,
                install_path: "A:/Steam/Example".to_owned(),
                install_locations: Vec::new(),
                executable: None,
            },
            amethys_ipc::IpcGameEntry {
                id: "epic-1".to_owned(),
                name: "Example".to_owned(),
                platform: "Epic Games".to_owned(),
                platform_id: Some("10".to_owned()),
                catalogue_game_id: None,
                catalogue_metadata: None,
                install_path: "A:/Epic/Example".to_owned(),
                install_locations: Vec::new(),
                executable: None,
            },
        ];
        let steam = super::filter_games_by_platform(&games, "sTEAM");
        assert_eq!(steam.len(), 1);
        assert_eq!(steam[0].id, "steam-1");
        assert!(super::filter_games_by_platform(&games, "GOG").is_empty());
        assert!(super::filter_games_by_platform(&games, "  ").is_empty());
    }

    #[test]
    fn searches_library_metadata_case_insensitively_and_with_multiple_terms() {
        let games = vec![
            amethys_ipc::IpcGameEntry {
                id: "steam-1".to_owned(),
                name: "Clair Obscur: Expedition 33".to_owned(),
                platform: "Steam".to_owned(),
                platform_id: Some("1903340".to_owned()),
                catalogue_game_id: Some("amethys-1001".to_owned()),
                catalogue_metadata: Some(amethys_ipc::IpcGameMetadata {
                    genres: vec!["RPG".to_owned(), "Adventure".to_owned()],
                    developer: Some("Sandfall Interactive".to_owned()),
                    publisher: Some("Kepler Interactive".to_owned()),
                    release_date: Some("2025-04-24".to_owned()),
                    description: Some("A journey through a dark fantasy world.".to_owned()),
                }),
                install_path: "A:/SteamLibrary/steamapps/common/Expedition 33".to_owned(),
                install_locations: Vec::new(),
                executable: Some("Expedition33.exe".to_owned()),
            },
            amethys_ipc::IpcGameEntry {
                id: "epic-1".to_owned(),
                name: "Fortnite".to_owned(),
                platform: "Epic Games".to_owned(),
                platform_id: Some("Fortnite".to_owned()),
                catalogue_game_id: None,
                catalogue_metadata: None,
                install_path: "A:/Epic Games/Fortnite".to_owned(),
                install_locations: Vec::new(),
                executable: None,
            },
        ];

        let by_name = super::search_saved_games(&games, "CLAIR obscur");
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].id, "steam-1");

        for query in [
            "rpg adventure",
            "sandfall interactive",
            "kepler interactive",
            "2025-04",
            "dark fantasy",
            "amethys-1001",
        ] {
            let results = super::search_saved_games(&games, query);
            assert_eq!(results.len(), 1, "query {query:?}");
            assert_eq!(results[0].id, "steam-1");
        }

        let by_platform_and_id = super::search_saved_games(&games, "steam 1903340");
        assert_eq!(by_platform_and_id.len(), 1);
        assert_eq!(by_platform_and_id[0].id, "steam-1");

        let by_path = super::search_saved_games(&games, "epic games fortnite");
        assert_eq!(by_path.len(), 1);
        assert_eq!(by_path[0].id, "epic-1");

        assert!(super::search_saved_games(&games, "missing title").is_empty());
        assert!(super::search_saved_games(&games, "   ").is_empty());
    }

    #[test]
    fn accepts_supported_commands() {
        assert_eq!(parse_command(Some("ping")), Ok(IpcCommand::Ping));
        assert_eq!(parse_command(Some("status")), Ok(IpcCommand::GetStatus));
        assert_eq!(parse_command(Some("games")), Ok(IpcCommand::ListGames));
    }

    #[test]
    fn parses_game_management_commands() {
        let list = vec!["games".to_owned(), "list".to_owned()];
        assert_eq!(parse_arguments(&list), Ok(IpcCommand::ListGames));

        let add = vec![
            "games".to_owned(),
            "add".to_owned(),
            "Game".to_owned(),
            "Steam".to_owned(),
            "/games/game".to_owned(),
            "game.exe".to_owned(),
        ];
        assert_eq!(
            parse_arguments(&add),
            Ok(IpcCommand::AddGame {
                name: "Game".to_owned(),
                platform: "Steam".to_owned(),
                install_path: "/games/game".to_owned(),
                executable: Some("game.exe".to_owned()),
            })
        );
        let remove = vec![
            "games".to_owned(),
            "remove".to_owned(),
            "game-id".to_owned(),
        ];
        assert_eq!(
            parse_arguments(&remove),
            Ok(IpcCommand::RemoveGame {
                id: "game-id".to_owned()
            })
        );
        let add_without_executable = vec![
            "games".to_owned(),
            "add".to_owned(),
            "Game".to_owned(),
            "Steam".to_owned(),
            "/games/game".to_owned(),
        ];
        assert_eq!(
            parse_arguments(&add_without_executable),
            Ok(IpcCommand::AddGame {
                name: "Game".to_owned(),
                platform: "Steam".to_owned(),
                install_path: "/games/game".to_owned(),
                executable: None,
            })
        );
        assert!(
            parse_arguments(&[
                "games".into(),
                "add".into(),
                "Game".into(),
                "Steam".into(),
                "/games/game".into(),
                "game.exe".into(),
                "unexpected".into(),
            ])
            .is_err()
        );
    }

    #[test]
    fn rejects_missing_or_unknown_commands() {
        assert!(parse_command(None).is_err());
        assert!(parse_command(Some("launch")).is_err());
        assert!(parse_arguments(&["games".into(), "launch".into()]).is_err());
        assert_eq!(
            parse_arguments(&[
                "games".into(),
                "set-executable".into(),
                "game-id".into(),
                "bin/game".into(),
            ]),
            Ok(IpcCommand::SetGameExecutable {
                id: "game-id".into(),
                executable: "bin/game".into(),
            })
        );
    }

    #[test]
    fn relative_executable_validation_rejects_cross_platform_traversal() {
        assert!(super::is_safe_relative_executable("bin/game.exe"));
        assert!(super::is_safe_relative_executable("game"));
        for invalid in [
            "",
            ".",
            "./game",
            "../outside",
            r"..\outside",
            r"C:\outside\game.exe",
            r"\\server\share\game.exe",
            "bin/../outside",
            "bin:alternate/game",
        ] {
            assert!(
                !super::is_safe_relative_executable(invalid),
                "unsafe executable path should be rejected: {invalid:?}"
            );
        }
    }

    #[test]
    fn launch_path_must_resolve_inside_the_registered_install() {
        let root = std::env::temp_dir().join(format!(
            "amethys-launch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create install");
        let executable = root.join(if cfg!(windows) { "game.exe" } else { "game" });
        std::fs::write(&executable, b"test executable").expect("create executable");
        let game = amethys_ipc::IpcGameEntry {
            id: "game-id".into(),
            name: "Example".into(),
            platform: "Test".into(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: root.to_string_lossy().into_owned(),
            install_locations: Vec::new(),
            executable: Some(
                executable
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            ),
        };
        assert_eq!(
            super::resolve_launch_executable(&game).expect("safe executable resolves"),
            executable.canonicalize().expect("canonical executable")
        );

        let mut traversal = game.clone();
        traversal.executable = Some("../outside".into());
        assert!(super::resolve_launch_executable(&traversal).is_err());

        let outside = root
            .parent()
            .expect("parent")
            .join(format!("amethys-outside-{}", std::process::id()));
        std::fs::write(&outside, b"outside").expect("create outside file");
        let mut absolute_outside = game.clone();
        absolute_outside.executable = Some(outside.to_string_lossy().into_owned());
        assert!(super::resolve_launch_executable(&absolute_outside).is_err());

        std::fs::remove_file(outside).expect("remove outside fixture");
        std::fs::remove_dir_all(root).expect("cleanup install");
    }

    #[cfg(unix)]
    #[test]
    fn launch_path_rejects_symlinks_that_escape_the_registered_install() {
        let root = std::env::temp_dir().join(format!(
            "amethys-launch-symlink-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create install");
        let outside = root
            .parent()
            .expect("temporary directory has a parent")
            .join(format!("amethys-launch-target-{}", std::process::id()));
        std::fs::write(&outside, b"outside").expect("create external target");
        let link = root.join("linked-game");
        std::os::unix::fs::symlink(&outside, &link).expect("create escaping symlink");

        let game = amethys_ipc::IpcGameEntry {
            id: "game-id".into(),
            name: "Example".into(),
            platform: "Test".into(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: root.to_string_lossy().into_owned(),
            install_locations: Vec::new(),
            executable: Some("linked-game".into()),
        };

        assert!(
            super::resolve_launch_executable(&game).is_err(),
            "an executable symlink resolving outside the install must be rejected"
        );

        std::fs::remove_file(link).expect("remove symlink");
        std::fs::remove_file(outside).expect("remove external target");
        std::fs::remove_dir_all(root).expect("remove install");
    }

    #[test]
    fn explains_core_states_in_french() {
        assert_eq!(status_label(IpcCoreStatus::Running), "en fonctionnement");
        assert_eq!(status_label(IpcCoreStatus::Stopped), "arrêté");
    }
}
