//! Interactive Amethys Launcher application built on GhostEngine's own UI pieces:
//! `ScrollViewport` (scrolling), `UiInteraction` (hover / press / click dispatch)
//! and GhostEngine's public DesktopHost event loop.
//!
//! Pages are pre-rendered once per state change with `pages::*` and blitted
//! every frame. Everything that moves (hover fades, page transitions, smooth
//! scrolling, toasts) is composited on top of that cached image, so animation
//! stays cheap. The window is resizable: the layout follows the real size.
//!
//! Every production value shown comes from Amethys Core, the local filesystem or
//! the discovery service. The explicit price-preview mode is the sole exception:
//! it uses local fixtures and visibly marks every displayed amount as simulated.

use crate::covers::CoverStore;
use crate::gfx::{
    self, alpha, fb_fill, fb_fill_rrect, fb_stroke_rrect, Action, FamilyPolicyField, Fonts, Hit, Hover, Icon, Page,
    Painter, State, W,
};
use crate::pages::{self, Active, DetailView, Layout, LibraryView, SettingsView, SidebarInfo};
use crate::status::{self, GameStatus};
use amethys_ipc::{IpcCatalogGameDetail, IpcCatalogSearchEntry, IpcGameEntry};
use ghostengine::{
    Color, Framebuffer, InputState, LayoutDirection, Point, Rect, ScrollViewport, UiInteraction,
};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameOutcome {
    pub redraw_soon: bool,
    pub should_quit: bool,
}

impl FrameOutcome {
    const fn idle() -> Self {
        Self {
            redraw_soon: false,
            should_quit: false,
        }
    }

    const fn animating() -> Self {
        Self {
            redraw_soon: true,
            should_quit: false,
        }
    }

    const fn quit() -> Self {
        Self {
            redraw_soon: false,
            should_quit: true,
        }
    }
}

enum ScanMessage {
    Progress(amethys_discovery::DiscoveryProgress),
    Finished(amethys_discovery::DiscoveryOutcome),
}

enum CoreMutationTask {
    Import {
        detected: amethys_discovery::DetectedGame,
        context: (String, String, std::path::PathBuf),
    },
    ImportMany(Vec<amethys_discovery::DetectedGame>),
    Remove {
        id: String,
    },
    SetExecutable {
        id: String,
        executable: String,
    },
    SetPrimaryLocation {
        id: String,
        path: String,
    },
    RemoveSecondaryLocation {
        id: String,
        path: String,
    },
}

enum UpdateTaskResult {
    Checked(Result<Option<crate::update_service::UpdateManifest>, String>),
    Progress(u64, u64),
    Downloaded(Result<std::path::PathBuf, String>),
}

enum StoreTaskResult {
    Search(Result<Vec<IpcCatalogSearchEntry>, String>),
    /// Personalized results were empty, so the complete catalogue is shown instead.
    RecommendationsFallback(Result<Vec<IpcCatalogSearchEntry>, String>),
    Detail(Result<Box<IpcCatalogGameDetail>, String>),
    Synchronized(Result<(String, u64), String>),
    /// A refresh failed, but the Core may still have a previously verified offline index.
    SynchronizedFallback {
        sync_error: String,
        result: Result<Vec<IpcCatalogSearchEntry>, String>,
        discovery_fallback: bool,
    },
}

#[derive(Clone, Copy)]
enum SocialFriendOperation {
    Request,
    Accept,
    Decline,
    Remove,
    Block,
}

enum FamilyOperation {
    Create,
    Invite { family_id: Uuid, handle: String },
    Accept { family_id: Uuid },
    Decline { family_id: Uuid },
    Remove { family_id: Uuid, child_account_id: Uuid },
    UpdatePolicy {
        family_id: Uuid,
        child_account_id: Uuid,
        policy: crate::account_client::FamilyChildPolicy,
    },
}

enum AccountTask {
    LoadGaming {
        access_token: Zeroizing<String>,
        handle: String,
    },
    SyncGameSessions {
        access_token: Zeroizing<String>,
    },
    LoadPublicProfile {
        access_token: Option<Zeroizing<String>>,
        handle: String,
    },
    Register {
        email: String,
        password: Zeroizing<String>,
        display_name: String,
        handle: String,
        first_name: String,
        last_name: String,
        age_band: String,
    },
    CheckHandle {
        handle: String,
    },
    Login {
        email: String,
        password: Zeroizing<String>,
    },
    VerifyLoginRecovery {
        challenge: crate::account_client::LoginChallenge,
        code: Zeroizing<String>,
        email: String,
        remember_me: bool,
    },
    LoginPasskey {
        challenge: crate::account_client::LoginChallenge,
        email: String,
        remember_me: bool,
    },
    AddPasskey {
        access_token: Zeroizing<String>,
    },
    BeginInitialPasskey {
        onboarding_token: Zeroizing<String>,
    },
    GenerateRecoveryCodes {
        access_token: Zeroizing<String>,
    },
    RequestPasswordReset {
        email: String,
    },
    ConfirmPasswordReset {
        token: Zeroizing<String>,
        new_password: Zeroizing<String>,
    },
    VerifyEmail {
        email: String,
        code: Zeroizing<String>,
    },
    ResendVerification {
        email: String,
    },
    BeginTotp {
        onboarding_token: Zeroizing<String>,
        email: String,
    },
    RecoverTotp {
        email: String,
        password: Zeroizing<String>,
    },
    ConfirmTotp {
        onboarding_token: Zeroizing<String>,
        credential_id: String,
        code: Zeroizing<String>,
    },
    VerifyLoginTotp {
        challenge: crate::account_client::LoginChallenge,
        factor_id: String,
        code: Zeroizing<String>,
        email: String,
        remember_me: bool,
    },
    Logout {
        access_token: Zeroizing<String>,
        clear_saved: bool,
    },
    ClearRememberedSession,
    Refresh {
        refresh_token: Zeroizing<String>,
        request_id: Uuid,
        email: String,
        remember_me: bool,
    },
    RestoreSession,
    LoadSessions {
        access_token: Zeroizing<String>,
    },
    LoadFactors {
        access_token: Zeroizing<String>,
    },
    LoadPasskeys {
        access_token: Zeroizing<String>,
    },
    RevokePasskey {
        access_token: Zeroizing<String>,
        credential_id: String,
    },
    LoadSocialProfile {
        access_token: Zeroizing<String>,
    },
    SyncAccountLocale {
        access_token: Zeroizing<String>,
        locale: String,
    },
    SaveSocialProfile {
        access_token: Zeroizing<String>,
        handle: String,
        bio: String,
        profile_visibility: String,
        activity_visibility: String,
        show_presence: bool,
        show_game_activity: bool,
        preferred_locale: String,
    },
    UploadProfileAsset {
        access_token: Zeroizing<String>,
        kind: crate::account_client::ProfileAssetKind,
        path: std::path::PathBuf,
    },
    DeleteProfileAsset {
        access_token: Zeroizing<String>,
        kind: crate::account_client::ProfileAssetKind,
    },
    LoadFriends {
        access_token: Zeroizing<String>,
    },
    ExportAccountData {
        access_token: Zeroizing<String>,
    },
    LoadFamilies {
        access_token: Zeroizing<String>,
    },
    FamilyAction {
        access_token: Zeroizing<String>,
        operation: FamilyOperation,
    },
    FriendAction {
        access_token: Zeroizing<String>,
        handle: String,
        operation: SocialFriendOperation,
    },
    Reauthenticate {
        access_token: Zeroizing<String>,
        factor_id: String,
        code: Zeroizing<String>,
    },
    RevokeSession {
        access_token: Zeroizing<String>,
        session_id: String,
    },
    RevokeOthers {
        access_token: Zeroizing<String>,
    },
    ChangePassword {
        access_token: Zeroizing<String>,
        current_password: Zeroizing<String>,
        new_password: Zeroizing<String>,
    },
}

enum AccountTaskResult {
    GameSessionsSynced(Result<usize, crate::account_client::AccountApiError>),
    GamingLoaded(
        Result<crate::account_client::ProfileGaming, crate::account_client::AccountApiError>,
    ),
    PublicProfileLoaded {
        handle: String,
        profile:
            Result<crate::account_client::SocialProfile, crate::account_client::AccountApiError>,
        gaming: Option<crate::account_client::ProfileGaming>,
    },
    RecoveryCodesGenerated(
        Result<crate::account_client::RecoveryCodes, crate::account_client::AccountApiError>,
    ),
    PasswordResetRequested(
        Result<crate::account_client::Accepted, crate::account_client::AccountApiError>,
    ),
    PasswordResetConfirmed(Result<(), crate::account_client::AccountApiError>),
    Registered(Result<crate::account_client::Accepted, crate::account_client::AccountApiError>),
    HandleChecked(
        Result<crate::account_client::HandleAvailability, crate::account_client::AccountApiError>,
    ),
    Login(Result<crate::account_client::LoginChallenge, crate::account_client::AccountApiError>),
    EmailVerified(
        Result<crate::account_client::OnboardingToken, crate::account_client::AccountApiError>,
    ),
    VerificationResent(
        Result<crate::account_client::Accepted, crate::account_client::AccountApiError>,
    ),
    TotpBegun(
        Result<crate::account_client::TotpEnrollment, crate::account_client::AccountApiError>,
    ),
    TotpBootstrapRenewed(
        Result<crate::account_client::OnboardingToken, crate::account_client::AccountApiError>,
    ),
    TotpConfirmed(Result<(), crate::account_client::AccountApiError>),
    LoginVerified(
        Result<
            (crate::account_client::SessionTokens, Option<String>),
            crate::account_client::AccountApiError,
        >,
    ),
    LoggedOut(
        Result<(), crate::account_client::AccountApiError>,
        Option<String>,
    ),
    RememberedSessionCleared(Result<(), String>),
    Refreshed {
        result: Result<
            (crate::account_client::SessionTokens, Option<String>),
            crate::account_client::AccountApiError,
        >,
        rotation_attempted: bool,
    },
    Restored(
        Result<Option<(crate::account_client::SessionTokens, String, Option<String>)>, String>,
    ),
    SessionsLoaded(
        Result<Vec<crate::account_client::SessionSummary>, crate::account_client::AccountApiError>,
    ),
    FactorsLoaded(
        Result<Vec<crate::account_client::MfaFactor>, crate::account_client::AccountApiError>,
    ),
    PasskeysLoaded(
        Result<Vec<crate::account_client::PasskeyFactor>, crate::account_client::AccountApiError>,
    ),
    PasskeyRevoked(Result<(), crate::account_client::AccountApiError>),
    PasskeyAdded(Result<String, crate::account_client::AccountApiError>),
    InitialPasskeyCompleted(
        Result<crate::account_client::RecoveryCodes, crate::account_client::AccountApiError>,
    ),
    SocialProfileLoaded(
        Result<
            (
                crate::account_client::SocialProfile,
                Option<ghostengine::Texture>,
                Option<ghostengine::Texture>,
            ),
            crate::account_client::AccountApiError,
        >,
    ),
    SocialProfileSaved(
        Result<
            (
                crate::account_client::SocialProfile,
                Option<ghostengine::Texture>,
                Option<ghostengine::Texture>,
            ),
            crate::account_client::AccountApiError,
        >,
    ),
    ProfileAssetChanged(
        Result<
            (
                crate::account_client::SocialProfile,
                Option<ghostengine::Texture>,
                Option<ghostengine::Texture>,
            ),
            String,
        >,
    ),
    FriendsLoaded(
        Result<
            (
                Vec<crate::account_client::FriendSummary>,
                Vec<crate::account_client::FriendRequestSummary>,
            ),
            crate::account_client::AccountApiError,
        >,
    ),
    FamilyMembersLoaded(
        Result<Vec<crate::account_client::FamilyMember>, crate::account_client::AccountApiError>,
    ),
    FamilyActionDone(Result<(), crate::account_client::AccountApiError>),
    FriendActionDone(Result<(), crate::account_client::AccountApiError>),
    AccountDataExported(Result<std::path::PathBuf, String>),
    Reauthenticated(Result<i64, crate::account_client::AccountApiError>),
    SessionRevoked(Result<(), crate::account_client::AccountApiError>),
    OthersRevoked(
        Result<crate::account_client::RevokedSessions, crate::account_client::AccountApiError>,
    ),
    PasswordChanged(Result<(), crate::account_client::AccountApiError>),
}

enum CoreMutationResult {
    Imported {
        context: (String, String, std::path::PathBuf),
        result: Result<IpcGameEntry, String>,
    },
    ImportedMany(
        Vec<(
            amethys_discovery::DetectedGame,
            Result<IpcGameEntry, String>,
        )>,
    ),
    Removed(Result<bool, String>),
    ExecutableUpdated {
        id: String,
        result: Result<IpcGameEntry, String>,
    },
    PrimaryLocationUpdated {
        id: String,
        path: String,
        result: Result<IpcGameEntry, String>,
    },
    SecondaryLocationRemoved {
        id: String,
        result: Result<IpcGameEntry, String>,
    },
}

/// Keeps the selected product attached to its stable local game identity
/// when a library refresh changes the order of entries.
fn store_navigation_refresh_action(
    is_store_page: bool,
    store_loading: bool,
    refresh_pending: bool,
    has_catalogue: bool,
) -> Option<bool> {
    if !is_store_page || store_loading {
        None
    } else if !has_catalogue {
        Some(true)
    } else if refresh_pending {
        Some(false)
    } else {
        None
    }
}

fn library_filter_after_refresh(
    previous_games: &[IpcGameEntry],
    selected_filter: usize,
    refreshed_games: &[IpcGameEntry],
) -> usize {
    let Some(selected_platform) = selected_filter
        .checked_sub(1)
        .and_then(|index| pages::library_platforms(previous_games).get(index).cloned())
    else {
        return 0;
    };
    pages::library_platforms(refreshed_games)
        .iter()
        .position(|platform| platform.eq_ignore_ascii_case(&selected_platform))
        .map_or(0, |index| index + 1)
}

fn page_after_selected_game_refresh(
    current_page: Page,
    had_selection: bool,
    selection_survives: bool,
) -> Page {
    if current_page == Page::Product && had_selection && !selection_survives {
        Page::Library
    } else {
        current_page
    }
}

#[cfg(test)]
fn ready_game_count_for_selected_installations(
    games: &[IpcGameEntry],
    selected_paths: &HashMap<String, String>,
) -> usize {
    games
        .iter()
        .filter(|game| {
            let selected_path = selected_paths
                .get(&game.id)
                .map(String::as_str)
                .unwrap_or(&game.install_path);
            status::status_for_installation(game, selected_path).is_ready()
        })
        .count()
}

fn selected_game_index_after_refresh(
    previous_games: &[IpcGameEntry],
    selected_index: Option<usize>,
    refreshed_games: &[IpcGameEntry],
) -> Option<usize> {
    let selected_id = selected_index
        .and_then(|index| previous_games.get(index))
        .map(|game| game.id.as_str())?;
    refreshed_games
        .iter()
        .position(|game| game.id == selected_id)
}

/// Builds one ownership signal per distinct local game, even when multiple
/// installations differ only by path, title punctuation, or ID padding.
/// Canonical IDs and local metadata can describe the same game; the catalogue
/// recommender merges both sources by maximum per-genre count to avoid double weight.
fn has_recommendation_profile_for_games(games: &[IpcGameEntry]) -> bool {
    let (_, owned_ids, owned_names) = recommendation_profile_for_games(games);
    !owned_ids.is_empty() || !owned_names.is_empty()
}

fn normalize_recommendation_title(value: &str) -> String {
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

fn recommendation_profile_for_games(
    games: &[IpcGameEntry],
) -> (Vec<String>, Vec<u64>, Vec<String>) {
    let mut owned_genres = Vec::new();
    let mut owned_ids = Vec::new();
    let mut owned_names = Vec::with_capacity(games.len());
    let mut seen_ids = std::collections::HashSet::new();
    let mut seen_names = std::collections::HashSet::new();

    // Resolve all known canonical identities before processing title fallbacks.
    // Otherwise an unlinked duplicate appearing earlier in the library would
    // be counted once by title and again when its linked installation appears.
    let canonical_names = games
        .iter()
        .filter(|game| {
            game.catalogue_game_id
                .as_deref()
                .and_then(|value| value.parse::<u64>().ok())
                .is_some_and(|id| id != 0)
        })
        .map(|game| normalize_recommendation_title(&game.name))
        .filter(|name| !name.is_empty())
        .collect::<std::collections::HashSet<_>>();

    for game in games {
        let normalized_name = normalize_recommendation_title(&game.name);
        let catalogue_id = game
            .catalogue_game_id
            .as_deref()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|id| *id != 0);
        let duplicate = if let Some(id) = catalogue_id {
            if !normalized_name.is_empty() {
                seen_names.insert(normalized_name.clone());
            }
            !seen_ids.insert(id)
        } else {
            !normalized_name.is_empty() && !seen_names.insert(normalized_name.clone())
        };
        if duplicate {
            continue;
        }

        if !normalized_name.is_empty()
            && (catalogue_id.is_some() || !canonical_names.contains(&normalized_name))
        {
            if let Some(metadata) = &game.catalogue_metadata {
                let mut seen_genres = std::collections::HashSet::new();
                for genre in &metadata.genres {
                    let genre = genre.trim();
                    let key = normalize_recommendation_title(genre);
                    if !key.is_empty() && seen_genres.insert(key) && owned_genres.len() < 512 {
                        owned_genres.push(genre.to_owned());
                    }
                }
            }
        }

        if let Some(id) = catalogue_id {
            // Canonical IDs are authoritative. A title fallback here could
            // incorrectly mark a different catalogue game with the same
            // display name as owned.
            owned_ids.push(id);
        } else if !normalized_name.is_empty() && !canonical_names.contains(&normalized_name) {
            // A canonical installation with this title is authoritative even
            // if it occurs later in the library. Avoid counting an unlinked
            // duplicate as a second game.
            owned_names.push(game.name.clone());
        }
    }

    (owned_genres, owned_ids, owned_names)
}

/// Default window size (the window itself can be resized freely).
pub const WIN_W: u32 = 1440;
pub const WIN_H: u32 = 900;
/// Smallest window the layout is designed for.
pub const MIN_W: u32 = 360;
/// Smallest supported physical client-area height.
pub const MIN_H: u32 = 200;

const PANEL_W: i32 = 520;
const PANEL_H: i32 = 500;
/// Cards added each time "Afficher plus" is used.
const PAGE_SIZE: usize = 48;
/// Search input is intentionally bounded so pasted text cannot trigger huge IPC
/// payloads or expensive per-frame layout work.
const MAX_SEARCH_QUERY_CHARS: usize = 256;
/// Executable paths may be long on supported filesystems, but remain bounded.
const MAX_EXECUTABLE_PATH_CHARS: usize = 4_096;

/// Appends printable Unicode text without exceeding a field's character limit.
fn append_text_bounded(target: &mut String, text: &str, max_chars: usize) -> bool {
    let remaining = max_chars.saturating_sub(target.chars().count());
    let mut changed = false;
    for character in text
        .chars()
        .filter(|character| !character.is_control())
        .take(remaining)
    {
        target.push(character);
        changed = true;
    }
    changed
}

/// Mirrors the account server's password policy for immediate desktop feedback.
/// The account server repeats the validation and remains authoritative.
fn password_policy_valid(password: &str) -> bool {
    let characters = password.chars();
    let length = characters.clone().count();
    (8..=128).contains(&length)
        && password.len() <= 1024
        && characters
            .clone()
            .any(|character| character.is_ascii_uppercase())
        && characters
            .clone()
            .any(|character| character.is_ascii_lowercase())
        && characters
            .clone()
            .any(|character| character.is_ascii_digit())
        && characters.clone().any(|character| {
            !character.is_alphanumeric() && !character.is_whitespace() && !character.is_control()
        })
}
const DESKTOP_PREFERENCES_FILE: &str = "launcher-preferences-v1";
const DESKTOP_SETTINGS_FILE: &str = "launcher-settings-v1";

#[derive(Clone, Debug, PartialEq, Eq)]
struct DesktopSettings {
    startup_page: usize,
    close_after_launch: bool,
    keep_agent_running_on_close: bool,
    confirm_before_remove: bool,
    notifications_enabled: bool,
    accent_color: u32,
    custom_colors: [u32; 8],
    custom_color_count: usize,
    /// Interface language and its number-format conventions.
    locale: usize,
    /// Preferred ISO-4217 price currency, independent from interface language.
    currency: String,
    pricing_country: String,
    /// Unix time until which the startup sign-in prompt stays hidden (i64::MAX = never ask again).
    login_prompt_snooze_until: i64,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            startup_page: 0,
            close_after_launch: false,
            keep_agent_running_on_close: false,
            confirm_before_remove: true,
            notifications_enabled: true,
            accent_color: 0xB59BFF,
            custom_colors: [0; 8],
            custom_color_count: 0,
            locale: crate::locale::DEFAULT_LOCALE,
            currency: crate::locale::locale(crate::locale::DEFAULT_LOCALE)
                .currency
                .clone(),
            pricing_country: crate::locale::DEFAULT_PRICING_COUNTRY.to_owned(),
            login_prompt_snooze_until: 0,
        }
    }
}

fn load_desktop_settings(path: &std::path::Path) -> DesktopSettings {
    restore_backup_if_missing(path);
    let Some(contents) = read_bounded_text_file(path, MAX_DESKTOP_PREFERENCES_BYTES) else {
        return DesktopSettings::default();
    };
    let mut schema = None;
    let mut stored_currency = None;
    let mut settings = DesktopSettings::default();
    for line in contents.lines() {
        if let Some(value) = line.strip_prefix("schema=") {
            schema = value.parse::<u32>().ok();
        } else if let Some(value) = line.strip_prefix("startup_page=") {
            settings.startup_page = value.parse::<usize>().unwrap_or(usize::MAX);
        } else if let Some(value) = line.strip_prefix("close_after_launch=") {
            settings.close_after_launch = match value {
                "true" => true,
                "false" => false,
                _ => return DesktopSettings::default(),
            };
        } else if let Some(value) = line.strip_prefix("keep_agent_running_on_close=") {
            settings.keep_agent_running_on_close = match value {
                "true" => true,
                "false" => false,
                _ => return DesktopSettings::default(),
            };
        } else if let Some(value) = line.strip_prefix("confirm_before_remove=") {
            settings.confirm_before_remove = match value {
                "true" => true,
                "false" => false,
                _ => return DesktopSettings::default(),
            };
        } else if let Some(value) = line.strip_prefix("notifications_enabled=") {
            settings.notifications_enabled = match value {
                "true" => true,
                "false" => false,
                _ => return DesktopSettings::default(),
            };
        } else if let Some(value) = line.strip_prefix("accent_color=") {
            settings.accent_color = if schema.unwrap_or(0) < 4 {
                match value.parse::<u32>() {
                    Ok(0) => 0xB59BFF,
                    Ok(1) => 0x75C8FF,
                    _ => u32::MAX,
                }
            } else {
                u32::from_str_radix(value.trim_start_matches('#'), 16).unwrap_or(u32::MAX)
            };
        } else if let Some(value) = line.strip_prefix("custom_colors=") {
            let mut parsed = [0_u32; 8];
            for (index, entry) in value
                .split(',')
                .filter(|entry| !entry.trim().is_empty())
                .take(8)
                .enumerate()
            {
                let Ok(color) = u32::from_str_radix(entry.trim().trim_start_matches('#'), 16)
                else {
                    return DesktopSettings::default();
                };
                if color > 0x00FF_FFFF {
                    return DesktopSettings::default();
                }
                parsed[index] = color;
                settings.custom_color_count = index + 1;
            }
            settings.custom_colors = parsed;
        } else if let Some(value) = line.strip_prefix("locale=") {
            settings.locale =
                crate::locale::locale_index(value).unwrap_or(crate::locale::DEFAULT_LOCALE);
        } else if let Some(value) = line.strip_prefix("currency=") {
            stored_currency = Some(value.trim().to_ascii_uppercase());
        } else if let Some(value) = line.strip_prefix("login_prompt_snooze_until=") {
            settings.login_prompt_snooze_until = value.trim().parse::<i64>().unwrap_or(0).max(0);
        }
    }
    if !matches!(schema, Some(1..=10))
        || settings.startup_page > 1
        || settings.accent_color > 0x00FF_FFFF
    {
        DesktopSettings::default()
    } else {
        let legacy_locale = crate::locale::locale(settings.locale);
        let legacy_region_currency = legacy_locale.currency.clone();
        settings.locale = crate::locale::canonical_language_locale_index(settings.locale);
        settings.currency = stored_currency
            .filter(|currency| crate::locale::currency_option_index(currency).is_some())
            .unwrap_or(legacy_region_currency);
        settings.pricing_country =
            crate::locale::pricing_country_for_preferences(settings.locale, &settings.currency);
        settings
    }
}

fn save_desktop_settings(
    path: &std::path::Path,
    settings: &DesktopSettings,
) -> std::io::Result<()> {
    let custom_colors = settings.custom_colors[..settings.custom_color_count.min(8)]
        .iter()
        .map(|color| format!("{color:06X}"))
        .collect::<Vec<_>>()
        .join(",");
    let contents = format!(
        "schema=10\nstartup_page={}\nclose_after_launch={}\nkeep_agent_running_on_close={}\nconfirm_before_remove={}\nnotifications_enabled={}\naccent_color={:06X}\ncustom_colors={}\nlocale={}\ncurrency={}\npricing_country={}\nlogin_prompt_snooze_until={}\n",
        settings.startup_page.min(1),
        settings.close_after_launch,
        settings.keep_agent_running_on_close,
        settings.confirm_before_remove,
        settings.notifications_enabled,
        settings.accent_color & 0x00FF_FFFF,
        custom_colors,
        crate::locale::locale(settings.locale).tag,
        settings.currency,
        settings.pricing_country,
        settings.login_prompt_snooze_until.max(0),
    );
    write_atomic_text_file(path, &contents)
}

/// Target frame time while something is animating (about 60 images/s).
pub const FRAME_INTERVAL: Duration = Duration::from_millis(16);
const PAGE_FADE_S: f32 = 0.22;
const HOVER_IN_S: f32 = 0.12;
const HOVER_OUT_S: f32 = 0.22;
const SCROLL_RATE: f32 = 16.0;
fn fit_stats_panel_scale(win_w: u32, win_h: u32, layout_scale: f32) -> f32 {
    let width_scale = win_w.saturating_sub(20) as f32 / PANEL_W as f32;
    let height_scale = win_h.saturating_sub(62) as f32 / PANEL_H as f32;
    layout_scale.min(width_scale).min(height_scale).max(0.1)
}

#[derive(Clone, Copy)]
struct Bench {
    page_avg: f64,
    page_min: f64,
    page_max: f64,
    page_n: u32,
    frame_avg: f64,
    frame_n: u32,
}

// ----------------------------------------------------------------- animation
fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Moves `level` toward `target` at a constant speed (`seconds` for a full 0..1 sweep).
fn step_level(level: f32, target: f32, dt: f32, seconds: f32) -> f32 {
    let step = dt / seconds.max(0.001);
    if level < target {
        (level + step).min(target)
    } else {
        (level - step).max(target)
    }
}

/// Opacity of a toast `age` seconds after it appeared: quick fade in, slow fade out.
fn toast_opacity(age: f32, life: f32) -> f32 {
    let fade_in = (age / 0.18).clamp(0.0, 1.0);
    let fade_out = ((life - age) / 0.30).clamp(0.0, 1.0);
    fade_in.min(fade_out)
}

/// Computes the next actionable hit index for keyboard navigation.
fn focus_index_for_action(hits: &[Hit], action: Action) -> Option<usize> {
    hits.iter().position(|hit| hit.action == action)
}

/// Returns the next focusable hit, wrapping at either end of the page.
fn next_focus_index(current: Option<usize>, count: usize, backwards: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(match (current, backwards) {
        (None, false) => 0,
        (None, true) => count - 1,
        (Some(index), false) => (index + 1) % count,
        (Some(index), true) => (index + count - 1) % count,
    })
}

/// Keeps Tab navigation inside the destructive confirmation while it is open.
fn next_modal_focus_index(hits: &[Hit], current: Option<usize>, backwards: bool) -> Option<usize> {
    let modal_indices: Vec<usize> = hits
        .iter()
        .enumerate()
        .filter_map(|(index, hit)| {
            matches!(
                hit.action,
                Action::CancelRemoveGame
                    | Action::ConfirmRemoveGame
                    | Action::CancelRemoveSecondaryLocation
                    | Action::ConfirmRemoveSecondaryLocation
            )
            .then_some(index)
        })
        .collect();
    let current_modal = modal_indices
        .iter()
        .position(|index| Some(*index) == current);
    let next = next_focus_index(current_modal, modal_indices.len(), backwards)?;
    modal_indices.get(next).copied()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    Success,
    Error,
    Info,
}

struct Toast {
    kind: ToastKind,
    text: String,
    born: Instant,
}

impl Toast {
    fn life(&self) -> f32 {
        if self.kind == ToastKind::Error {
            7.0
        } else {
            4.2
        }
    }
}

/// A hover highlight that is fading in or out.
struct Fade {
    action: Action,
    rect: Rect,
    radius: u32,
    fixed: bool,
    hover: Hover,
    level: f32,
}

fn fill_rr(fb: &mut Framebuffer, r: Rect, radius: u32, c: Color) {
    fb_fill_rrect(
        fb,
        r.x as i32,
        r.y as i32,
        r.width as i32,
        r.height as i32,
        radius as i32,
        c,
    );
}

fn stroke_rr(fb: &mut Framebuffer, r: Rect, radius: u32, c: Color) {
    fb_stroke_rrect(
        fb,
        r.x as i32,
        r.y as i32,
        r.width as i32,
        r.height as i32,
        radius as i32,
        c,
    );
}

fn same_rect(a: Rect, b: Rect) -> bool {
    a.x == b.x && a.y == b.y && a.width == b.width && a.height == b.height
}

fn inset(r: Rect, d: u32) -> Rect {
    if r.width > d * 2 + 1 && r.height > d * 2 + 1 {
        Rect::new(r.x + d, r.y + d, r.width - d * 2, r.height - d * 2)
    } else {
        r
    }
}

/// Reads a small local settings file without trusting its on-disk size.
fn read_bounded_text_file(path: &std::path::Path, max_bytes: u64) -> Option<String> {
    use std::io::Read as _;

    let mut contents = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(max_bytes.saturating_add(1))
        .read_to_string(&mut contents)
        .ok()?;
    (contents.len() as u64 <= max_bytes).then_some(contents)
}

const MAX_DESKTOP_PREFERENCES_BYTES: u64 = 4 * 1024;
const MAX_INSTALL_CHOICE_BYTES: u64 = 32 * 1024;

/// Restores a sibling backup left by an interrupted Windows replacement.
fn restore_backup_if_missing(path: &std::path::Path) {
    let backup = path.with_extension("bak");
    if !path.exists() && backup.exists() {
        let _ = std::fs::rename(backup, path);
    }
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

/// Rejects symlinks in every existing ancestor, not only the final parent.
/// This must run both before and after create_dir_all: otherwise a symlink in an
/// earlier component can redirect directory creation outside the intended tree.
fn reject_symlink_ancestors(path: &std::path::Path) -> std::io::Result<()> {
    for ancestor in path
        .ancestors()
        .filter(|ancestor| !ancestor.as_os_str().is_empty())
    {
        match std::fs::symlink_metadata(ancestor) {
            Ok(metadata) if is_link_or_reparse_point(&metadata) || !metadata.is_dir() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "app.settings_directory_ancestry_must_contain_only",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Writes a small text setting through a synced sibling file.
///
/// Unix can atomically replace an existing file with rename. Windows cannot,
/// so the fallback keeps a recoverable backup until the new file is installed.
fn write_atomic_text_file(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write as _;

    // Settings are only written as direct children of the application's media
    // directory. Reject caller-supplied traversal before creating or touching
    // anything, and never accept a path-like filename.
    if !path.is_absolute()
        || path
            .components()
            .any(|component| component == std::path::Component::ParentDir)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "app.settings_path_must_be_absolute_and",
        ));
    }

    let file_name = path
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .filter(|name| {
            !name.is_empty()
                && *name != "."
                && *name != ".."
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "app.settings_filename_must_be_a_single",
            )
        })?
        .to_owned();

    let requested_parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "app.settings_path_has_no_parent_directory",
            )
        })?;
    // Validate every existing ancestor before creating anything. Checking only
    // requested_parent after create_dir_all is insufficient: an earlier
    // component could be a symlink and cause creation outside this tree.
    reject_symlink_ancestors(requested_parent)?;
    std::fs::create_dir_all(requested_parent)?;
    reject_symlink_ancestors(requested_parent)?;

    // Canonicalize only after the complete ancestry has been checked.
    let parent = std::fs::canonicalize(requested_parent)?;
    let parent_metadata = std::fs::symlink_metadata(&parent)?;
    if parent_metadata.file_type().is_symlink() || !parent_metadata.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "app.canonical_settings_parent_must_be_a",
        ));
    }
    let path = parent.join(file_name);

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = path.with_extension(format!("{}-{nonce}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    if let Err(error) = file
        .write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    drop(file);

    if let Err(first_error) = std::fs::rename(&temporary, &path) {
        if !path.exists() {
            let _ = std::fs::remove_file(&temporary);
            return Err(first_error);
        }

        let backup = path.with_extension("bak");
        if backup.exists() {
            if let Err(error) = std::fs::remove_file(&backup) {
                let _ = std::fs::remove_file(&temporary);
                return Err(error);
            }
        }
        if let Err(error) = std::fs::rename(&path, &backup) {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
        if let Err(replace_error) = std::fs::rename(&temporary, &path) {
            let restore_result = std::fs::rename(&backup, &path);
            let _ = std::fs::remove_file(&temporary);
            return match restore_result {
                Ok(()) => Err(replace_error),
                Err(restore_error) => Err(std::io::Error::new(
                    restore_error.kind(),
                    crate::locale::tf(
                        "app.settings_replacement_failed_previous_settings_remain",
                        &[
                            ("replace_error", &(replace_error).to_string()),
                            ("n1", &(backup.display()).to_string()),
                            ("restore_error", &(restore_error).to_string()),
                        ],
                    ),
                )),
            };
        }
        // The new file is already installed. A stale backup is recoverable and
        // must not turn a successful save into a reported failure.
        let _ = std::fs::remove_file(&backup);
    }

    #[cfg(unix)]
    std::fs::File::open(&parent)?.sync_all()?;
    Ok(())
}

/// Loads the user's persisted desktop preferences. Unknown or malformed values
/// safely fall back to the default sort order.
fn load_library_preferences(path: &std::path::Path) -> (usize, usize) {
    restore_backup_if_missing(path);
    let Some(contents) = read_bounded_text_file(path, MAX_DESKTOP_PREFERENCES_BYTES) else {
        return (0, 0);
    };
    let mut schema = None;
    let mut sort = None;
    let mut status_filter = None;
    for line in contents.lines() {
        if let Some(value) = line.strip_prefix("schema=") {
            schema = value.parse::<u32>().ok();
        } else if let Some(value) = line.strip_prefix("library_sort=") {
            sort = value.parse::<usize>().ok();
        } else if let Some(value) = line.strip_prefix("library_status_filter=") {
            status_filter = value.parse::<usize>().ok();
        }
    }
    match schema {
        Some(1) => (sort.filter(|value| *value < 2).unwrap_or(0), 0),
        Some(2) => (
            sort.filter(|value| *value < 2).unwrap_or(0),
            status_filter.filter(|value| *value <= 4).unwrap_or(0),
        ),
        _ => (0, 0),
    }
}

/// Saves preferences through a synced sibling file before replacing the old one.
fn save_library_preferences(
    path: &std::path::Path,
    sort: usize,
    status_filter: usize,
) -> std::io::Result<()> {
    let contents = format!(
        "schema=2\nlibrary_sort={}\nlibrary_status_filter={}\n",
        sort.min(1),
        status_filter.min(4),
    );
    write_atomic_text_file(path, &contents)
}

/// Returns distinct installation paths, keeping the primary location first.
fn known_install_locations(game: &IpcGameEntry) -> Vec<String> {
    let mut locations = vec![game.install_path.clone()];
    for path in &game.install_locations {
        if !locations
            .iter()
            .any(|known| status::same_install_path(known, path))
        {
            locations.push(path.clone());
        }
    }
    locations
}

/// Returns the per-game preference file using a filesystem-safe hexadecimal ID.
fn install_choice_file(root: &std::path::Path, game_id: &str) -> std::path::PathBuf {
    let encoded = game_id
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    root.join(format!("launch-install-{encoded}.choice"))
}

/// Chooses a still-registered installation after a primary-location change.
fn selected_install_after_primary_update(
    game: &IpcGameEntry,
    preferred_path: Option<&str>,
    previous_path: Option<&str>,
) -> String {
    let locations = known_install_locations(game);
    [preferred_path, previous_path]
        .into_iter()
        .flatten()
        .find(|candidate| {
            locations
                .iter()
                .any(|known| status::same_install_path(known, candidate))
        })
        .map(str::to_owned)
        .unwrap_or_else(|| game.install_path.clone())
}

fn load_install_choice(root: &std::path::Path, game: &IpcGameEntry) -> String {
    let choice_file = install_choice_file(root, &game.id);
    restore_backup_if_missing(&choice_file);
    let Some(path) = read_bounded_text_file(&choice_file, MAX_INSTALL_CHOICE_BYTES) else {
        return game.install_path.clone();
    };
    let locations = known_install_locations(game);
    locations
        .into_iter()
        .find(|candidate| status::same_install_path(candidate, &path))
        .unwrap_or_else(|| game.install_path.clone())
}

fn save_install_choice(
    root: &std::path::Path,
    game_id: &str,
    install_path: &str,
) -> std::io::Result<()> {
    if install_path.is_empty() || install_path.len() as u64 > MAX_INSTALL_CHOICE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "app.selected_installation_path_is_empty_or",
        ));
    }
    write_atomic_text_file(&install_choice_file(root, game_id), install_path)
}

/// Applies the same identity-first duplicate rules as the CLI import path.
fn detected_game_matches_library_entry(
    saved: &IpcGameEntry,
    detected: &amethys_discovery::DetectedGame,
) -> bool {
    if !saved.platform.eq_ignore_ascii_case(detected.platform) {
        return false;
    }

    match (&saved.platform_id, &detected.platform_id) {
        (Some(saved_id), Some(detected_id)) => saved_id == detected_id,
        _ => {
            let detected_path = normalized_install_path(&detected.install_path);
            normalized_install_path(std::path::Path::new(&saved.install_path)) == detected_path
                || saved.install_locations.iter().any(|location| {
                    normalized_install_path(std::path::Path::new(location)) == detected_path
                })
        }
    }
}

/// Removes discoveries already represented by a platform identity or known install path.
/// Newly accepted results are added to the temporary comparison set so duplicates within
/// one scan cannot produce multiple import cards either.
fn deduplicate_detected_games(
    saved_games: &[IpcGameEntry],
    detected_games: Vec<amethys_discovery::DetectedGame>,
) -> Vec<amethys_discovery::DetectedGame> {
    let mut known_games = saved_games.to_vec();
    let mut unique = Vec::with_capacity(detected_games.len());

    for detected in detected_games {
        if known_games
            .iter()
            .any(|saved| detected_game_matches_library_entry(saved, &detected))
        {
            continue;
        }

        known_games.push(IpcGameEntry {
            id: format!("scan-preview-{}", known_games.len()),
            name: detected.name.clone(),
            platform: detected.platform.to_owned(),
            platform_id: detected.platform_id.clone(),
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: detected.install_path.to_string_lossy().into_owned(),
            install_locations: Vec::new(),
            executable: None,
        });
        unique.push(detected);
    }

    unique
}

/// Produces a stable path key for comparing discovered and registered installs.
fn normalized_install_path(path: &std::path::Path) -> String {
    let normalized = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let value = normalized.to_string_lossy().into_owned();

    // Windows paths are case-insensitive and accept both separator styles.
    // Unix paths are case-sensitive, and a backslash is a valid filename
    // character: normalizing either on Unix can merge distinct installations.
    #[cfg(windows)]
    {
        value
            .replace(char::from(92), "/")
            .trim_end_matches('/')
            .to_lowercase()
    }
    #[cfg(not(windows))]
    {
        value
    }
}

fn validate_external_url(url: &str) -> Result<&str, String> {
    let url = url.trim();
    let parsed =
        url::Url::parse(url).map_err(|_| "app.url_https_invalide_ou_non_autorisee".to_owned())?;
    let Some(host) = parsed.host_str() else {
        return Err("app.url_https_invalide_ou_non_autorisee".to_owned());
    };
    let normalized_host = host.trim_end_matches('.').to_ascii_lowercase();
    let is_ip_literal = normalized_host.parse::<std::net::IpAddr>().is_ok();
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || is_ip_literal
        || normalized_host == "localhost"
        || normalized_host.ends_with(".localhost")
        || normalized_host.ends_with(".local")
        || !normalized_host.contains('.')
        || url.chars().any(|character| {
            character.is_control() || character.is_whitespace() || character == '\\'
        })
    {
        return Err("app.url_https_invalide_ou_non_autorisee".to_owned());
    }
    Ok(url)
}

/// Opens a registered installation directory in the operating system's file manager.
fn open_install_folder(path: &std::path::Path) -> Result<(), String> {
    if !path.is_absolute() || !path.is_dir() {
        return Err("app.le_dossier_d_installation_n_est".to_owned());
    }
    #[cfg(windows)]
    let mut command = std::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    command.arg(path);
    command.spawn().map(|_| ()).map_err(|error| {
        crate::locale::tf(
            "app.impossible_d_ouvrir_le_gestionnaire_de",
            &[("error", &(error).to_string())],
        )
    })
}

/// Opens a catalogue-provided store URL only when it is a plain HTTP(S) URL.
fn open_external_url(url: &str) -> Result<(), String> {
    let url = validate_external_url(url)?;
    #[cfg(windows)]
    let mut command = {
        let mut command = std::process::Command::new("rundll32.exe");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

pub struct App {
    fonts: &'static Fonts,
    covers: &'static mut CoverStore,
    media_store: Option<&'static amethys_media::MediaStore>,
    pub page: Page,
    pub st: State,
    library_sort: usize,
    library_status_filter: usize,
    library_limit: usize,
    desktop_settings: DesktopSettings,
    settings_category: usize,
    update_receiver: Option<std::sync::mpsc::Receiver<UpdateTaskResult>>,
    account_receiver: Option<std::sync::mpsc::Receiver<AccountTaskResult>>,
    account_stage: pages::AccountStage,
    /// Page to return to when the full-window account screen is closed.
    account_return_page: Page,
    account_gaming: Option<crate::account_client::ProfileGaming>,
    viewed_handle: String,
    viewed_profile: pages::account_ui::OtherProfile,
    account_recovery_codes: Option<crate::account_client::RecoveryCodes>,
    /// Set once the TOTP onboarding is confirmed, so the first sign-in shows the recovery codes.
    account_first_login: bool,
    account_email: String,
    account_password: Zeroizing<String>,
    account_password_visible: bool,
    account_register_password_confirm: Zeroizing<String>,
    account_register_display_name: String,
    account_register_first_name: String,
    account_register_last_name: String,
    account_register_age_band: String,
    account_register_handle: String,
    account_register_handle_touched: bool,
    account_register_handle_available: Option<bool>,
    account_register_handle_suggestions: Vec<String>,
    account_register_step: u8,
    account_proof: Zeroizing<String>,
    account_code: Zeroizing<String>,
    account_input: Option<pages::AccountField>,
    account_onboarding: Option<crate::account_client::OnboardingToken>,
    account_totp: Option<crate::account_client::TotpEnrollment>,
    account_clipboard_request: Option<Zeroizing<String>>,
    account_challenge: Option<crate::account_client::LoginChallenge>,
    account_tokens: Option<crate::account_client::SessionTokens>,
    account_remember_me: bool,
    account_refresh_request_id: Uuid,
    account_persistence_warning: Option<String>,
    account_sessions: Vec<crate::account_client::SessionSummary>,
    account_refresh_due_unix: Option<i64>,
    last_game_session_sync: Instant,
    /// Exponential retry delay for failed game-session uploads, capped at 15 minutes.
    game_session_sync_retry_delay: std::time::Duration,
    account_mfa_fresh_until_unix: i64,
    /// The reset e-mail was requested from the signed-in settings page.
    account_reset_from_settings: bool,
    settings_nav_dy: i32,
    account_factors: Vec<(String, String)>,
    account_passkeys: Vec<crate::account_client::PasskeyFactor>,
    account_social_profile: Option<crate::account_client::SocialProfile>,
    account_avatar_texture: Option<ghostengine::Texture>,
    account_banner_texture: Option<ghostengine::Texture>,
    account_social_handle: String,
    account_social_bio: String,
    account_friend_handle: String,
    account_friends: Vec<crate::account_client::FriendSummary>,
    account_friend_requests: Vec<crate::account_client::FriendRequestSummary>,
    account_family_members: Vec<crate::account_client::FamilyMember>,
    account_profile_visibility: String,
    account_activity_visibility: String,
    account_show_presence: bool,
    account_show_game_activity: bool,
    account_selected_factor: usize,
    account_status: Option<String>,
    account_error: Option<String>,
    account_loading: bool,
    update_status: String,
    update_busy: bool,
    update_manifest: Option<crate::update_service::UpdateManifest>,
    update_download: Option<std::path::PathBuf>,
    update_version: Option<String>,
    update_downloaded: bool,
    accent_hex_draft: String,
    accent_hex_focused: bool,
    /// Independent dropdown state for language and currency.
    language_menu_open: bool,
    currency_menu_open: bool,
    accent_picker_drag: Option<Action>,
    quit_requested: bool,
    force_stop_agent_on_close: bool,
    keyboard_focus: Option<usize>,
    pub games: Vec<IpcGameEntry>,
    /// Launch readiness per game, computed once per library load.
    pub statuses: Vec<GameStatus>,
    pub detected_games: Vec<amethys_discovery::DetectedGame>,
    scan_receiver: Option<std::sync::mpsc::Receiver<ScanMessage>>,
    scan_cancel: Option<Arc<AtomicBool>>,
    scan_progress: Option<amethys_discovery::DiscoveryProgress>,
    scan_in_progress: bool,
    scan_found: Option<usize>,
    library_loading: bool,
    library_refreshing: bool,
    library_silent_refresh: bool,
    /// Last automatic library refresh while Core may be discovering executables.
    last_auto_library_refresh: Instant,
    library_receiver: Option<std::sync::mpsc::Receiver<Result<Vec<IpcGameEntry>, String>>>,
    /// Background Core startup task; shutdown joins it when stopping Core and detaches it when preserving Core.
    library_task: Option<std::thread::JoinHandle<()>>,
    mutation_receiver: Option<std::sync::mpsc::Receiver<CoreMutationResult>>,
    mutation_in_progress: bool,
    pub core_error: Option<String>,
    toast: Option<Toast>,
    pub selected_game: Option<usize>,
    selected_install_locations: HashMap<String, String>,
    pending_remove: Option<usize>,
    account_menu_open: bool,
    friends_panel_open: bool,
    friends_add_open: bool,
    login_prompt_open: bool,
    login_prompt_dont_ask: bool,
    login_prompt_snooze_index: usize,
    pending_remove_location: Option<(String, String, String)>,
    search_query: String,
    search_focused: bool,
    store_query: String,
    store_search_focused: bool,
    /// 0 means all genres; the remaining values index STORE_GENRE_FILTERS.
    store_genre_filter: usize,
    store_sort_by_name: bool,
    /// True when an empty personalized feed has fallen back to general discovery.
    store_recommendations_fallback: bool,
    store_results: Vec<IpcCatalogSearchEntry>,
    /// Number of catalogue entries requested for the current Store view.
    store_result_limit: usize,
    store_detail: Option<IpcCatalogGameDetail>,
    store_loading: bool,
    store_catalog_version: Option<String>,
    store_game_count: Option<u64>,
    /// True when the Store is currently displaying its last verified local cache.
    store_offline: bool,
    store_error: Option<String>,
    store_receiver: Option<std::sync::mpsc::Receiver<StoreTaskResult>>,
    /// A library change landed while a store request was using the previous profile.
    store_refresh_pending: bool,
    /// A catalogue synchronization requested while another Store task was running.
    store_sync_pending: bool,
    executable_draft: String,
    editing_executable: bool,
    executable_focused: bool,
    win_w: i32,
    win_h: i32,
    lay: Layout,
    /// Whole page pre-rendered in physical pixels (sidebar occupies the first `win_h` rows).
    content: Framebuffer,
    page_h: i32,
    hits: Vec<Hit>,
    pub scroll: ScrollViewport,
    scroll_pos: f32,
    scroll_target: f32,
    inter: UiInteraction,
    fades: Vec<Fade>,
    page_fade: Option<Instant>,
    esc_was_down: bool,
    pub stats_open: bool,
    frame_ms: VecDeque<f64>,
    work_ms: f64,
    page_ms: f64,
    last_frame: Option<Instant>,
    bench: Option<Bench>,
}

fn partition_bulk_import_results(
    results: Vec<(
        amethys_discovery::DetectedGame,
        Result<IpcGameEntry, String>,
    )>,
) -> (
    Vec<amethys_discovery::DetectedGame>,
    Vec<(amethys_discovery::DetectedGame, String)>,
) {
    let mut imported = Vec::new();
    let mut failed = Vec::new();
    for (detected, result) in results {
        match result {
            Ok(_) => imported.push(detected),
            Err(error) => failed.push((detected, error)),
        }
    }
    (imported, failed)
}

/// Keeps one piece of bulk-import feedback compact and safe for a desktop toast.
fn trim_framebuffer_height(framebuffer: Framebuffer, height: u32) -> Framebuffer {
    let width = framebuffer.width();
    let height = height.clamp(1, framebuffer.height());
    if height == framebuffer.height() {
        return framebuffer;
    }

    let mut trimmed = Framebuffer::new(width, height, gfx::BG)
        .expect("trimmed page framebuffer dimensions are already validated");
    let pixel_count = width as usize * height as usize;
    trimmed.pixels_mut()[..pixel_count].copy_from_slice(&framebuffer.pixels()[..pixel_count]);
    trimmed
}

fn logical_height_to_physical(logical_height: i32, scale: f32) -> u32 {
    if !scale.is_finite() || scale <= 0.0 {
        return logical_height.max(1) as u32;
    }
    ((logical_height.max(1) as f32 * scale).ceil() as u32).max(1)
}

fn bounded_toast_detail(value: &str, max_chars: usize) -> String {
    let compact = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut characters = compact.chars();
    let mut bounded = characters.by_ref().take(max_chars).collect::<String>();
    if characters.next().is_some() && max_chars > 0 {
        // Keep the ellipsis inside the advertised character budget.
        bounded.pop();
        bounded.push('…');
    }
    bounded
}

/// Keeps bulk-import feedback useful when several installations fail at once.
/// Both the number of failures and every individual detail are bounded.
fn bulk_import_failure_summary(failed: &[(amethys_discovery::DetectedGame, String)]) -> String {
    let mut details = failed
        .iter()
        .take(3)
        .map(|(detected, error)| {
            format!(
                "{} : {}",
                bounded_toast_detail(&detected.name, 48),
                bounded_toast_detail(error, 160),
            )
        })
        .collect::<Vec<_>>();
    if failed.len() > details.len() {
        details.push(crate::locale::tf(
            "app.autre_s",
            &[("n1", &(failed.len() - details.len()).to_string())],
        ));
    }
    details.join(" · ")
}

/// Keeps the Store's offline indicator aligned with the result actually shown.
fn store_offline_after_result(current: bool, result: &StoreTaskResult) -> bool {
    match result {
        StoreTaskResult::Synchronized(Ok(_)) => false,
        StoreTaskResult::SynchronizedFallback { result: Ok(_), .. } => true,
        // The network synchronization failed even when the offline cache
        // is also unavailable. Keep the connection state truthful so the UI
        // does not imply that the catalogue is online merely because it has
        // no cards to display.
        StoreTaskResult::SynchronizedFallback { .. } => true,
        _ => current,
    }
}

fn take_pending_store_sync(requested: bool, pending: &mut bool) -> bool {
    let synchronize = requested || *pending;
    *pending = false;
    synchronize
}

/// Resolves the Store genre selector: zero means "all genres".
fn store_genre_filter_value(filter: usize) -> Option<&'static str> {
    filter
        .checked_sub(1)
        .and_then(|index| pages::STORE_GENRE_FILTERS.get(index).copied())
}

impl App {
    pub fn new(
        fonts: &'static Fonts,
        covers: &'static mut CoverStore,
        media_store: Option<&'static amethys_media::MediaStore>,
        library: Result<Vec<IpcGameEntry>, String>,
    ) -> Self {
        Self::with_size(fonts, covers, media_store, library, WIN_W, WIN_H)
    }

    pub fn with_size(
        fonts: &'static Fonts,
        covers: &'static mut CoverStore,
        media_store: Option<&'static amethys_media::MediaStore>,
        library: Result<Vec<IpcGameEntry>, String>,
        width: u32,
        height: u32,
    ) -> Self {
        let (win_w, win_h) = (width.max(MIN_W) as i32, height.max(MIN_H) as i32);
        let lay = Layout::new(win_w, win_h);
        let (games, core_error) = match library {
            Ok(games) => (games, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let (library_sort, library_status_filter) = media_store
            .map(|store| load_library_preferences(&store.root().join(DESKTOP_PREFERENCES_FILE)))
            .unwrap_or((0, 0));
        let desktop_settings = media_store
            .map(|store| load_desktop_settings(&store.root().join(DESKTOP_SETTINGS_FILE)))
            .unwrap_or_default();
        let selected_install_locations = games
            .iter()
            .map(|game| {
                let selected = media_store
                    .map(|store| load_install_choice(store.root(), game))
                    .unwrap_or_else(|| game.install_path.clone());
                (game.id.clone(), selected)
            })
            .collect::<HashMap<_, _>>();
        // Filesystem-backed launch checks are cached with the library state,
        // not repeated every time the page is repainted.
        let statuses = games
            .iter()
            .map(|game| {
                let selected = selected_install_locations
                    .get(&game.id)
                    .map(String::as_str)
                    .unwrap_or(&game.install_path);
                status::status_for_installation(game, selected)
            })
            .collect();
        let mut app = Self {
            fonts,
            covers,
            media_store,
            page: if desktop_settings.startup_page == 1 {
                Page::Store
            } else {
                Page::Library
            },
            st: State::default(),
            library_sort,
            library_status_filter,
            library_limit: PAGE_SIZE,
            accent_hex_draft: format!("{:06X}", desktop_settings.accent_color),
            desktop_settings,
            settings_category: 0,
            update_receiver: None,
            account_receiver: None,
            account_stage: pages::AccountStage::Login,
            account_return_page: Page::Library,
            account_gaming: None,
            viewed_handle: String::new(),
            viewed_profile: pages::account_ui::OtherProfile::Loading,
            account_recovery_codes: None,
            account_first_login: false,
            account_email: String::new(),
            account_password: Zeroizing::default(),
            account_password_visible: false,
            account_register_password_confirm: Zeroizing::default(),
            account_register_display_name: String::new(),
            account_register_first_name: String::new(),
            account_register_last_name: String::new(),
            account_register_age_band: "18_plus".to_owned(),
            account_register_handle: String::new(),
            account_register_handle_touched: false,
            account_register_handle_available: None,
            account_register_handle_suggestions: Vec::new(),
            account_register_step: 0,
            account_proof: Zeroizing::default(),
            account_code: Zeroizing::default(),
            account_input: None,
            account_onboarding: None,
            account_totp: None,
            account_clipboard_request: None,
            account_challenge: None,
            account_tokens: None,
            account_remember_me: false,
            account_refresh_request_id: Uuid::new_v4(),
            account_persistence_warning: None,
            account_sessions: Vec::new(),
            account_refresh_due_unix: None,
            last_game_session_sync: Instant::now() - std::time::Duration::from_secs(60),
            game_session_sync_retry_delay: std::time::Duration::from_secs(60),
            account_mfa_fresh_until_unix: 0,
            account_reset_from_settings: false,
            settings_nav_dy: 0,
            account_factors: Vec::new(),
            account_passkeys: Vec::new(),
            account_social_profile: None,
            account_avatar_texture: None,
            account_banner_texture: None,
            account_social_handle: String::new(),
            account_social_bio: String::new(),
            account_friend_handle: String::new(),
            account_friends: Vec::new(),
            account_friend_requests: Vec::new(),
            account_family_members: Vec::new(),
            account_profile_visibility: "public".to_owned(),
            account_activity_visibility: "friends".to_owned(),
            account_show_presence: true,
            account_show_game_activity: true,
            account_selected_factor: 0,
            account_status: None,
            account_error: None,
            account_loading: false,
            update_status: "app.recherche_automatique_des_mises_a_jour".to_owned(),
            update_busy: false,
            update_manifest: None,
            update_download: None,
            update_version: None,
            update_downloaded: false,
            accent_hex_focused: false,
            language_menu_open: false,
            currency_menu_open: false,
            accent_picker_drag: None,
            quit_requested: false,
            force_stop_agent_on_close: false,
            keyboard_focus: None,
            games,
            statuses,
            detected_games: Vec::new(),
            scan_receiver: None,
            scan_cancel: None,
            scan_progress: None,
            scan_in_progress: false,
            scan_found: None,
            library_loading: false,
            library_refreshing: false,
            library_silent_refresh: false,
            last_auto_library_refresh: Instant::now(),
            library_receiver: None,
            library_task: None,
            mutation_receiver: None,
            mutation_in_progress: false,
            core_error,
            toast: None,
            selected_game: None,
            selected_install_locations,
            pending_remove: None,
            account_menu_open: false,
            friends_panel_open: false,
            friends_add_open: false,
            login_prompt_open: false,
            login_prompt_dont_ask: true,
            login_prompt_snooze_index: 0,
            pending_remove_location: None,
            search_query: String::new(),
            search_focused: false,
            store_query: String::new(),
            store_search_focused: false,
            store_genre_filter: 0,
            store_sort_by_name: false,
            store_recommendations_fallback: false,
            store_results: Vec::new(),
            store_result_limit: PAGE_SIZE,
            store_detail: None,
            store_loading: false,
            store_catalog_version: None,
            store_game_count: None,
            store_offline: false,
            store_error: None,
            store_receiver: None,
            store_refresh_pending: false,
            store_sync_pending: false,
            executable_draft: String::new(),
            editing_executable: false,
            executable_focused: false,
            win_w,
            win_h,
            lay,
            content: Framebuffer::new(win_w as u32, win_h as u32, gfx::BG).expect("framebuffer"),
            page_h: win_h,
            hits: Vec::new(),
            scroll: ScrollViewport::new(
                Rect::new(
                    (lay.side_w as f32 * lay.scale).round() as u32,
                    0,
                    (win_w - (lay.side_w as f32 * lay.scale).round() as i32).max(1) as u32,
                    win_h as u32,
                ),
                LayoutDirection::Vertical,
                win_h as u32,
            ),
            scroll_pos: 0.0,
            scroll_target: 0.0,
            inter: UiInteraction::new(),
            fades: Vec::new(),
            page_fade: Some(Instant::now()),
            esc_was_down: false,
            stats_open: false,
            frame_ms: VecDeque::new(),
            work_ms: 0.0,
            page_ms: 0.0,
            last_frame: None,
            bench: None,
        };
        app.render(true);
        app.start_account_task(AccountTask::RestoreSession);
        if app.page == Page::Store {
            app.start_store_task(false);
        }
        app
    }

    // ------------------------------------------------------------ state helpers
    pub fn start_update_check(&mut self) {
        if self.update_busy {
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(UpdateTaskResult::Checked(
                crate::update_service::check_for_update(),
            ));
        });
        self.update_receiver = Some(receiver);
        self.update_busy = true;
        self.update_status = "app.recherche_des_versions_officielles".to_owned();
        self.update_manifest = None;
        self.update_version = None;
        self.update_downloaded = false;
        self.update_download = None;
    }

    fn start_update_download(&mut self) {
        if self.update_busy {
            return;
        }
        let Some(manifest) = self.update_manifest.clone() else {
            self.update_status = "app.aucune_mise_a_jour_disponible_a".to_owned();
            self.render(false);
            return;
        };
        let version = manifest.version.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = crate::update_service::download_update(&manifest, |received, total| {
                let _ = sender.send(UpdateTaskResult::Progress(received, total));
            });
            let _ = sender.send(UpdateTaskResult::Downloaded(result));
        });
        self.update_receiver = Some(receiver);
        self.update_busy = true;
        self.update_status = crate::locale::tf(
            "app.preparation_du_telechargement_de",
            &[("version", &(version).to_string())],
        );
        self.update_downloaded = false;
        self.update_download = None;
    }

    fn account_mfa_fresh(&self) -> bool {
        unix_now() < self.account_mfa_fresh_until_unix
    }

    /// Opens the full-window account screen, optionally on a given sign-in stage.
    fn open_account_window(&mut self, stage: Option<pages::AccountStage>) {
        if self.account_tokens.is_none() {
            if let Some(stage) = stage {
                self.account_stage = stage;
            }
        }
        if self.page != Page::Account {
            self.account_return_page = self.page;
        }
        self.apply(Action::Go(Page::Account));
    }

    /// Opens another account's profile; works signed out for public profiles.
    fn open_other_profile(&mut self, handle: String) {
        self.viewed_handle = handle.clone();
        self.viewed_profile = pages::account_ui::OtherProfile::Loading;
        self.account_menu_open = false;
        self.page = Page::ProfileOther;
        self.keyboard_focus = None;
        let access_token = self
            .account_tokens
            .as_ref()
            .map(|tokens| Zeroizing::new(tokens.access_token.clone()));
        self.start_account_task(AccountTask::LoadPublicProfile {
            access_token,
            handle,
        });
        self.start_page_fade();
        self.render(true);
    }

    fn start_account_task(&mut self, task: AccountTask) {
        // Keep account side effects strictly serialized. Replacing the receiver
        // would detach an in-flight worker while allowing it to rotate/delete
        // credentials after a newer operation had already started.
        if self.account_receiver.is_some() {
            self.account_error = Some("app.une_operation_de_compte_est_deja".to_owned());
            self.render(false);
            return;
        }

        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use crate::account_client::AccountClient;
            let result = match task {
                AccountTask::SyncGameSessions { access_token } => {
                    let result = (|| {
                        let client = AccountClient::from_env()?;
                        let pending = crate::core_client::list_pending_game_sessions(100).map_err(
                            |message| crate::account_client::AccountApiError {
                                status: None,
                                code: None,
                                message_key: None,
                                message,
                            },
                        )?;
                        let mut synchronized = 0usize;
                        for session in pending {
                            client.record_game_session(
                                access_token.as_str(),
                                session.session_id,
                                &session.external_game_id,
                                &session.game_title,
                                session.started_at_unix,
                                session.ended_at_unix,
                            )?;
                            crate::core_client::acknowledge_game_session(
                                session.session_id,
                                unix_now(),
                            )
                            .map_err(|message| {
                                crate::account_client::AccountApiError {
                                    status: None,
                                    code: None,
                                    message_key: None,
                                    message,
                                }
                            })?;
                            synchronized += 1;
                        }
                        Ok(synchronized)
                    })();
                    AccountTaskResult::GameSessionsSynced(result)
                }
                AccountTask::Register {
                    email,
                    password,
                    display_name,
                    handle,
                    first_name,
                    last_name,
                    age_band,
                } => AccountTaskResult::Registered(AccountClient::from_env().and_then(|client| {
                    client.register_with_personal_profile(
                        &email,
                        password.as_str(),
                        &display_name,
                        &handle,
                        &first_name,
                        &last_name,
                        &age_band,
                    )
                })),
                AccountTask::CheckHandle { handle } => AccountTaskResult::HandleChecked(
                    AccountClient::from_env().and_then(|client| client.check_handle(&handle)),
                ),
                AccountTask::Login { email, password } => {
                    AccountTaskResult::Login(AccountClient::from_env().and_then(|client| {
                        client.login(
                            &email,
                            password.as_str(),
                            Some(crate::account_client::device_label().as_str()),
                        )
                    }))
                }
                AccountTask::VerifyEmail { email, code } => AccountTaskResult::EmailVerified(
                    AccountClient::from_env().and_then(|client| client.verify_email(&email, &code)),
                ),
                AccountTask::ResendVerification { email } => AccountTaskResult::VerificationResent(
                    AccountClient::from_env().and_then(|client| client.resend_verification(&email)),
                ),
                AccountTask::BeginTotp {
                    onboarding_token,
                    email,
                } => AccountTaskResult::TotpBegun(AccountClient::from_env().and_then(|client| {
                    client.begin_initial_totp(&onboarding_token, "Amethys Desktop", &email)
                })),
                AccountTask::RecoverTotp { email, password } => {
                    AccountTaskResult::TotpBootstrapRenewed(
                        AccountClient::from_env()
                            .and_then(|client| client.renew_initial_mfa(&email, password.as_str())),
                    )
                }
                AccountTask::ConfirmTotp {
                    onboarding_token,
                    credential_id,
                    code,
                } => {
                    AccountTaskResult::TotpConfirmed(AccountClient::from_env().and_then(|client| {
                        client.confirm_initial_totp(&onboarding_token, &credential_id, &code)
                    }))
                }
                AccountTask::VerifyLoginTotp {
                    challenge,
                    factor_id,
                    code,
                    email,
                    remember_me,
                } => {
                    let result = AccountClient::from_env()
                        .and_then(|client| {
                            client.verify_login_totp(
                                &challenge,
                                &factor_id,
                                &code,
                                Some(crate::account_client::device_label().as_str()),
                            )
                        })
                        .map(|tokens| {
                            let persistence_error = if remember_me {
                                crate::account_store::replace_session(
                                    &email,
                                    &tokens.refresh_token,
                                    tokens.refresh_request_id,
                                )
                                .err()
                            } else {
                                crate::account_store::delete().err()
                            };
                            (tokens, persistence_error)
                        });
                    AccountTaskResult::LoginVerified(result)
                }
                AccountTask::VerifyLoginRecovery {
                    challenge,
                    code,
                    email,
                    remember_me,
                } => {
                    let result = AccountClient::from_env()
                        .and_then(|client| {
                            client.verify_login_recovery(
                                &challenge,
                                code.trim(),
                                Some(crate::account_client::device_label().as_str()),
                            )
                        })
                        .map(|tokens| {
                            let persistence_error = if remember_me {
                                crate::account_store::replace_session(
                                    &email,
                                    &tokens.refresh_token,
                                    tokens.refresh_request_id,
                                )
                                .err()
                            } else {
                                crate::account_store::delete().err()
                            };
                            (tokens, persistence_error)
                        });
                    AccountTaskResult::LoginVerified(result)
                }
                // The WebAuthn assertion is collected by the RP-origin browser
                // bridge; the pre-auth bearer remains inside this desktop task.
                AccountTask::LoginPasskey {
                    challenge,
                    email,
                    remember_me,
                } => {
                    let result = AccountClient::from_env()
                        .and_then(|client| {
                            let ceremony = client.begin_passkey_login(&challenge)?;
                            let credential = crate::account_client::perform_browser_webauthn(
                                "get",
                                &ceremony.options,
                            )?;
                            client.finish_passkey_login(
                                &challenge,
                                &ceremony.challenge_id,
                                &credential,
                                Some(crate::account_client::device_label().as_str()),
                            )
                        })
                        .map(|tokens| {
                            let persistence_error = if remember_me {
                                crate::account_store::replace_session(
                                    &email,
                                    &tokens.refresh_token,
                                    tokens.refresh_request_id,
                                )
                                .err()
                            } else {
                                crate::account_store::delete().err()
                            };
                            (tokens, persistence_error)
                        });
                    AccountTaskResult::LoginVerified(result)
                }
                AccountTask::AddPasskey { access_token } => {
                    let result = AccountClient::from_env().and_then(|client| {
                        let ceremony = client.begin_passkey_enrollment(
                            &access_token,
                            &crate::account_client::device_label(),
                        )?;
                        let credential = crate::account_client::perform_browser_webauthn(
                            "create",
                            &ceremony.options,
                        )?;
                        client.finish_passkey_enrollment(
                            &access_token,
                            &ceremony.challenge_id,
                            &credential,
                        )
                    });
                    AccountTaskResult::PasskeyAdded(result)
                }
                // Initial activation uses the same browser ceremony without
                // creating a desktop session until the user signs in afterward.
                AccountTask::BeginInitialPasskey { onboarding_token } => {
                    let result = AccountClient::from_env().and_then(|client| {
                        let ceremony = client.begin_initial_passkey_enrollment(
                            onboarding_token.as_str(),
                            &crate::account_client::device_label(),
                        )?;
                        let credential = crate::account_client::perform_browser_webauthn(
                            "create",
                            &ceremony.options,
                        )?;
                        client.finish_initial_passkey_enrollment(
                            onboarding_token.as_str(),
                            &ceremony.challenge_id,
                            &credential,
                        )
                    });
                    AccountTaskResult::InitialPasskeyCompleted(result)
                }
                AccountTask::GenerateRecoveryCodes { access_token } => {
                    AccountTaskResult::RecoveryCodesGenerated(
                        AccountClient::from_env()
                            .and_then(|client| client.regenerate_recovery_codes(&access_token)),
                    )
                }
                AccountTask::RequestPasswordReset { email } => {
                    AccountTaskResult::PasswordResetRequested(
                        AccountClient::from_env()
                            .and_then(|client| client.request_password_reset(&email)),
                    )
                }
                AccountTask::ConfirmPasswordReset {
                    token,
                    new_password,
                } => AccountTaskResult::PasswordResetConfirmed(AccountClient::from_env().and_then(
                    |client| client.confirm_password_reset(token.as_str(), new_password.as_str()),
                )),
                AccountTask::Logout {
                    access_token,
                    clear_saved,
                } => {
                    let result =
                        AccountClient::from_env().and_then(|client| client.logout(&access_token));
                    let cleanup_error = if clear_saved
                        && (result.is_ok()
                            || result
                                .as_ref()
                                .err()
                                .is_some_and(|error| error.status == Some(401)))
                    {
                        crate::account_store::delete().err()
                    } else {
                        None
                    };
                    AccountTaskResult::LoggedOut(result, cleanup_error)
                }
                AccountTask::ClearRememberedSession => {
                    AccountTaskResult::RememberedSessionCleared(crate::account_store::delete())
                }
                AccountTask::Refresh {
                    refresh_token,
                    request_id,
                    email,
                    remember_me,
                } => match AccountClient::from_env() {
                    Err(error) => AccountTaskResult::Refreshed {
                        result: Err(error),
                        rotation_attempted: false,
                    },
                    Ok(client) => match client.refresh(&refresh_token, request_id) {
                        Ok(tokens) => {
                            let persistence_error = if remember_me {
                                crate::account_store::replace_after_refresh(
                                    &email,
                                    &tokens.refresh_token,
                                    tokens.refresh_request_id,
                                )
                                .err()
                            } else {
                                None
                            };
                            AccountTaskResult::Refreshed {
                                result: Ok((tokens, persistence_error)),
                                rotation_attempted: true,
                            }
                        }
                        Err(mut error) => {
                            if remember_me && error.status == Some(401) {
                                if let Err(cleanup_error) = crate::account_store::delete() {
                                    error.message.push_str("app.le_jeton_sauvegarde_n_a_pas");
                                    error.message.push_str(&cleanup_error);
                                }
                            }
                            AccountTaskResult::Refreshed {
                                result: Err(error),
                                rotation_attempted: true,
                            }
                        }
                    },
                },
                AccountTask::RestoreSession => {
                    let result = crate::account_store::load().and_then(|stored| {
                        let Some(stored) = stored else {
                            return Ok(None);
                        };
                        // Upgrade legacy vault entries (which had no retry ID) before
                        // sending a one-time refresh request. Never consume a token
                        // whose idempotency identity has not been persisted locally.
                        crate::account_store::replace_after_refresh(
                            &stored.email,
                            &stored.refresh_token,
                            stored.refresh_request_id,
                        )?;
                        let client = AccountClient::from_env().map_err(|error| error.message)?;
                        match client.refresh(&stored.refresh_token, stored.refresh_request_id) {
                            Ok(tokens) => {
                                let persistence_error =
                                    crate::account_store::replace_after_refresh(
                                        &stored.email,
                                        &tokens.refresh_token,
                                        tokens.refresh_request_id,
                                    )
                                    .err();
                                Ok(Some((tokens, stored.email, persistence_error)))
                            }
                            Err(error) if error.status == Some(401) => {
                                crate::account_store::delete()?;
                                Ok(None)
                            }
                            Err(error) => {
                                // Keep the old credential and request ID so a committed
                                // rotation can be recovered with the same idempotency key.
                                Err(error.message.clone())
                            }
                        }
                    });
                    AccountTaskResult::Restored(result)
                }
                AccountTask::LoadSessions { access_token } => AccountTaskResult::SessionsLoaded(
                    AccountClient::from_env().and_then(|client| client.sessions(&access_token)),
                ),
                AccountTask::LoadFactors { access_token } => AccountTaskResult::FactorsLoaded(
                    AccountClient::from_env().and_then(|client| client.factors(&access_token)),
                ),
                AccountTask::LoadPasskeys { access_token } => AccountTaskResult::PasskeysLoaded(
                    AccountClient::from_env()
                        .and_then(|client| client.passkey_factors(&access_token)),
                ),
                AccountTask::RevokePasskey {
                    access_token,
                    credential_id,
                } => AccountTaskResult::PasskeyRevoked(AccountClient::from_env().and_then(
                    |client| client.revoke_passkey_factor(&access_token, &credential_id),
                )),
                AccountTask::LoadSocialProfile { access_token } => {
                    AccountTaskResult::SocialProfileLoaded(AccountClient::from_env().and_then(
                        |client| {
                            let profile = client.social_profile(&access_token)?;
                            let avatar = profile
                                .avatar_asset_key
                                .as_ref()
                                .and_then(|_| {
                                    client
                                        .public_profile_asset(
                                            Some(&access_token),
                                            &profile.handle,
                                            crate::account_client::ProfileAssetKind::Avatar,
                                        )
                                        .ok()
                            })
                            .and_then(|bytes| ghostengine::decode_texture(&bytes).ok());
                            let banner = profile
                                .banner_asset_key
                                .as_ref()
                                .and_then(|_| {
                                    client
                                        .public_profile_asset(
                                            Some(&access_token),
                                            &profile.handle,
                                            crate::account_client::ProfileAssetKind::Banner,
                                        )
                                        .ok()
                                })
                                .and_then(|bytes| ghostengine::decode_texture(&bytes).ok());
                            Ok((profile, avatar, banner))
                        },
                    ))
                }
                AccountTask::SyncAccountLocale {
                    access_token,
                    locale,
                } => AccountTaskResult::SocialProfileSaved(AccountClient::from_env().and_then(
                    |client| {
                        let profile = client.social_profile(&access_token)?;
                        client.update_social_profile(
                            &access_token,
                            &crate::account_client::SocialProfileUpdate {
                                handle: &profile.handle,
                                bio: &profile.bio,
                                profile_visibility: &profile.profile_visibility,
                                activity_visibility: &profile.activity_visibility,
                                show_presence: profile.show_presence,
                                show_game_activity: profile.show_game_activity,
                                preferred_locale: Some(&locale),
                            },
                        )?;
                        let profile = client.social_profile(&access_token)?;
                        let avatar = profile
                            .avatar_asset_key
                            .as_ref()
                            .and_then(|_| {
                                client
                                    .public_profile_asset(
                                        Some(&access_token),
                                        &profile.handle,
                                        crate::account_client::ProfileAssetKind::Avatar,
                                    )
                                    .ok()
                                })
                            .and_then(|bytes| ghostengine::decode_texture(&bytes).ok());
                        let banner = profile
                            .banner_asset_key
                            .as_ref()
                            .and_then(|_| {
                                client
                                    .public_profile_asset(
                                        Some(&access_token),
                                        &profile.handle,
                                        crate::account_client::ProfileAssetKind::Banner,
                                    )
                                    .ok()
                                })
                            .and_then(|bytes| ghostengine::decode_texture(&bytes).ok());
                        Ok((profile, avatar, banner))
                    },
                )),
                AccountTask::SaveSocialProfile {
                    access_token,
                    handle,
                    bio,
                    profile_visibility,
                    activity_visibility,
                    show_presence,
                    show_game_activity,
                    preferred_locale,
                } => AccountTaskResult::SocialProfileSaved(AccountClient::from_env().and_then(
                    |client| {
                        client.update_social_profile(
                            &access_token,
                            &crate::account_client::SocialProfileUpdate {
                                handle: &handle,
                                bio: &bio,
                                profile_visibility: &profile_visibility,
                                activity_visibility: &activity_visibility,
                                show_presence,
                                show_game_activity,
                                preferred_locale: Some(&preferred_locale),
                            },
                        )?;
                        let profile = client.social_profile(&access_token)?;
                        let avatar = profile
                            .avatar_asset_key
                            .as_ref()
                            .and_then(|_| {
                                client
                                    .public_profile_asset(
                                        Some(&access_token),
                                        &profile.handle,
                                        crate::account_client::ProfileAssetKind::Avatar,
                                    )
                                    .ok()
                                })
                            .and_then(|bytes| ghostengine::decode_texture(&bytes).ok());
                        let banner = profile
                            .banner_asset_key
                            .as_ref()
                            .and_then(|_| {
                                client
                                    .public_profile_asset(
                                        Some(&access_token),
                                        &profile.handle,
                                        crate::account_client::ProfileAssetKind::Banner,
                                    )
                                    .ok()
                                })
                            .and_then(|bytes| ghostengine::decode_texture(&bytes).ok());
                        Ok((profile, avatar, banner))
                    },
                )),
                AccountTask::UploadProfileAsset {
                    access_token,
                    kind,
                    path,
                } => {
                    let result = match AccountClient::from_env() {
                        Err(error) => Err(error.message),
                        Ok(client) => (|| {
                            let extension = path
                                .extension()
                                .and_then(std::ffi::OsStr::to_str)
                                .map(str::to_ascii_lowercase);
                            let content_type = match extension.as_deref() {
                                Some("png") => "image/png",
                                Some("jpg" | "jpeg") => "image/jpeg",
                                _ => return Err("app.choisis_un_fichier_png_ou_jpeg".to_owned()),
                            };
                            let max_bytes = match kind {
                                crate::account_client::ProfileAssetKind::Avatar => 8 * 1024 * 1024,
                                crate::account_client::ProfileAssetKind::Banner => 16 * 1024 * 1024,
                            };
                            let file = std::fs::File::open(&path).map_err(|error| {
                                crate::locale::tf(
                                    "app.impossible_de_lire_limage",
                                    &[("error", &(error).to_string())],
                                )
                            })?;
                            let mut limited = std::io::Read::take(file, max_bytes as u64 + 1);
                            let mut bytes = Vec::new();
                            std::io::Read::read_to_end(&mut limited, &mut bytes).map_err(
                                |error| {
                                    crate::locale::tf(
                                        "app.impossible_de_lire_limage",
                                        &[("error", &(error).to_string())],
                                    )
                                },
                            )?;
                            if bytes.is_empty() || bytes.len() > max_bytes {
                                return Err("app.limage_est_vide_ou_depasse_la".to_owned());
                            }
                            client
                                .upload_profile_asset(&access_token, kind, content_type, &bytes)
                                .map_err(|error| error.message)?;
                            let profile = client
                                .social_profile(&access_token)
                                .map_err(|error| error.message)?;
                            let avatar = profile
                                .avatar_asset_key
                                .as_ref()
                                .and_then(|_| {
                                    client
                                        .public_profile_asset(
                                            Some(&access_token),
                                            &profile.handle,
                                            crate::account_client::ProfileAssetKind::Avatar,
                                        )
                                        .ok()
                                    })
                                .and_then(|bytes| ghostengine::decode_texture(&bytes).ok());
                            let banner = profile
                                .banner_asset_key
                                .as_ref()
                                .and_then(|_| {
                                    client
                                        .public_profile_asset(
                                            Some(&access_token),
                                            &profile.handle,
                                            crate::account_client::ProfileAssetKind::Banner,
                                        )
                                        .ok()
                                    })
                                .and_then(|bytes| ghostengine::decode_texture(&bytes).ok());
                            Ok((profile, avatar, banner))
                        })(),
                    };
                    AccountTaskResult::ProfileAssetChanged(result)
                }
                AccountTask::DeleteProfileAsset { access_token, kind } => {
                    let result = AccountClient::from_env()
                        .and_then(|client| {
                            client.delete_profile_asset(&access_token, kind)?;
                            let profile = client.social_profile(&access_token)?;
                            let avatar = profile
                                .avatar_asset_key
                                .as_ref()
                                .and_then(|_| {
                                    client
                                        .public_profile_asset(
                                            Some(&access_token),
                                            &profile.handle,
                                            crate::account_client::ProfileAssetKind::Avatar,
                                        )
                                        .ok()
                                    })
                                .and_then(|bytes| ghostengine::decode_texture(&bytes).ok());
                            let banner = profile
                                .banner_asset_key
                                .as_ref()
                                .and_then(|_| {
                                    client
                                        .public_profile_asset(
                                            Some(&access_token),
                                            &profile.handle,
                                            crate::account_client::ProfileAssetKind::Banner,
                                        )
                                        .ok()
                                    })
                                .and_then(|bytes| ghostengine::decode_texture(&bytes).ok());
                            Ok((profile, avatar, banner))
                        })
                        .map_err(|error| error.message);
                    AccountTaskResult::ProfileAssetChanged(result)
                }
                AccountTask::LoadGaming {
                    access_token,
                    handle,
                } => {
                    AccountTaskResult::GamingLoaded(AccountClient::from_env().and_then(|client| {
                        client.public_profile_gaming(Some(access_token.as_str()), &handle)
                    }))
                }
                AccountTask::LoadPublicProfile {
                    access_token,
                    handle,
                } => {
                    let token = access_token.as_ref().map(|t| t.as_str());
                    let client = AccountClient::from_env();
                    let (profile, gaming) = match client {
                        Ok(client) => {
                            let profile = match token {
                                Some(token) => client.public_social_profile(token, &handle),
                                None => client.public_social_profile_anonymous(&handle),
                            };
                            let gaming = if profile.is_ok() {
                                client.public_profile_gaming(token, &handle).ok()
                            } else {
                                None
                            };
                            (profile, gaming)
                        }
                        Err(error) => (Err(error), None),
                    };
                    AccountTaskResult::PublicProfileLoaded {
                        handle,
                        profile,
                        gaming,
                    }
                }
                AccountTask::LoadFriends { access_token } => {
                    AccountTaskResult::FriendsLoaded(AccountClient::from_env().and_then(|client| {
                        let friends = client.friends(&access_token)?;
                        let requests = client.friend_requests(&access_token)?;
                        Ok((friends, requests))
                    }))
                }
                AccountTask::LoadFamilies { access_token } => AccountTaskResult::FamilyMembersLoaded(
                    AccountClient::from_env().and_then(|client| client.families(&access_token)),
                ),
                AccountTask::FamilyAction { access_token, operation } => {
                    AccountTaskResult::FamilyActionDone(AccountClient::from_env().and_then(|client| {
                        match operation {
                            FamilyOperation::Create => client.create_family(&access_token).map(|_| ()),
                            FamilyOperation::Invite { family_id, handle } => {
                                client.invite_family_child(&access_token, family_id, &handle)
                            }
                            FamilyOperation::Accept { family_id } => {
                                client.accept_family_invitation(&access_token, family_id)
                            }
                            FamilyOperation::Decline { family_id } => {
                                client.decline_family_invitation(&access_token, family_id)
                            }
                            FamilyOperation::Remove { family_id, child_account_id } => {
                                client.remove_family_child(&access_token, family_id, child_account_id)
                            }
                            FamilyOperation::UpdatePolicy {
                                family_id,
                                child_account_id,
                                policy,
                            } => client.update_family_child_policy(
                                &access_token,
                                family_id,
                                child_account_id,
                                &policy,
                            ),
                        }
                    }))
                }
                AccountTask::ExportAccountData { access_token } => {
                    let result = AccountClient::from_env()
                        .map_err(|error| error.message)
                        .and_then(|client| {
                            client.export_account_data(&access_token).map_err(|error| error.message)
                        })
                        .and_then(crate::account_export::save_export);
                    AccountTaskResult::AccountDataExported(result)
                }
                AccountTask::FriendAction {
                    access_token,
                    handle,
                    operation,
                } => AccountTaskResult::FriendActionDone(AccountClient::from_env().and_then(
                    |client| match operation {
                        SocialFriendOperation::Request => {
                            client.request_friend(&access_token, &handle)
                        }
                        SocialFriendOperation::Accept => {
                            client.accept_friend(&access_token, &handle)
                        }
                        SocialFriendOperation::Decline => {
                            client.decline_friend_request(&access_token, &handle)
                        }
                        SocialFriendOperation::Remove => {
                            client.remove_friend(&access_token, &handle)
                        }
                        SocialFriendOperation::Block => client.block_friend(&access_token, &handle),
                    },
                )),
                AccountTask::Reauthenticate {
                    access_token,
                    factor_id,
                    code,
                } => AccountTaskResult::Reauthenticated(AccountClient::from_env().and_then(
                    |client| client.reauthenticate_totp(&access_token, &factor_id, &code),
                )),
                AccountTask::RevokeSession {
                    access_token,
                    session_id,
                } => AccountTaskResult::SessionRevoked(
                    AccountClient::from_env()
                        .and_then(|client| client.revoke_session(&access_token, &session_id)),
                ),
                AccountTask::RevokeOthers { access_token } => AccountTaskResult::OthersRevoked(
                    AccountClient::from_env()
                        .and_then(|client| client.revoke_other_sessions(&access_token)),
                ),
                AccountTask::ChangePassword {
                    access_token,
                    current_password,
                    new_password,
                } => AccountTaskResult::PasswordChanged(AccountClient::from_env().and_then(
                    |client| {
                        client.change_password(
                            &access_token,
                            current_password.as_str(),
                            new_password.as_str(),
                        )
                    },
                )),
            };
            let _ = sender.send(result);
        });
        self.account_receiver = Some(receiver);
        self.account_loading = true;
        self.account_error = None;
        self.account_status = None;
        self.render(false);
    }

    fn poll_account_task(&mut self) {
        // Refresh rotating access/refresh tokens before the access token expires.
        // The server remains authoritative; this local deadline is only a trigger.
        if self.account_receiver.is_none() {
            if self.account_tokens.is_some()
                && self
                    .account_refresh_due_unix
                    .is_none_or(|due| unix_now() < due)
                && self.last_game_session_sync.elapsed() >= self.game_session_sync_retry_delay
            {
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.last_game_session_sync = Instant::now();
                    self.start_account_task(AccountTask::SyncGameSessions { access_token });
                    return;
                }
            }
            if let (Some(due), Some(tokens)) =
                (self.account_refresh_due_unix, self.account_tokens.as_ref())
            {
                if unix_now() >= due {
                    let refresh_token = Zeroizing::new(tokens.refresh_token.clone());
                    let email = self.account_email.clone();
                    let remember_me = self.account_remember_me;
                    self.start_account_task(AccountTask::Refresh {
                        refresh_token,
                        request_id: self.account_refresh_request_id,
                        email,
                        remember_me,
                    });
                    return;
                }
            }
        }
        let result = match self
            .account_receiver
            .as_ref()
            .map(|receiver| receiver.try_recv())
        {
            Some(Ok(result)) => Some(result),
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.account_receiver = None;
                self.account_loading = false;
                self.account_error = Some("app.la_requete_du_service_de_compte".to_owned());
                self.render(false);
                return;
            }
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => None,
        };
        let Some(result) = result else { return };
        self.account_receiver = None;
        self.account_loading = false;
        match result {
            AccountTaskResult::AccountDataExported(Ok(path)) => {
                self.account_error = None;
                self.account_status = Some(format!("Export enregistré : {}", path.display()));
            }
            AccountTaskResult::AccountDataExported(Err(error)) => {
                self.account_error = Some(format!("Impossible d'enregistrer l'export : {error}"));
            }
            AccountTaskResult::GameSessionsSynced(Ok(count)) => {
                self.last_game_session_sync = Instant::now();
                self.game_session_sync_retry_delay = std::time::Duration::from_secs(60);
                if count > 0 {
                    self.account_status = Some(crate::locale::tf(
                        "app.session_s_de_jeu_synchronisee_s",
                        &[("count", &(count).to_string())],
                    ));
                }
            }
            AccountTaskResult::GameSessionsSynced(Err(error)) if error.status == Some(401) => {
                self.last_game_session_sync = Instant::now();
                self.game_session_sync_retry_delay = std::time::Duration::from_secs(60);
                self.account_refresh_due_unix = Some(unix_now());
                self.account_status = Some(crate::locale::tf(
                    "app.le_jeton_d_acces_doit_etre",
                    &[("n1", &(error.message).to_string())],
                ));
            }
            AccountTaskResult::GameSessionsSynced(Err(_)) => {
                self.last_game_session_sync = Instant::now();
                self.game_session_sync_retry_delay = self
                    .game_session_sync_retry_delay
                    .saturating_mul(2)
                    .min(std::time::Duration::from_secs(15 * 60));
                // IPC details are diagnostic information, not user-facing copy.
                // Keep retry/backoff silent rather than exposing raw Core errors in Release.
                self.account_status = None;
            }
            AccountTaskResult::HandleChecked(Ok(result)) => {
                self.account_register_handle_available = Some(result.available);
                self.account_register_handle_suggestions = result.suggestions;
                self.account_status =
                    Some(if self.account_register_handle_available == Some(true) {
                        "Cet identifiant est disponible.".to_owned()
                    } else {
                        "Cet identifiant est déjà pris. Essaie une suggestion.".to_owned()
                    });
                self.account_error = None;
            }
            AccountTaskResult::HandleChecked(Err(error)) => {
                self.account_register_handle_available = None;
                self.account_register_handle_suggestions.clear();
                self.account_status = None;
                self.account_error = Some(error.message);
            }
            AccountTaskResult::Registered(Ok(_)) => {
                self.account_stage = pages::AccountStage::VerifyEmail;
                self.account_password.zeroize();
                self.account_status = Some("app.si_cette_adresse_peut_etre_inscrite".to_owned());
            }
            AccountTaskResult::Login(Ok(challenge)) => {
                self.account_factors = challenge
                    .factors
                    .iter()
                    .map(|factor| (factor.id.clone(), factor.display_name.clone()))
                    .collect();
                self.account_selected_factor = 0;
                // Passkey-first accounts may use a passkey or a one-time
                // recovery code; the view exposes both choices when available.
                self.account_stage = if self.account_factors.is_empty()
                    && !challenge.passkey_available
                    && challenge.recovery_challenge.is_some()
                {
                    pages::AccountStage::LoginRecovery
                } else {
                    // Prefer the passkey flow whenever the server offers one.
                    // Recovery codes remain an explicit fallback from this screen.
                    pages::AccountStage::LoginTotp
                };
                let use_passkey_now = challenge.passkey_available;
                self.account_challenge = Some(challenge);
                self.account_password.zeroize();
                self.account_status = None;
                if use_passkey_now {
                    // Start the native Windows Hello ceremony immediately when
                    // the account advertises a passkey. Recovery/TOTP remain
                    // available if the user cancels or the platform is unavailable.
                    self.apply(Action::AccountUsePasskey);
                    return;
                }
            }
            AccountTaskResult::EmailVerified(Ok(onboarding)) => {
                self.account_onboarding = Some(onboarding);
                self.account_proof.zeroize();
                self.account_stage = pages::AccountStage::SetupPasskey;
                self.account_status =
                    Some("app.adresse_verifiee_choisis_maintenant_ton_identifiant".to_owned());
            }
            AccountTaskResult::VerificationResent(Ok(_)) => {
                self.account_status =
                    Some("app.si_cette_adresse_possede_une_inscription".to_owned());
            }
            AccountTaskResult::TotpBootstrapRenewed(Ok(onboarding)) => {
                self.account_onboarding = Some(onboarding);
                self.account_totp = None;
                self.account_password.zeroize();
                self.account_stage = pages::AccountStage::SetupPasskey;
                self.account_status = Some("app.activation_recuperee_tu_peux_creer_une".to_owned());
            }
            AccountTaskResult::TotpBegun(Ok(enrollment)) => {
                self.account_totp = Some(enrollment);
                self.account_stage = pages::AccountStage::SetupTotp;
                self.account_status = Some("app.ajoute_l_uri_dans_ton_application".to_owned());
            }
            AccountTaskResult::TotpConfirmed(Ok(())) => {
                self.account_first_login = true;
                self.account_onboarding = None;
                self.account_totp = None;
                self.account_code.zeroize();
                self.account_stage = pages::AccountStage::Login;
                self.account_status = Some("app.compte_active_tu_peux_maintenant_te".to_owned());
            }
            AccountTaskResult::Restored(Ok(Some((tokens, email, persistence_error)))) => {
                self.account_email = email;
                self.account_remember_me = true;
                self.account_refresh_request_id = tokens.refresh_request_id;
                self.account_persistence_warning = persistence_error;
                self.account_refresh_due_unix =
                    Some(tokens.access_expires_at_unix.saturating_sub(60));
                let access_token = Zeroizing::new(tokens.access_token.clone());
                self.account_tokens = Some(tokens);
                self.account_stage = pages::AccountStage::SignedIn;
                self.account_mfa_fresh_until_unix = 0;
                self.start_account_task(AccountTask::LoadSessions { access_token });
                return;
            }
            AccountTaskResult::Restored(Ok(None)) => self.maybe_open_login_prompt(),
            AccountTaskResult::Restored(Err(error)) => {
                self.account_error = Some(error);
                self.maybe_open_login_prompt();
            }
            AccountTaskResult::LoginVerified(Ok((tokens, persistence_error))) => {
                self.account_refresh_request_id = tokens.refresh_request_id;
                self.account_persistence_warning = persistence_error;
                self.account_refresh_due_unix =
                    Some(tokens.access_expires_at_unix.saturating_sub(60));
                self.account_mfa_fresh_until_unix = unix_now().saturating_add(300);
                let access_token = Zeroizing::new(tokens.access_token.clone());
                self.account_tokens = Some(tokens);
                self.account_challenge = None;
                self.account_code.zeroize();
                self.account_password.zeroize();
                self.account_proof.zeroize();
                self.account_input = None;
                self.account_stage = pages::AccountStage::SignedIn;
                self.account_status = Some("app.connexion_securisee_etablie".to_owned());
                if self.account_first_login && !self.account_social_handle.trim().is_empty() {
                    // The initial public handle is saved after the account has an authenticated session.
                    self.start_account_task(AccountTask::SaveSocialProfile {
                        access_token,
                        handle: self.account_social_handle.trim().to_owned(),
                        bio: String::new(),
                        profile_visibility: self.account_profile_visibility.clone(),
                        activity_visibility: self.account_activity_visibility.clone(),
                        show_presence: self.account_show_presence,
                        show_game_activity: self.account_show_game_activity,
                        preferred_locale: crate::locale::locale(self.desktop_settings.locale)
                            .tag
                            .clone(),
                    });
                } else if self.account_first_login {
                    self.account_first_login = false;
                    self.start_account_task(AccountTask::GenerateRecoveryCodes { access_token });
                } else {
                    self.start_account_task(AccountTask::LoadSessions { access_token });
                }
                return;
            }
            AccountTaskResult::LoggedOut(Ok(()), cleanup_error) => {
                self.account_family_members.clear();
                self.account_gaming = None;
                self.account_recovery_codes = None;
                self.account_tokens = None;
                self.account_social_profile = None;
                self.account_social_handle.clear();
                self.account_social_bio.clear();
                self.account_friend_handle.clear();
                self.account_friends.clear();
                self.account_friend_requests.clear();
                self.account_sessions.clear();
                self.account_passkeys.clear();
                self.account_refresh_due_unix = None;
                self.account_mfa_fresh_until_unix = 0;
                self.account_challenge = None;
                self.account_code.zeroize();
                self.account_password.zeroize();
                self.account_proof.zeroize();
                self.account_input = None;
                self.account_remember_me = false;
                self.account_persistence_warning = None;
                self.account_stage = pages::AccountStage::Login;
                self.account_status = Some(cleanup_error.map_or_else(
                    || "app.session_fermee".to_owned(),
                    |warning| {
                        crate::locale::tf(
                            "app.session_fermee_mais_le_jeton_local",
                            &[("warning", &(warning).to_string())],
                        )
                    },
                ));
            }
            AccountTaskResult::LoggedOut(Err(error), cleanup_error)
                if error.status == Some(401) =>
            {
                self.account_tokens = None;
                self.account_sessions.clear();
                self.account_refresh_due_unix = None;
                self.account_mfa_fresh_until_unix = 0;
                self.account_challenge = None;
                self.account_code.zeroize();
                self.account_password.zeroize();
                self.account_proof.zeroize();
                self.account_input = None;
                self.account_remember_me = false;
                self.account_persistence_warning = None;
                self.account_stage = pages::AccountStage::Login;
                self.account_status = Some(cleanup_error.map_or_else(
                    || "app.la_session_etait_deja_invalide".to_owned(),
                    |warning| {
                        crate::locale::tf(
                            "app.session_locale_invalidee_mais_le_coffre",
                            &[("warning", &(warning).to_string())],
                        )
                    },
                ));
            }
            AccountTaskResult::Refreshed {
                result: Ok((tokens, persistence_error)),
                ..
            } => {
                self.account_refresh_request_id = tokens.refresh_request_id;
                self.account_refresh_due_unix =
                    Some(tokens.access_expires_at_unix.saturating_sub(60));
                self.account_persistence_warning = persistence_error.clone();
                self.account_tokens = Some(tokens);
                self.account_status = persistence_error;
            }
            AccountTaskResult::Refreshed {
                result: Err(error),
                rotation_attempted: _,
            } if error.status == Some(401) => {
                self.account_tokens = None;
                self.account_sessions.clear();
                self.account_refresh_due_unix = None;
                self.account_mfa_fresh_until_unix = 0;
                self.account_remember_me = false;
                self.account_persistence_warning = None;
                self.account_stage = pages::AccountStage::Login;
                self.account_status = Some(crate::locale::tf(
                    "app.la_session_a_expire_ou_n",
                    &[("n1", &(error.message).to_string())],
                ));
            }
            AccountTaskResult::Refreshed {
                result: Err(error),
                rotation_attempted,
            } => {
                // Retry the exact same rotation with the same ID. The server either
                // has not committed it yet, or returns the encrypted receipt if it has.
                self.account_refresh_due_unix = Some(unix_now().saturating_add(30));
                self.account_status = Some(if rotation_attempted {
                    crate::locale::tf(
                        "app.le_service_de_compte_est_temporairement",
                        &[("n1", &(error.message).to_string())],
                    )
                } else {
                    crate::locale::tf(
                        "app.le_service_de_compte_n_est",
                        &[("n1", &(error.message).to_string())],
                    )
                });
            }
            AccountTaskResult::SessionsLoaded(Ok(sessions)) => {
                self.account_sessions = sessions;
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadFactors { access_token });
                    return;
                }
                if let Some(warning) = self.account_persistence_warning.take() {
                    self.account_status = Some(warning);
                }
            }
            AccountTaskResult::SessionsLoaded(Err(error)) => {
                self.account_error = Some(error.message);
            }
            AccountTaskResult::FactorsLoaded(Ok(factors)) => {
                self.account_factors = factors
                    .into_iter()
                    .map(|factor| (factor.id, factor.display_name))
                    .collect();
                self.account_selected_factor = self
                    .account_selected_factor
                    .min(self.account_factors.len().saturating_sub(1));
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadPasskeys { access_token });
                    return;
                }
                if let Some(warning) = self.account_persistence_warning.take() {
                    self.account_status = Some(warning);
                }
            }
            // Keep the full server-provided list so every registered key
            // remains individually manageable from the desktop settings.
            AccountTaskResult::PasskeysLoaded(Ok(passkeys)) => {
                self.account_passkeys = passkeys;
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadSocialProfile { access_token });
                    return;
                }
            }
            AccountTaskResult::PasskeysLoaded(Err(error)) => {
                self.account_error = Some(error.message);
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadSocialProfile { access_token });
                    return;
                }
            }
            AccountTaskResult::PasskeyRevoked(Ok(())) => {
                self.account_status = Some("app.passkey_revoquee".to_owned());
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadPasskeys { access_token });
                    return;
                }
            }
            AccountTaskResult::PasskeyRevoked(Err(error)) => {
                self.account_error = Some(error.message);
            }
            AccountTaskResult::PasskeyAdded(Ok(_)) => {
                self.account_status =
                    Some("app.nouvelle_passkey_enregistree_sur_ce_compte".to_owned());
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadPasskeys { access_token });
                    return;
                }
            }
            AccountTaskResult::PasskeyAdded(Err(error)) => {
                self.account_error = Some(error.message);
            }
            AccountTaskResult::InitialPasskeyCompleted(Ok(codes)) => {
                self.account_onboarding = None;
                self.account_recovery_codes = Some(codes);
                self.account_stage = pages::AccountStage::RecoveryCodes;
                self.account_status =
                    Some("app.passkey_creee_enregistre_maintenant_tes_10".to_owned());
                self.account_error = None;
            }
            AccountTaskResult::InitialPasskeyCompleted(Err(error)) => {
                self.account_error = Some(error.message);
            }
            AccountTaskResult::SocialProfileLoaded(Ok((profile, avatar, banner))) => {
                self.account_avatar_texture = avatar;
                self.account_banner_texture = banner;
                self.account_social_handle = profile.handle.clone();
                self.account_social_bio = profile.bio.clone();
                self.account_profile_visibility = profile.profile_visibility.clone();
                self.account_activity_visibility = profile.activity_visibility.clone();
                self.account_show_presence = profile.show_presence;
                self.account_show_game_activity = profile.show_game_activity;
                self.account_social_profile = Some(profile);
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadFriends { access_token });
                    return;
                }
                if let Some(warning) = self.account_persistence_warning.take() {
                    self.account_status = Some(warning);
                }
            }
            AccountTaskResult::SocialProfileLoaded(Err(error)) => {
                self.account_error = Some(error.message);
            }
            AccountTaskResult::SocialProfileSaved(Ok((profile, avatar, banner))) => {
                self.account_avatar_texture = avatar;
                self.account_banner_texture = banner;
                self.account_social_handle = profile.handle.clone();
                self.account_social_bio = profile.bio.clone();
                self.account_profile_visibility = profile.profile_visibility.clone();
                self.account_activity_visibility = profile.activity_visibility.clone();
                self.account_show_presence = profile.show_presence;
                self.account_show_game_activity = profile.show_game_activity;
                self.account_social_profile = Some(profile);
                self.account_status = Some("app.profil_amethys_enregistre".to_owned());
                if self.account_first_login {
                    self.account_first_login = false;
                    if let Some(access_token) = self
                        .account_tokens
                        .as_ref()
                        .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                    {
                        self.start_account_task(AccountTask::GenerateRecoveryCodes {
                            access_token,
                        });
                        return;
                    }
                }
            }
            AccountTaskResult::SocialProfileSaved(Err(error)) => {
                self.account_error = Some(error.message.clone());
                if self.account_first_login {
                    self.notify(
                        ToastKind::Error,
                        crate::locale::tf(
                            "app.le_pseudo_n_a_pas_pu",
                            &[("n1", &(error.message).to_string())],
                        ),
                    );
                    self.account_first_login = false;
                    if let Some(access_token) = self
                        .account_tokens
                        .as_ref()
                        .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                    {
                        self.start_account_task(AccountTask::GenerateRecoveryCodes {
                            access_token,
                        });
                        return;
                    }
                }
            }
            AccountTaskResult::ProfileAssetChanged(Ok((profile, avatar, banner))) => {
                self.account_avatar_texture = avatar;
                self.account_banner_texture = banner;
                self.account_social_profile = Some(profile);
                self.account_status = Some("app.image_de_profil_mise_a_jour".to_owned());
            }
            AccountTaskResult::ProfileAssetChanged(Err(error)) => {
                self.account_error = Some(error);
            }
            AccountTaskResult::FriendsLoaded(Ok((friends, requests))) => {
                self.account_friends = friends;
                self.account_friend_requests = requests;
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadFamilies { access_token });
                    return;
                }
            }
            AccountTaskResult::FamilyMembersLoaded(Ok(members)) => {
                self.account_family_members = members;
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    if !self.account_social_handle.is_empty() {
                        let handle = self.account_social_handle.clone();
                        self.start_account_task(AccountTask::LoadGaming { access_token, handle });
                    } else {
                        self.start_account_task(AccountTask::SyncGameSessions { access_token });
                    }
                    return;
                }
            }
            AccountTaskResult::FamilyMembersLoaded(Err(error)) => {
                self.account_error = Some(error.message);
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    if !self.account_social_handle.is_empty() {
                        let handle = self.account_social_handle.clone();
                        self.start_account_task(AccountTask::LoadGaming { access_token, handle });
                    } else {
                        self.start_account_task(AccountTask::SyncGameSessions { access_token });
                    }
                    return;
                }
            }
            AccountTaskResult::FamilyActionDone(Ok(())) => {
                self.account_error = None;
                self.account_status = Some("account.family_updated".to_owned());
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadFamilies { access_token });
                    return;
                }
            }
            AccountTaskResult::FamilyActionDone(Err(error)) => {
                self.account_error = Some(error.message);
            }
            AccountTaskResult::GamingLoaded(result) => {
                // Missing activity is not an error: the profile simply shows "—".
                self.account_gaming = result.ok();
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::SyncGameSessions { access_token });
                    return;
                }
            }
            AccountTaskResult::PublicProfileLoaded {
                handle,
                profile,
                gaming,
            } => {
                if handle == self.viewed_handle {
                    self.viewed_profile = match profile {
                        Ok(profile) => pages::account_ui::OtherProfile::Visible { profile, gaming },
                        Err(_) => pages::account_ui::OtherProfile::Unavailable,
                    };
                }
            }
            AccountTaskResult::FriendsLoaded(Err(error)) => {
                self.account_error = Some(error.message);
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadFamilies { access_token });
                    return;
                }
            }
            AccountTaskResult::FriendActionDone(Ok(())) => {
                self.account_friend_handle.clear();
                if self.page == Page::ProfileOther {
                    self.notify(ToastKind::Success, "app.liste_d_amis_mise_a_jour");
                }
                self.account_status = Some("app.la_liste_sociale_a_ete_mise".to_owned());
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadFriends { access_token });
                    return;
                }
            }
            AccountTaskResult::FriendActionDone(Err(error)) => {
                self.account_error = Some(error.message);
                if self.page == Page::ProfileOther {
                    self.notify(ToastKind::Error, "app.action_impossible_pour_ce_profil");
                }
            }
            AccountTaskResult::FactorsLoaded(Err(error)) => {
                self.account_error = Some(error.message);
                if let Some(warning) = self.account_persistence_warning.take() {
                    self.account_status = Some(warning);
                }
            }
            AccountTaskResult::RememberedSessionCleared(Ok(())) => {
                self.account_status = Some("app.la_session_enregistree_a_ete_effacee".to_owned());
            }
            AccountTaskResult::RememberedSessionCleared(Err(error)) => {
                self.account_error = Some(error);
            }
            AccountTaskResult::Reauthenticated(Ok(authenticated_at)) => {
                self.account_mfa_fresh_until_unix = authenticated_at.saturating_add(300);
                self.account_code.zeroize();
                self.account_status =
                    Some("app.authentification_mfa_renouvelee_tu_peux_gerer".to_owned());
            }
            AccountTaskResult::SessionRevoked(Ok(())) => {
                self.account_status = Some("app.session_revoquee".to_owned());
                let access_token = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()));
                if let Some(access_token) = access_token {
                    self.start_account_task(AccountTask::LoadSessions { access_token });
                    return;
                }
            }
            AccountTaskResult::PasswordChanged(Ok(())) => {
                self.account_password.zeroize();
                self.account_proof.zeroize();
                self.account_sessions.retain(|session| session.is_current);
                self.account_status = Some("app.mot_de_passe_modifie_les_autres".to_owned());
            }
            AccountTaskResult::OthersRevoked(Ok(result)) => {
                self.account_status = Some(crate::locale::tf(
                    "app.autre_s_session_s_revoquee_s",
                    &[("n1", &(result.revoked_count).to_string())],
                ));
                let access_token = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()));
                if let Some(access_token) = access_token {
                    self.start_account_task(AccountTask::LoadSessions { access_token });
                    return;
                }
            }
            AccountTaskResult::RecoveryCodesGenerated(Ok(codes)) => {
                self.account_recovery_codes = Some(codes);
                self.account_stage = pages::AccountStage::RecoveryCodes;
                self.account_status = None;
            }
            AccountTaskResult::RecoveryCodesGenerated(Err(error)) => {
                self.account_error = Some(crate::locale::tf(
                    "app.les_codes_de_secours_n_ont",
                    &[("n1", &(error.message).to_string())],
                ));
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadSessions { access_token });
                    return;
                }
            }
            AccountTaskResult::PasswordResetRequested(Ok(_)) => {
                if self.account_reset_from_settings && self.account_tokens.is_some() {
                    // Changing the password from the settings: the reset form
                    // opens in the account window and signs the user out after.
                    self.account_stage = pages::AccountStage::ResetPassword;
                    self.account_status = Some("app.lien_de_reinitialisation_envoye".to_owned());
                    self.open_account_window(None);
                } else {
                    self.account_stage = pages::AccountStage::ResetPassword;
                    self.account_status = Some("app.si_un_compte_existe_un_e".to_owned());
                }
            }
            AccountTaskResult::PasswordResetConfirmed(Ok(())) => {
                self.account_proof.zeroize();
                self.account_password.zeroize();
                if std::mem::take(&mut self.account_reset_from_settings)
                    && self.account_tokens.is_some()
                {
                    // The server revoked every session: forget this one locally.
                    self.account_tokens = None;
                    self.account_sessions.clear();
                    self.account_refresh_due_unix = None;
                    self.account_mfa_fresh_until_unix = 0;
                    self.account_challenge = None;
                    self.account_code.zeroize();
                    self.account_input = None;
                    self.account_remember_me = false;
                    self.start_account_task(AccountTask::ClearRememberedSession);
                }
                self.account_stage = pages::AccountStage::Login;
                self.account_status = Some("app.mot_de_passe_modifie_reconnecte_toi".to_owned());
            }
            AccountTaskResult::PasswordResetRequested(Err(error))
            | AccountTaskResult::PasswordResetConfirmed(Err(error)) => {
                self.account_error = Some(error.message);
            }
            AccountTaskResult::Registered(Err(error)) => {
                self.account_register_step = 1;
                self.account_register_handle_available = None;
                self.account_register_handle_suggestions.clear();
                self.account_error = Some(error.message);
            }
            AccountTaskResult::Login(Err(error))
            | AccountTaskResult::EmailVerified(Err(error))
            | AccountTaskResult::VerificationResent(Err(error))
            | AccountTaskResult::TotpBegun(Err(error))
            | AccountTaskResult::TotpBootstrapRenewed(Err(error))
            | AccountTaskResult::TotpConfirmed(Err(error))
            | AccountTaskResult::LoginVerified(Err(error))
            | AccountTaskResult::LoggedOut(Err(error), _)
            | AccountTaskResult::Reauthenticated(Err(error))
            | AccountTaskResult::SessionRevoked(Err(error))
            | AccountTaskResult::OthersRevoked(Err(error))
            | AccountTaskResult::PasswordChanged(Err(error)) => {
                self.account_error = Some(error.message);
            }
        }
        self.render(false);
    }

    fn poll_update_task(&mut self) {
        let mut dirty = false;
        loop {
            let message = match self
                .update_receiver
                .as_ref()
                .map(|receiver| receiver.try_recv())
            {
                Some(Ok(message)) => message,
                Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                    self.update_receiver = None;
                    if self.update_busy {
                        self.update_busy = false;
                        self.update_status = "app.la_tache_de_mise_a_jour".to_owned();
                        dirty = true;
                    }
                    break;
                }
                Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => break,
            };
            dirty = true;
            match message {
                UpdateTaskResult::Checked(Ok(Some(manifest))) => {
                    self.update_version = Some(manifest.version.clone());
                    self.update_status = crate::locale::tf(
                        "app.la_version_est_disponible",
                        &[("n1", &(manifest.version).to_string())],
                    );
                    self.update_manifest = Some(manifest);
                    self.update_busy = false;
                    self.update_downloaded = false;
                    self.update_download = None;
                }
                UpdateTaskResult::Checked(Ok(None)) => {
                    self.update_version = None;
                    self.update_manifest = None;
                    self.update_status = "app.amethys_is_up_to_date".to_owned();
                    self.update_busy = false;
                    self.update_downloaded = false;
                    self.update_download = None;
                }
                UpdateTaskResult::Checked(Err(error)) => {
                    self.update_status = crate::locale::tf(
                        "app.verification_impossible",
                        &[("error", &(error).to_string())],
                    );
                    self.update_busy = false;
                }
                UpdateTaskResult::Progress(received, total) => {
                    let percent = received.saturating_mul(100).checked_div(total).unwrap_or(0);
                    self.update_status = crate::locale::tf(
                        "app.telechargement",
                        &[("percent", &(percent).to_string())],
                    );
                }
                UpdateTaskResult::Downloaded(Ok(path)) => {
                    self.update_download = Some(path);
                    self.update_downloaded = true;
                    self.update_busy = false;
                    self.update_status =
                        "app.telechargement_termine_et_empreinte_sha_256".to_owned();
                }
                UpdateTaskResult::Downloaded(Err(error)) => {
                    self.update_busy = false;
                    self.update_status = crate::locale::tf(
                        "app.telechargement_rejete",
                        &[("error", &(error).to_string())],
                    );
                }
            }
        }
        if dirty {
            self.render(false);
        }
    }

    fn notify(&mut self, kind: ToastKind, text: impl Into<String>) {
        if !self.desktop_settings.notifications_enabled && kind != ToastKind::Error {
            return;
        }
        self.notify_always(kind, text);
    }

    /// Critical user-initiated media actions always report their outcome.
    /// This is deliberately independent from the optional general notification setting.
    fn notify_always(&mut self, kind: ToastKind, text: impl Into<String>) {
        self.toast = Some(Toast {
            kind,
            text: text.into(),
            born: Instant::now(),
        });
    }

    fn persist_desktop_settings(&mut self) -> bool {
        let Some(store) = self.media_store else {
            self.desktop_settings = DesktopSettings::default();
            self.accent_hex_draft = format!("{:06X}", self.desktop_settings.accent_color);
            self.notify(
                ToastKind::Error,
                "app.le_stockage_local_est_indisponible_le",
            );
            return false;
        };
        let path = store.root().join(DESKTOP_SETTINGS_FILE);
        match save_desktop_settings(&path, &self.desktop_settings) {
            Ok(()) => {
                self.notify(
                    ToastKind::Success,
                    "app.parametre_enregistre_sur_cet_appareil",
                );
                true
            }
            Err(error) => {
                // Actions update the in-memory value before reaching this helper.
                // Restore the last durable snapshot so the UI never advertises an
                // unsaved preference as active.
                self.desktop_settings = load_desktop_settings(&path);
                self.accent_hex_draft = format!("{:06X}", self.desktop_settings.accent_color);
                self.notify(
                    ToastKind::Error,
                    crate::locale::tf(
                        "app.impossible_d_enregistrer_le_parametre",
                        &[("error", &(error).to_string())],
                    ),
                );
                false
            }
        }
    }

    /// Starts a Core library request without blocking the window thread.
    fn start_library_request(&mut self, refreshing: bool) {
        if self.library_loading {
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        self.library_task = Some(std::thread::spawn(move || {
            let result = crate::core_client::list_games_or_start_agent();
            let _ = sender.send(result);
        }));
        self.library_receiver = Some(receiver);
        self.library_loading = true;
        self.library_refreshing = refreshing;
        if !refreshing {
            self.core_error = None;
        }
        self.render(false);
    }

    /// Runs a master-catalogue request away from the window thread.
    fn start_store_task(&mut self, synchronize: bool) {
        crate::core_client::store_debug_log(&format!("start_store_task: query={:?}, genre_filter={}, sort_by_name={}, synchronize={}, loading={}", self.store_query, self.store_genre_filter, self.store_sort_by_name, synchronize, self.store_loading));
        if self.store_loading {
            self.store_refresh_pending = true;
            self.store_sync_pending |= synchronize;
            return;
        }
        let synchronize = take_pending_store_sync(synchronize, &mut self.store_sync_pending);
        self.store_refresh_pending = false;
        self.store_recommendations_fallback = false;
        let (sender, receiver) = std::sync::mpsc::channel();
        let query = self.store_query.trim().to_owned();
        let (genres, owned_ids, owned_names) = self.recommendation_profile();
        let genre = store_genre_filter_value(self.store_genre_filter).map(str::to_owned);
        let sort_by_name = self.store_sort_by_name;
        let has_explicit_filters = genre.is_some() || sort_by_name;
        let personalized = query.is_empty()
            && !has_explicit_filters
            && (!owned_ids.is_empty() || !owned_names.is_empty());
        let result_limit = self.store_result_limit.clamp(PAGE_SIZE, 500);
        eprintln!(
            "[amethys-store] request query={query:?} genre={genre:?} sort_by_name={sort_by_name} personalized={personalized} limit={result_limit} synchronize={synchronize}"
        );
        std::thread::spawn(move || {
            if synchronize {
                match crate::core_client::sync_master_catalog() {
                    Ok(result) => {
                        let _ = sender.send(StoreTaskResult::Synchronized(Ok(result)));
                    }
                    Err(sync_error) => {
                        // A failed network refresh must not make a previously
                        // synchronized catalogue disappear from the Store.
                        // Search/recommendation commands read only the verified
                        // local index and therefore remain usable offline.
                        let mut discovery_fallback = false;
                        let result = if personalized {
                            let recommendations = crate::core_client::recommend_master_catalog(
                                genres,
                                owned_ids,
                                owned_names,
                                result_limit,
                            );
                            if matches!(&recommendations, Ok(games) if games.is_empty()) {
                                discovery_fallback = true;
                                crate::core_client::search_master_catalog("", result_limit)
                            } else {
                                recommendations
                            }
                        } else if genre.is_some() || sort_by_name {
                            crate::core_client::search_master_catalog_filtered(
                                &query,
                                genre.as_deref(),
                                sort_by_name,
                                result_limit,
                            )
                        } else {
                            crate::core_client::search_master_catalog(&query, result_limit)
                        };
                        let _ = sender.send(StoreTaskResult::SynchronizedFallback {
                            sync_error,
                            result,
                            discovery_fallback,
                        });
                    }
                }
            } else if personalized {
                let recommendations = crate::core_client::recommend_master_catalog(
                    genres,
                    owned_ids,
                    owned_names,
                    result_limit,
                );
                if matches!(&recommendations, Ok(games) if games.is_empty()) {
                    // A missing taste match must never make the storefront look
                    // empty: fall back to the full catalogue, clearly labelled
                    // as discovery rather than as a personalized recommendation.
                    let discovery = crate::core_client::search_master_catalog("", result_limit);
                    let _ = sender.send(StoreTaskResult::RecommendationsFallback(discovery));
                } else {
                    let _ = sender.send(StoreTaskResult::Search(recommendations));
                }
            } else if genre.is_some() || sort_by_name {
                let result = crate::core_client::search_master_catalog_filtered(
                    &query,
                    genre.as_deref(),
                    sort_by_name,
                    result_limit,
                );
                let _ = sender.send(StoreTaskResult::Search(result));
            } else {
                let result = crate::core_client::search_master_catalog(&query, result_limit);
                let _ = sender.send(StoreTaskResult::Search(result));
            }
        });
        self.store_receiver = Some(receiver);
        self.store_loading = true;
        self.store_error = None;
        self.render(false);
    }

    fn poll_store_task(&mut self) {
        let result = match self
            .store_receiver
            .as_ref()
            .map(|receiver| receiver.try_recv())
        {
            Some(Ok(result)) => Some(result),
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.store_receiver = None;
                self.store_loading = false;
                // If a newer query/profile arrived while the worker was running,
                // prefer that latest request over surfacing an obsolete failure.
                if self.store_refresh_pending && self.page == Page::Store {
                    self.start_store_task(false);
                    return;
                }
                if self.page == Page::Store || self.page == Page::StoreProduct {
                    self.store_error = Some("app.la_requete_du_catalogue_s_est".to_owned());
                } else {
                    self.store_error = None;
                }
                self.render(false);
                return;
            }
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => None,
        };
        let Some(result) = result else { return };
        self.store_receiver = None;
        self.store_loading = false;
        self.store_offline = store_offline_after_result(self.store_offline, &result);
        // A newer search/profile request supersedes the completed search. Do
        // not briefly publish cards for an obsolete query while the latest
        // request is being started.
        if self.store_refresh_pending
            && matches!(
                &result,
                StoreTaskResult::Search(_)
                    | StoreTaskResult::RecommendationsFallback(_)
                    | StoreTaskResult::SynchronizedFallback { .. }
            )
            && self.page == Page::Store
        {
            self.start_store_task(false);
            return;
        }
        match result {
            StoreTaskResult::Search(Ok(games)) => {
                eprintln!("[amethys-store] response: {} games", games.len());
                self.store_results = games;
                for game in &self.store_results {
                    if let Some(path) = game.cover_cache_path.as_deref() {
                        let game_id = game.amethys_id.to_string();
                        let _ = self
                            .covers
                            .load_library_cover(&game_id, std::path::Path::new(path));
                    }
                }
                self.store_error = None;
            }
            StoreTaskResult::RecommendationsFallback(Ok(games)) => {
                self.store_recommendations_fallback = true;
                self.store_results = games;
                for game in &self.store_results {
                    if let Some(path) = game.cover_cache_path.as_deref() {
                        let game_id = game.amethys_id.to_string();
                        let _ = self
                            .covers
                            .load_library_cover(&game_id, std::path::Path::new(path));
                    }
                }
                self.store_error = None;
            }
            StoreTaskResult::RecommendationsFallback(Err(error)) => {
                self.store_results.clear();
                if self.page == Page::Store {
                    self.store_error = Some(error);
                } else {
                    self.store_error = None;
                }
            }
            StoreTaskResult::Search(Err(error)) => {
                // Never leave results from an older query on screen as if they
                // belonged to the failed request. The page now shows the error
                // explicitly and can be retried without stale catalogue cards.
                self.store_results.clear();
                if self.page == Page::Store {
                    self.store_error = Some(error);
                } else {
                    self.store_error = None;
                }
            }
            StoreTaskResult::Detail(Ok(detail)) => {
                if let Some(path) = detail.cover_cache_path.as_deref() {
                    let game_id = detail.amethys_id.to_string();
                    if let Err(error) = self
                        .covers
                        .load_library_cover(&game_id, std::path::Path::new(path))
                    {
                        self.notify(
                            ToastKind::Info,
                            crate::locale::tf(
                                "app.jaquette_du_catalogue_indisponible",
                                &[("error", &(error).to_string())],
                            ),
                        );
                    }
                }
                self.store_detail = Some(*detail);
                self.store_error = None;
                // The StoreProduct page is selected when the request starts.
                // Do not navigate here: the user may have returned to Store
                // while the detail worker was still running.
            }
            StoreTaskResult::Detail(Err(error)) => {
                // A failed detail request should not leave a stale error on the
                // Store page if the user already navigated back.
                if self.page == Page::StoreProduct {
                    self.store_error = Some(error);
                } else {
                    self.store_error = None;
                }
            }
            StoreTaskResult::Synchronized(Ok((version, count))) => {
                self.store_catalog_version = Some(version);
                self.store_game_count = Some(count);
                self.store_error = None;
                self.notify(
                    ToastKind::Success,
                    crate::locale::tf(
                        "app.catalogue_synchronise_jeux",
                        &[("count", &(count).to_string())],
                    ),
                );
                // Re-run the current query, now using the freshly synchronized index.
                self.store_refresh_pending = false;
                self.start_store_task(false);
            }
            StoreTaskResult::Synchronized(Err(error)) => {
                if self.page == Page::Store {
                    self.store_error = Some(error);
                } else {
                    self.store_error = None;
                }
            }
            StoreTaskResult::SynchronizedFallback {
                sync_error,
                result,
                discovery_fallback,
            } => match result {
                Ok(games) => {
                    self.store_recommendations_fallback = discovery_fallback;
                    self.store_results = games;
                    for game in &self.store_results {
                        if let Some(path) = game.cover_cache_path.as_deref() {
                            let game_id = game.amethys_id.to_string();
                            let _ = self
                                .covers
                                .load_library_cover(&game_id, std::path::Path::new(path));
                        }
                    }
                    self.store_error = None;
                    if self.page == Page::Store {
                        self.notify(
                            ToastKind::Info,
                            "app.connexion_indisponible_catalogue_local_affiche_hors",
                        );
                    }
                }
                Err(cache_error) => {
                    self.store_results.clear();
                    if self.page == Page::Store {
                        self.store_error = Some(crate::locale::tf(
                            "app.synchronisation_impossible_aucun_catalogue_local_utilisable",
                            &[
                                ("sync_error", &(sync_error).to_string()),
                                ("cache_error", &(cache_error).to_string()),
                            ],
                        ));
                    } else {
                        self.store_error = None;
                    }
                }
            },
        }
        if self.store_refresh_pending && self.page == Page::Store {
            self.start_store_task(false);
            return;
        }
        self.render(false);
    }

    /// Starts the initial Core request without blocking window creation.
    pub fn start_library_load(&mut self) {
        self.start_library_request(false);
    }

    /// Refreshes the library in the background while keeping the current view responsive.
    fn start_library_refresh(&mut self) {
        self.start_library_request(true);
    }

    /// Runs a Core write operation away from the window thread.
    fn start_core_mutation(&mut self, task: CoreMutationTask) {
        if self.mutation_in_progress {
            self.notify(ToastKind::Info, "app.une_operation_sur_la_bibliotheque_est");
            self.render(false);
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = match task {
                CoreMutationTask::Import { detected, context } => CoreMutationResult::Imported {
                    context,
                    result: crate::core_client::add_detected_game(&detected),
                },
                CoreMutationTask::ImportMany(detected_games) => {
                    let results = detected_games
                        .into_iter()
                        .map(|detected| {
                            let result = crate::core_client::add_detected_game(&detected);
                            (detected, result)
                        })
                        .collect();
                    CoreMutationResult::ImportedMany(results)
                }
                CoreMutationTask::Remove { id } => {
                    CoreMutationResult::Removed(crate::core_client::remove_game(&id))
                }
                CoreMutationTask::SetExecutable { id, executable } => {
                    CoreMutationResult::ExecutableUpdated {
                        id: id.clone(),
                        result: crate::core_client::set_game_executable(&id, &executable),
                    }
                }
                CoreMutationTask::SetPrimaryLocation { id, path } => {
                    CoreMutationResult::PrimaryLocationUpdated {
                        id: id.clone(),
                        path: path.clone(),
                        result: crate::core_client::set_primary_game_location(&id, &path),
                    }
                }
                CoreMutationTask::RemoveSecondaryLocation { id, path } => {
                    CoreMutationResult::SecondaryLocationRemoved {
                        id: id.clone(),
                        result: crate::core_client::remove_secondary_game_location(&id, &path),
                    }
                }
            };
            let _ = sender.send(result);
        });
        self.mutation_receiver = Some(receiver);
        self.mutation_in_progress = true;
        self.notify(ToastKind::Info, "app.operation_transmise_a_amethys_core");
        self.render(false);
    }

    /// Applies completed Core write operations on the UI thread.
    fn poll_core_mutation(&mut self) {
        let result = match self
            .mutation_receiver
            .as_ref()
            .map(|receiver| receiver.try_recv())
        {
            Some(Ok(result)) => Some(result),
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.mutation_receiver = None;
                self.mutation_in_progress = false;
                self.notify(ToastKind::Error, "app.l_operation_amethys_core_s_est");
                self.render(false);
                return;
            }
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => None,
        };
        let Some(result) = result else { return };
        self.mutation_receiver = None;
        self.mutation_in_progress = false;
        match result {
            CoreMutationResult::Imported { context, result } => match result {
                Ok(game) => {
                    let name = game.name.clone();
                    let platform = context.1.clone();
                    self.detected_games.retain(|candidate| {
                        !(candidate.name == context.0
                            && candidate.platform == context.1
                            && candidate.install_path == context.2)
                    });
                    if self.detected_games.is_empty() {
                        self.scan_found = Some(0);
                    }
                    self.notify(
                        ToastKind::Success,
                        crate::locale::tf(
                            "app.a_ete_ajoute_a_votre_bibliotheque",
                            &[
                                ("name", &(name).to_string()),
                                ("platform", &(platform).to_string()),
                            ],
                        ),
                    );
                    self.start_library_refresh();
                }
                Err(error) => {
                    self.notify(
                        ToastKind::Error,
                        crate::locale::tf(
                            "app.import_de_impossible_depuis",
                            &[
                                ("n1", &(context.0).to_string()),
                                ("n2", &(context.1).to_string()),
                                ("n3", &(context.2.display()).to_string()),
                                ("error", &(error).to_string()),
                            ],
                        ),
                    );
                }
            },
            CoreMutationResult::ImportedMany(results) => {
                let (imported, failed) = partition_bulk_import_results(results);
                for detected in &imported {
                    self.detected_games.retain(|candidate| {
                        !(candidate.name == detected.name
                            && candidate.platform == detected.platform
                            && candidate.install_path == detected.install_path)
                    });
                }
                if self.detected_games.is_empty() {
                    self.scan_found = Some(0);
                }
                let imported_count = imported.len();
                if imported_count > 0 {
                    let summary = if failed.is_empty() {
                        crate::locale::tf(
                            "app.installation_s_importee_s_aucun_echec",
                            &[("imported_count", &(imported_count).to_string())],
                        )
                    } else {
                        crate::locale::tf(
                            "app.installation_s_importee_s_echec_s",
                            &[
                                ("imported_count", &(imported_count).to_string()),
                                ("n1", &(failed.len()).to_string()),
                                ("n2", &(bulk_import_failure_summary(&failed)).to_string()),
                            ],
                        )
                    };
                    self.notify(
                        if failed.is_empty() {
                            ToastKind::Success
                        } else {
                            ToastKind::Info
                        },
                        summary,
                    );
                    self.start_library_refresh();
                } else {
                    let detail = if failed.is_empty() {
                        "app.aucune_installation_importee".to_owned()
                    } else {
                        bulk_import_failure_summary(&failed)
                    };
                    self.notify(
                        ToastKind::Error,
                        crate::locale::tf(
                            "app.import_groupe_impossible",
                            &[("detail", &(detail).to_string())],
                        ),
                    );
                }
            }
            CoreMutationResult::Removed(result) => match result {
                Ok(true) => {
                    self.st.lib_filter = 0;
                    self.page = Page::Library;
                    self.selected_game = None;
                    self.pending_remove = None;
                    self.start_page_fade();
                    self.notify(ToastKind::Success, "app.jeu_retire_de_la_bibliotheque_ses");
                    self.start_library_refresh();
                }
                Ok(false) => {
                    self.pending_remove = None;
                    self.notify(ToastKind::Info, "app.le_jeu_n_etait_deja_plus");
                }
                Err(error) => {
                    self.pending_remove = None;
                    self.notify(
                        ToastKind::Error,
                        crate::locale::tf(
                            "app.impossible_de_retirer_le_jeu",
                            &[("error", &(error).to_string())],
                        ),
                    );
                }
            },
            CoreMutationResult::SecondaryLocationRemoved { id, result } => match result {
                Ok(updated) => {
                    let selected = selected_install_after_primary_update(
                        &updated,
                        None,
                        self.selected_install_locations.get(&id).map(String::as_str),
                    );
                    if let Some(index) = self.games.iter().position(|game| game.id == id) {
                        self.games[index] = updated.clone();
                        self.statuses[index] = status::status_for_installation(&updated, &selected);
                    }
                    self.selected_install_locations
                        .insert(id.clone(), selected.clone());
                    let preference_error = match self.media_store {
                        Some(store) => save_install_choice(store.root(), &id, &selected)
                            .err()
                            .map(|error| error.to_string()),
                        None => Some("app.le_stockage_local_des_preferences_est".to_owned()),
                    };
                    if let Some(error) = preference_error {
                        self.notify(
                            ToastKind::Info,
                            crate::locale::tf(
                                "app.installation_retiree_mais_le_choix_de",
                                &[("error", &(error).to_string())],
                            ),
                        );
                    } else {
                        self.notify(
                            ToastKind::Success,
                            crate::locale::tf(
                                "app.installation_secondaire_retiree_pour",
                                &[("n1", &(updated.name).to_string())],
                            ),
                        );
                    }
                }
                Err(error) => self.notify(
                    ToastKind::Error,
                    crate::locale::tf(
                        "app.impossible_de_retirer_cette_installation",
                        &[("error", &(error).to_string())],
                    ),
                ),
            },
            CoreMutationResult::PrimaryLocationUpdated { id, path, result } => match result {
                Ok(updated) => {
                    let previous_path =
                        self.selected_install_locations.get(&id).map(String::as_str);
                    let selected =
                        selected_install_after_primary_update(&updated, Some(&path), previous_path);
                    if let Some(index) = self.games.iter().position(|game| game.id == id) {
                        self.games[index] = updated.clone();
                        self.statuses[index] = status::status_for_installation(&updated, &selected);
                    }
                    self.selected_install_locations
                        .insert(id.clone(), selected.clone());
                    let preference_error = match self.media_store {
                        Some(store) => save_install_choice(store.root(), &id, &selected)
                            .err()
                            .map(|error| error.to_string()),
                        None => Some("app.le_stockage_local_des_preferences_est".to_owned()),
                    };
                    if let Some(error) = preference_error {
                        self.notify(
                            ToastKind::Info,
                            crate::locale::tf(
                                "app.installation_principale_mise_a_jour_mais",
                                &[("error", &(error).to_string())],
                            ),
                        );
                    } else {
                        self.notify(
                            ToastKind::Success,
                            crate::locale::tf(
                                "app.utilise_maintenant_cette_installation_comme_emplacement",
                                &[("n1", &(updated.name).to_string())],
                            ),
                        );
                    }
                }
                Err(error) => {
                    self.notify(
                        ToastKind::Error,
                        crate::locale::tf(
                            "app.impossible_de_definir_cette_installation_comme",
                            &[("error", &(error).to_string())],
                        ),
                    );
                }
            },
            CoreMutationResult::ExecutableUpdated { id, result } => match result {
                Ok(updated) => {
                    if let Some(index) = self.games.iter().position(|game| game.id == id) {
                        self.games[index] = updated;
                        let selected_path = self
                            .selected_install_locations
                            .get(&id)
                            .map(String::as_str)
                            .unwrap_or(&self.games[index].install_path);
                        self.statuses[index] =
                            status::status_for_installation(&self.games[index], selected_path);
                        self.executable_draft =
                            self.games[index].executable.clone().unwrap_or_default();
                    }
                    self.editing_executable = false;
                    self.executable_focused = false;
                    self.keyboard_focus = None;
                    self.notify(
                        ToastKind::Success,
                        "app.chemin_de_l_executable_enregistre_dans",
                    );
                }
                Err(error) => {
                    self.editing_executable = true;
                    self.executable_focused = true;
                    self.notify(
                        ToastKind::Error,
                        crate::locale::tf(
                            "app.impossible_d_enregistrer_l_executable",
                            &[("error", &(error).to_string())],
                        ),
                    );
                }
            },
        }
        self.render(false);
    }

    /// Applies a Core library response on the UI thread.
    fn poll_library_load(&mut self) {
        let result = match self
            .library_receiver
            .as_ref()
            .map(|receiver| receiver.try_recv())
        {
            Some(Ok(result)) => Some(result),
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                Some(Err("app.la_requete_de_bibliotheque_s_est".to_owned()))
            }
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => None,
        };
        if let Some(result) = result {
            let refreshing = self.library_refreshing;
            let silent_refresh = self.library_silent_refresh;
            self.library_receiver = None;
            self.library_loading = false;
            self.library_refreshing = false;
            self.library_silent_refresh = false;
            match result {
                Ok(games) => {
                    self.set_games(games);
                    self.core_error = None;
                    if refreshing && !silent_refresh {
                        self.notify(ToastKind::Success, "app.bibliotheque_actualisee");
                    }
                }
                Err(error) => {
                    self.core_error = Some(error.clone());
                    if refreshing && !silent_refresh {
                        self.notify(
                            ToastKind::Error,
                            crate::locale::tf(
                                "app.actualisation_impossible",
                                &[("error", &(error).to_string())],
                            ),
                        );
                    }
                }
            }
            self.render(false);
        }
    }

    /// Whether the current library contains ownership signals for personalization.
    fn has_recommendation_profile(&self) -> bool {
        has_recommendation_profile_for_games(&self.games)
    }

    /// Extracts local ownership signals without contacting Steam.
    fn recommendation_profile(&self) -> (Vec<String>, Vec<u64>, Vec<String>) {
        recommendation_profile_for_games(&self.games)
    }

    /// Replaces the library and recomputes every launch status once.
    fn set_games(&mut self, games: Vec<IpcGameEntry>) {
        self.st.lib_filter = library_filter_after_refresh(&self.games, self.st.lib_filter, &games);
        let previous_profile = recommendation_profile_for_games(&self.games);
        let next_profile = recommendation_profile_for_games(&games);
        let had_selected_game = self.selected_game.is_some();
        let selected_game =
            selected_game_index_after_refresh(&self.games, self.selected_game, &games);
        self.page =
            page_after_selected_game_refresh(self.page, had_selected_game, selected_game.is_some());
        let selected_game_was_removed =
            had_selected_game && selected_game.is_none() && self.page == Page::Library;
        self.games = games;
        self.selected_game = selected_game;
        if let Some(index) = self.selected_game {
            if !self.editing_executable {
                self.executable_draft = self.games[index].executable.clone().unwrap_or_default();
            }
        } else if selected_game_was_removed {
            self.editing_executable = false;
            self.executable_focused = false;
            self.keyboard_focus = None;
            self.start_page_fade();
            self.notify(ToastKind::Info, "app.ce_jeu_n_est_plus_present");
        }
        self.selected_install_locations
            .retain(|id, _| self.games.iter().any(|game| &game.id == id));
        for game in &self.games {
            let locations = known_install_locations(game);
            let selected_is_known =
                self.selected_install_locations
                    .get(&game.id)
                    .is_some_and(|selected| {
                        locations
                            .iter()
                            .any(|path| status::same_install_path(path, selected))
                    });
            if !selected_is_known {
                let selected = self
                    .media_store
                    .map(|store| load_install_choice(store.root(), game))
                    .unwrap_or_else(|| game.install_path.clone());
                self.selected_install_locations
                    .insert(game.id.clone(), selected);
            }
        }
        self.statuses = self
            .games
            .iter()
            .map(|game| {
                let selected = self
                    .selected_install_locations
                    .get(&game.id)
                    .map(String::as_str)
                    .unwrap_or(&game.install_path);
                status::status_for_installation(game, selected)
            })
            .collect();
        self.library_limit = self.library_limit.max(PAGE_SIZE);

        // Recommendations are derived from the complete local library. Refresh
        // them when that ownership profile changes instead of leaving stale cards
        // visible until the player manually searches again.
        if previous_profile != next_profile
            && self.page == Page::Store
            && self.store_query.trim().is_empty()
            && self.store_catalog_version.is_some()
        {
            if self.store_loading {
                self.store_refresh_pending = true;
            } else {
                self.start_store_task(false);
            }
        }
    }

    fn start_page_fade(&mut self) {
        self.page_fade = Some(Instant::now());
    }

    // ------------------------------------------------------------------ render
    /// Pre-renders the current page into a fresh image (no state is touched).
    /// Shows the startup sign-in prompt unless the user snoozed it.
    fn maybe_open_login_prompt(&mut self) {
        if self.account_tokens.is_none()
            && unix_now() >= self.desktop_settings.login_prompt_snooze_until
        {
            self.login_prompt_open = true;
        }
    }

    /// Everything the full-window account screen needs.
    fn account_view(&self) -> pages::AccountView<'_> {
        pages::AccountView {
            stage: if self.account_tokens.is_some()
                && self.account_stage != pages::AccountStage::RecoveryCodes
                && !(self.account_reset_from_settings
                    && self.account_stage == pages::AccountStage::ResetPassword)
            {
                pages::AccountStage::SignedIn
            } else {
                self.account_stage
            },
            email: &self.account_email,
            password: self.account_password.as_str(),
            confirmation: self.account_register_password_confirm.as_str(),
            proof: self.account_proof.as_str(),
            code: self.account_code.as_str(),
            password_visible: self.account_password_visible,
            registration_step: self.account_register_step,
            register_display_name: &self.account_register_display_name,
            register_first_name: &self.account_register_first_name,
            register_last_name: &self.account_register_last_name,
            register_age_band: &self.account_register_age_band,
            register_handle: &self.account_register_handle,
            handle_available: self.account_register_handle_available,
            handle_suggestions: &self.account_register_handle_suggestions,
            password_confirmation_present: !self.account_register_password_confirm.is_empty(),
            passwords_match: if self.account_password.is_empty()
                || self.account_register_password_confirm.is_empty()
            {
                None
            } else {
                Some(
                    self.account_password.as_str()
                        == self.account_register_password_confirm.as_str(),
                )
            },
            password_present: !self.account_password.is_empty(),
            proof_present: !self.account_proof.is_empty(),

            focused: self.account_input,
            totp_uri: self
                .account_totp
                .as_ref()
                .map(|totp| totp.otpauth_uri.as_str()),
            onboarding_available: self
                .account_onboarding
                .as_ref()
                .is_some_and(|onboarding| onboarding.expires_at_unix > unix_now()),
            status: self.account_status.as_deref(),
            error: self.account_error.as_deref(),
            loading: self.account_loading,
            factors: &self.account_factors,
            passkeys: &self.account_passkeys,
            selected_factor: self.account_selected_factor,
            remember_me: self.account_remember_me,
            sessions: &self.account_sessions,
            social_profile: self.account_social_profile.as_ref(),
            social_handle: &self.account_social_handle,
            social_bio: &self.account_social_bio,
            friend_handle: &self.account_friend_handle,
            friends: &self.account_friends,
            friend_requests: &self.account_friend_requests,
            family_members: &self.account_family_members,
            profile_visibility: &self.account_profile_visibility,
            activity_visibility: &self.account_activity_visibility,
            show_presence: self.account_show_presence,
            show_game_activity: self.account_show_game_activity,
            mfa_fresh: unix_now() < self.account_mfa_fresh_until_unix,
            recovery_available: self
                .account_challenge
                .as_ref()
                .is_some_and(|challenge| challenge.recovery_challenge.is_some()),
            passkey_available: self
                .account_challenge
                .as_ref()
                .is_some_and(|challenge| challenge.passkey_available),
            recovery_codes: self
                .account_recovery_codes
                .as_ref()
                .map_or(&[][..], |codes| codes.codes.as_slice()),
            avatar: self.account_avatar_texture.as_ref(),
            banner: self.account_banner_texture.as_ref(),
            now: unix_now(),
        }
    }

    fn account_summary(&self) -> pages::account_ui::AccountSummary<'_> {
        pages::account_ui::AccountSummary {
            signed_in: self.account_tokens.is_some(),
            email: &self.account_email,
            profile: self.account_social_profile.as_ref(),
        }
    }

    /// Hides the startup prompt, remembering the "ne plus me demander" choice.
    fn dismiss_login_prompt(&mut self) {
        if self.login_prompt_dont_ask {
            let days = pages::account_ui::SNOOZE_DAYS[self.login_prompt_snooze_index % 4];
            self.desktop_settings.login_prompt_snooze_until = if days == 0 {
                i64::MAX
            } else {
                unix_now().saturating_add(days * 86_400)
            };
            self.persist_desktop_settings();
        }
        self.login_prompt_open = false;
        self.keyboard_focus = None;
    }

    fn paint(&self, buf_h: u32) -> (Vec<Hit>, Framebuffer, i32) {
        let lay = self.lay;
        let t_alloc = Instant::now();
        let mut p = Painter::new(self.win_w as u32, buf_h, self.fonts)
            .with_scale(lay.scale)
            .with_accent(self.desktop_settings.accent_color)
            .with_locale(self.desktop_settings.locale)
            .with_covers(&*self.covers);
        let alloc_ms = t_alloc.elapsed().as_secs_f64() * 1000.0;
        let t_side = Instant::now();
        let info = SidebarInfo {
            core_ok: self.core_error.is_none() && !self.library_loading,
            core_loading: self.library_loading,
            core_refreshing: self.library_refreshing,
            game_count: self.games.len(),
            account_signed_in: self.account_tokens.is_some(),
            account_avatar: self.account_avatar_texture.as_ref(),
            account_initials: self.account_summary().initials(),
            account_name: if self.account_tokens.is_some() {
                self.account_summary().name()
            } else {
                "app.se_connecter".to_owned()
            },
            account_sub: match (self.account_tokens.is_some(), &self.account_social_profile) {
                (true, Some(profile)) => format!("@{}", profile.handle),
                (true, None) => self.account_email.clone(),
                (false, _) => "app.compte_amethys".to_owned(),
            },
            account_menu_open: self.account_menu_open,
        };
        let active = match self.page {
            Page::Store => Active::Store,
            Page::Library | Page::Product => Active::Library,
            Page::StoreProduct => Active::Store,
            Page::Settings => Active::Settings,
            Page::Profile | Page::ProfileOther | Page::ProfileEdit | Page::Account => {
                Active::Account
            }
        };
        if self.page != Page::Account {
            pages::sidebar(&mut p, &lay, active, &info);
        }
        let side_ms = t_side.elapsed().as_secs_f64() * 1000.0;
        let t_page = Instant::now();
        let h = match self.page {
            Page::Account => pages::account_page(&mut p, &lay, &self.account_view()),
            Page::ProfileEdit => pages::profile_edit_page(&mut p, &lay, &self.account_view()),
            Page::ProfileOther => pages::account_ui::other_profile(
                &mut p,
                &lay,
                &pages::account_ui::OtherProfileView {
                    now: unix_now(),
                    handle: &self.viewed_handle,
                    state: &self.viewed_profile,
                    signed_in: self.account_tokens.is_some(),
                    is_friend: self
                        .account_friends
                        .iter()
                        .any(|f| f.handle.eq_ignore_ascii_case(&self.viewed_handle)),
                },
            ),
            Page::Profile => pages::account_ui::profile(
                &mut p,
                &lay,
                &pages::account_ui::ProfileView {
                    now: unix_now(),
                    gaming: self.account_gaming.as_ref(),
                    account: self.account_summary(),
                    avatar: self.account_avatar_texture.as_ref(),
                    banner: self.account_banner_texture.as_ref(),
                    game_count: self.games.len(),
                    game_names: self
                        .games
                        .iter()
                        .take(12)
                        .map(|g| g.name.as_str())
                        .collect(),
                    friends: &self.account_friends,
                },
            ),
            Page::StoreProduct => pages::store_product(
                &mut p,
                &lay,
                self.store_detail.as_ref(),
                self.store_loading,
                self.store_error.as_deref(),
                self.desktop_settings.locale,
                pages::PricePreferences {
                    currency: &self.desktop_settings.currency,
                    country: &self.desktop_settings.pricing_country,
                },
            ),
            Page::Store => pages::store(
                &mut p,
                &lay,
                &pages::StoreView {
                    query: &self.store_query,
                    focused: self.store_search_focused,
                    results: &self.store_results,
                    result_limit: self.store_result_limit,
                    genre_filter: self.store_genre_filter,
                    sort_by_name: self.store_sort_by_name,
                    recommended: self.store_query.trim().is_empty()
                        && self.store_genre_filter == 0
                        && !self.store_sort_by_name
                        && !self.store_recommendations_fallback
                        && self.has_recommendation_profile(),
                    loading: self.store_loading,
                    catalog_version: self.store_catalog_version.as_deref(),
                    game_count: self.store_game_count,
                    offline: self.store_offline,
                    error: self.store_error.as_deref(),
                    detail: self.store_detail.as_ref(),
                    locale: self.desktop_settings.locale,
                    currency: &self.desktop_settings.currency,
                    country: &self.desktop_settings.pricing_country,
                },
            ),
            Page::Library => pages::library(
                &mut p,
                &lay,
                &LibraryView {
                    games: &self.games,
                    statuses: &self.statuses,
                    selected_install_paths: &self.selected_install_locations,
                    detected: &self.detected_games,
                    scanning: self.scan_in_progress,
                    loading: self.library_loading,
                    refreshing: self.library_refreshing,
                    mutating: self.mutation_in_progress,
                    progress: self.scan_progress.as_ref(),
                    scan_found: self.scan_found,
                    filter: self.st.lib_filter,
                    status_filter: self.library_status_filter,
                    sort: self.library_sort,
                    query: &self.search_query,
                    search_focused: self.search_focused,
                    core_error: self.core_error.as_deref(),
                    limit: self.library_limit,
                },
            ),
            Page::Product => {
                let index = self.selected_game.unwrap_or(usize::MAX);
                pages::game_detail(
                    &mut p,
                    &lay,
                    &DetailView {
                        game: self.games.get(index),
                        index,
                        status: self.games.get(index).map(|game| {
                            let mut launch_entry = game.clone();
                            if let Some(path) = self.selected_install_locations.get(&game.id) {
                                launch_entry.install_path = path.clone();
                            }
                            status::status_of(&launch_entry)
                        }),
                        selected_install_path: self.games.get(index).and_then(|game| {
                            self.selected_install_locations
                                .get(&game.id)
                                .map(String::as_str)
                                .or(Some(game.install_path.as_str()))
                        }),
                        executable_draft: &self.executable_draft,
                        editing_executable: self.editing_executable,
                    },
                )
            }
            Page::Settings => pages::settings(
                &mut p,
                &lay,
                &SettingsView {
                    selected_category: self.settings_category,
                    library_sort: self.library_sort,
                    startup_page: self.desktop_settings.startup_page,
                    close_after_launch: self.desktop_settings.close_after_launch,
                    keep_agent_running_on_close: self.desktop_settings.keep_agent_running_on_close,
                    confirm_before_remove: self.desktop_settings.confirm_before_remove,
                    notifications_enabled: self.desktop_settings.notifications_enabled,
                    accent_color: self.desktop_settings.accent_color,
                    accent_hex: self.accent_hex_draft.clone(),
                    accent_hex_focused: self.accent_hex_focused,
                    custom_colors: self.desktop_settings.custom_colors,
                    custom_color_count: self.desktop_settings.custom_color_count,
                    language_locale: self.desktop_settings.locale,
                    currency_index: crate::locale::currency_option_index(
                        &self.desktop_settings.currency,
                    )
                    .unwrap_or(0),
                    language_menu_open: self.language_menu_open,
                    currency_menu_open: self.currency_menu_open,
                    update_status: self.update_status.clone(),
                    update_version: self.update_version.clone(),
                    update_busy: self.update_busy,
                    update_available: self.update_manifest.is_some(),
                    update_downloaded: self.update_downloaded,
                },
                &self.account_view(),
            ),
        };
        let remove_dialog_open =
            self.pending_remove.is_some() || self.pending_remove_location.is_some();
        let page_offset = (self.scroll.offset() as f32 / lay.scale).round() as i32;
        if !remove_dialog_open
            && !self.login_prompt_open
            && self.page != Page::Account
            && self.account_menu_open
        {
            pages::account_ui::account_menu(&mut p, &lay, &self.account_summary(), page_offset);
        }
        let friends_ui = self.account_tokens.is_some()
            && self.page != Page::Account
            && !remove_dialog_open
            && !self.login_prompt_open;
        if friends_ui {
            if self.friends_panel_open {
                pages::friends_drawer(
                    &mut p,
                    &lay,
                    &self.account_view(),
                    page_offset,
                    self.friends_add_open,
                );
            } else {
                pages::friends_button_hit(&mut p, &lay);
            }
        }
        if self.login_prompt_open && !remove_dialog_open {
            // Real blur of what is behind the dialog: sidebar (fixed rows) and page (scrolled rows).
            let side = self.side_px();
            let off = self.scroll.offset() as i32;
            let (w, hgt) = (self.win_w, self.win_h);
            let radius = ((7.0 * lay.scale).round() as i32).max(3);
            gfx::fb_box_blur(&mut p.fb, 0, 0, side, hgt, radius);
            gfx::fb_box_blur(&mut p.fb, side, off, w - side, hgt, radius);
            p.hits.clear();
            pages::account_ui::login_prompt(
                &mut p,
                &lay,
                &pages::account_ui::LoginPromptView {
                    dont_ask: self.login_prompt_dont_ask,
                    snooze_index: self.login_prompt_snooze_index,
                },
                page_offset,
            );
        }
        if let Some(index) = self.pending_remove {
            p.hits.clear();
            let name = self
                .games
                .get(index)
                .map_or("app.ce_jeu", |game| game.name.as_str());
            pages::remove_dialog(
                &mut p,
                &lay,
                name,
                (self.scroll.offset() as f32 / lay.scale).round() as i32,
            );
        } else if let Some((_, name, path)) = &self.pending_remove_location {
            p.hits.clear();
            pages::remove_secondary_location_dialog(
                &mut p,
                &lay,
                name,
                path,
                (self.scroll.offset() as f32 / lay.scale).round() as i32,
            );
        }
        if std::env::var_os("AMETHYS_TIMING").is_some() {
            eprintln!(
                "  paint {:?}: buffer {}x{} alloc {:.1} ms, sidebar {:.1} ms, page {:.1} ms",
                self.page,
                self.win_w,
                buf_h,
                alloc_ms,
                side_ms,
                t_page.elapsed().as_secs_f64() * 1000.0
            );
        }
        (p.hits, p.fb, h.max(lay.h))
    }

    /// Updates only the store search field; artwork/cards stay in the cached framebuffer.
    fn redraw_store_search_only(&mut self) {
        let old = std::mem::replace(
            &mut self.content,
            Framebuffer::new(1, 1, gfx::BG).expect("temporary framebuffer"),
        );
        let mut painter = Painter::from_framebuffer(old, self.fonts)
            .with_scale(self.lay.scale)
            .with_accent(self.desktop_settings.accent_color)
            .with_locale(self.desktop_settings.locale);
        pages::redraw_store_search(
            &mut painter,
            &self.lay,
            &self.store_query,
            self.store_search_focused,
        );
        self.hits.retain(|hit| {
            !matches!(
                hit.action,
                Action::FocusStoreSearch | Action::ClearStoreSearch
            )
        });
        self.hits.append(&mut painter.hits);
        self.content = painter.fb;
    }

    /// Re-draws the current page (sidebar, content, hit regions).
    fn render(&mut self, reset_scroll: bool) {
        let t0 = Instant::now();
        // Preserve focus by action identity, not by its old vector index: a
        // filter, search result update, or responsive reflow can reorder hits.
        let focused_action = self
            .keyboard_focus
            .and_then(|index| self.hits.get(index))
            .map(|hit| hit.action);
        let mut buf_h =
            ((self.page_h.max(self.win_h) + 600) as u32).clamp(self.win_h as u32, 30_000);
        let (hits, fb, physical_h) = loop {
            let (hits, fb, logical_h) = self.paint(buf_h);
            // Page functions return logical coordinates, while the framebuffer
            // and scroll viewport use physical pixels. Convert before checking
            // clipping or setting the scroll extent, especially on 1440p/4K.
            let physical_h = logical_height_to_physical(logical_h, self.lay.scale);
            if physical_h.saturating_add(8) > buf_h && buf_h < 30_000 {
                buf_h = physical_h.saturating_add(600).min(30_000);
                continue;
            }
            // `buf_h` deliberately includes spare drawing room so page painters can
            // grow without reallocating in the common case. Do not expose that spare
            // room as scrollable content: otherwise short pages show a large blank tail.
            let fb = trim_framebuffer_height(fb, physical_h);
            break (hits, fb, physical_h as i32);
        };
        self.hits = hits;
        self.settings_nav_dy = 0;
        self.content = fb;
        self.keyboard_focus =
            focused_action.and_then(|action| focus_index_for_action(&self.hits, action));
        // Keep keyboard focus inside the modal and make the safe action the
        // default. Enter therefore dismisses the dialog instead of deleting.
        if (self.pending_remove.is_some() || self.pending_remove_location.is_some())
            && self.keyboard_focus.is_none()
        {
            self.keyboard_focus = self.hits.iter().position(|hit| {
                matches!(
                    hit.action,
                    Action::CancelRemoveGame | Action::CancelRemoveSecondaryLocation
                )
            });
        }
        self.page_h = physical_h;
        self.scroll.set_content_extent(physical_h as u32);
        let max = self.scroll.max_offset() as f32;
        if reset_scroll {
            self.scroll_pos = 0.0;
            self.scroll_target = 0.0;
        } else {
            self.scroll_pos = self.scroll_pos.clamp(0.0, max);
            self.scroll_target = self.scroll_target.clamp(0.0, max);
        }
        self.scroll.set_offset(self.scroll_pos.round() as u32);
        if self
            .keyboard_focus
            .is_some_and(|index| index >= self.hits.len())
        {
            self.keyboard_focus = None;
        }
        self.inter.clear();
        self.page_ms = t0.elapsed().as_secs_f64() * 1000.0;
    }

    /// Adapts the layout to a new window size.
    fn resize(&mut self, width: i32, height: i32) {
        self.win_w = width.max(MIN_W as i32);
        self.win_h = height.max(MIN_H as i32);
        self.lay = Layout::new(self.win_w, self.win_h);
        self.scroll = ScrollViewport::new(
            Rect::new(
                self.side_px() as u32,
                0,
                (self.win_w - self.side_px()).max(1) as u32,
                self.win_h as u32,
            ),
            LayoutDirection::Vertical,
            self.win_h as u32,
        );
        self.fades.clear();
        self.render(false);
    }

    // ------------------------------------------------------------------ actions
    fn side_px(&self) -> i32 {
        (self.lay.side_w as f32 * self.lay.scale).round() as i32
    }

    fn selected_artwork(&self) -> Option<(String, String)> {
        self.selected_game
            .and_then(|index| self.games.get(index))
            .map(|game| {
                (
                    game.catalogue_game_id
                        .as_deref()
                        .unwrap_or(&game.id)
                        .to_owned(),
                    game.name.clone(),
                )
            })
    }

    fn choose_profile_asset(&mut self, kind: crate::account_client::ProfileAssetKind) {
        let Some(access_token) = self
            .account_tokens
            .as_ref()
            .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
        else {
            self.account_error = Some("app.connecte_toi_pour_modifier_ton_profil".to_owned());
            return;
        };
        match crate::file_dialog::pick_image() {
            Ok(Some(path)) => {
                self.start_account_task(AccountTask::UploadProfileAsset {
                    access_token,
                    kind,
                    path,
                });
            }
            Ok(None) => {}
            Err(error) => self.account_error = Some(error),
        }
    }

    fn apply(&mut self, action: Action) {
        // Reject account mutations before they take passwords, proofs or MFA
        // codes out of the UI buffers. The worker receiver remains the source
        // of truth; controls can be retried once the active operation completes.
        if self.account_loading
            && matches!(
                action,
                Action::FocusAccountEmail
                    | Action::FocusAccountPassword
                    | Action::FocusAccountPasswordConfirm
                    | Action::FocusRegisterDisplayName
                    | Action::FocusRegisterFirstName
                    | Action::FocusRegisterLastName
                    | Action::FocusRegisterHandle
                    | Action::FocusAccountProof
                    | Action::FocusAccountCode
                    | Action::FocusSocialHandle
                    | Action::FocusSocialBio
                    | Action::FocusFriendHandle
                    | Action::AccountSaveSocialProfile
                    | Action::AccountUploadAvatar
                    | Action::AccountUploadBanner
                    | Action::AccountDeleteAvatar
                    | Action::AccountDeleteBanner
                    | Action::AccountRequestFriend
                    | Action::AccountAcceptFriendRequest(_)
                    | Action::AccountDeclineFriendRequest(_)
                    | Action::AccountCancelFriendRequest(_)
                    | Action::AccountRemoveFriend(_)
                    | Action::AccountBlockFriend(_)
                    | Action::AccountExportData
                    | Action::AccountCreateFamily
                    | Action::AccountInviteFamilyChild
                    | Action::AccountAcceptFamilyInvitation(_)
                    | Action::AccountDeclineFamilyInvitation(_)
                    | Action::AccountRemoveFamilyChild(_)
                    | Action::ToggleFamilyChildPolicy(_, _)
                    | Action::SetFamilyChildAgeCategory(_, _)
                    | Action::SetSocialProfileVisibility(_)
                    | Action::SetSocialActivityVisibility(_)
                    | Action::ToggleSocialPresence
                    | Action::ToggleSocialGameActivity
                    | Action::AccountChangePassword
                    | Action::AccountSwitchLogin
                    | Action::AccountSwitchRegistration
                    | Action::AccountRegisterNext
                    | Action::AccountRegisterBack
                    | Action::AccountCheckHandle
                    | Action::AccountUseHandleSuggestion(_)
                    | Action::AccountToggleRemember
                    | Action::AccountSubmitLogin
                    | Action::AccountSubmitRegistration
                    | Action::AccountVerifyEmail
                    | Action::AccountResendVerification
                    | Action::AccountBeginTotp
                    | Action::AccountRecoverTotp
                    | Action::AccountCopyTotpUri
                    | Action::AccountConfirmTotp
                    | Action::AccountSubmitTotpLogin
                    | Action::AccountReauthenticate
                    | Action::AccountRevokeSession(_)
                    | Action::AccountRevokePasskey(_)
                    | Action::AccountAddPasskey
                    | Action::AccountUsePasskey
                    | Action::AccountBeginPasskey
                    | Action::AccountRevokeOthers
                    | Action::AccountSendOwnResetLink
                    | Action::AccountLogout
                    | Action::AccountUseRecoveryCode
                    | Action::AccountSubmitRecoveryLogin
                    | Action::AccountBackToTotp
                    | Action::AccountForgotPassword
                    | Action::AccountSendReset
                    | Action::AccountConfirmReset
                    | Action::AccountCopyRecoveryCodes
                    | Action::AccountFinishRecoveryCodes
                    | Action::ViewTypedProfile
            )
        {
            self.account_error = Some("app.une_operation_de_compte_est_deja".to_owned());
            self.render(false);
            return;
        }
        if !matches!(
            action,
            Action::FocusAccountEmail
                | Action::FocusAccountPassword
                | Action::FocusAccountPasswordConfirm
                | Action::AccountTogglePasswordVisibility
                | Action::FocusAccountProof
                | Action::FocusAccountCode
                | Action::FocusSocialHandle
                | Action::FocusSocialBio
                | Action::FocusFriendHandle
        ) {
            self.account_input = None;
        }
        if !matches!(action, Action::FocusLibrarySearch) {
            self.search_focused = false;
        }
        if !matches!(action, Action::FocusStoreSearch) {
            self.store_search_focused = false;
        }
        if !matches!(action, Action::FocusAccentHex) && self.accent_hex_focused {
            self.accent_hex_draft = format!("{:06X}", self.desktop_settings.accent_color);
            self.accent_hex_focused = false;
        }
        if !matches!(
            action,
            Action::EditExecutable | Action::SaveExecutable | Action::CancelExecutableEdit
        ) {
            self.editing_executable = false;
            self.executable_focused = false;
        }
        match action {
            Action::CheckForUpdates => {
                self.start_update_check();
                self.render(false);
            }
            Action::OpenUpdateNotes => {
                if let Some(manifest) = &self.update_manifest {
                    if let Err(error) = open_external_url(&manifest.release_notes_url) {
                        self.update_status = crate::locale::tf(
                            "app.impossible_d_ouvrir_les_notes_de",
                            &[("error", &(error).to_string())],
                        );
                        self.render(false);
                    }
                }
            }
            Action::DownloadUpdate => {
                self.start_update_download();
                self.render(false);
            }
            Action::InstallUpdate => {
                if let (Some(path), Some(version)) = (
                    self.update_download.clone(),
                    self.update_manifest
                        .as_ref()
                        .map(|manifest| manifest.version.clone()),
                ) {
                    match crate::update_service::launch_installer(&path, &version) {
                        Ok(true) => {
                            self.force_stop_agent_on_close = true;
                            self.quit_requested = true;
                        }
                        Ok(false) => {
                            self.update_status = "app.le_paquet_debian_a_ete_ouvert".to_owned();
                            self.render(false);
                        }
                        Err(error) => {
                            self.update_status = crate::locale::tf(
                                "app.installation_impossible",
                                &[("error", &(error).to_string())],
                            );
                            self.render(false);
                        }
                    }
                }
            }
            Action::ToggleAccountMenu => {
                self.keyboard_focus = None;
                if self.account_tokens.is_some() {
                    // A signed-in user's account control is a direct shortcut to
                    // their profile, not an extra dropdown step.
                    self.account_menu_open = false;
                    self.apply(Action::Go(Page::Profile));
                } else {
                    self.account_menu_open = !self.account_menu_open;
                    self.render(false);
                }
            }
            Action::ToggleFriendsPanel => {
                self.keyboard_focus = None;
                self.friends_panel_open = !self.friends_panel_open;
                self.friends_add_open = false;
                self.render(false);
            }
            Action::CloseAccountMenu => {
                self.account_menu_open = false;
                self.render(false);
            }
            Action::OpenAccountSettings => {
                self.account_menu_open = false;
                self.settings_category = 3;
                self.apply(Action::Go(Page::Settings));
            }
            Action::CloseAccountWindow => {
                self.account_input = None;
                let back = self.account_return_page;
                self.apply(Action::Go(back));
            }
            Action::LoginPromptSignIn | Action::LoginPromptRegister => {
                self.dismiss_login_prompt();
                self.account_menu_open = false;
                let stage = if action == Action::LoginPromptRegister {
                    pages::AccountStage::Register
                } else {
                    pages::AccountStage::Login
                };
                self.open_account_window(Some(stage));
            }
            Action::LoginPromptLater => {
                self.dismiss_login_prompt();
                self.render(false);
            }
            Action::LoginPromptToggleSnooze => {
                self.login_prompt_dont_ask = !self.login_prompt_dont_ask;
                self.render(false);
            }
            Action::LoginPromptCycleSnooze => {
                self.login_prompt_snooze_index = (self.login_prompt_snooze_index + 1) % 4;
                self.render(false);
            }
            Action::Go(page) => {
                if page != Page::Account && self.account_reset_from_settings {
                    self.account_reset_from_settings = false;
                    self.account_stage = pages::AccountStage::SignedIn;
                }
                self.account_menu_open = false;
                self.friends_panel_open = false;
                self.friends_add_open = false;
                self.page = page;
                self.store_search_focused = false;
                if let Some(synchronize) = store_navigation_refresh_action(
                    page == Page::Store,
                    self.store_loading,
                    self.store_refresh_pending,
                    self.store_catalog_version.is_some(),
                ) {
                    self.start_store_task(synchronize);
                }
                if page == Page::Library {
                    self.selected_game = None;
                }
                if page == Page::Profile && !self.account_social_handle.is_empty() {
                    if let Some(access_token) = self
                        .account_tokens
                        .as_ref()
                        .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                    {
                        let handle = self.account_social_handle.clone();
                        self.start_account_task(AccountTask::LoadGaming {
                            access_token,
                            handle,
                        });
                    }
                }
                self.keyboard_focus = None;
                self.start_page_fade();
                self.render(true);
            }
            Action::FocusStoreSearch => {
                self.store_search_focused = true;
                self.search_focused = false;
                self.keyboard_focus = focus_index_for_action(&self.hits, Action::FocusStoreSearch);
                self.render(false);
            }
            Action::ClearStoreSearch => {
                self.store_query.clear();
                self.store_result_limit = PAGE_SIZE;
                self.store_results.clear();
                if self.store_loading {
                    self.store_refresh_pending = true;
                    self.render(false);
                } else {
                    self.start_store_task(false);
                }
            }
            Action::SetStoreGenre(index) => {
                let selected = index.min(pages::STORE_GENRE_FILTERS.len());
                if self.store_genre_filter != selected {
                    self.store_genre_filter = selected;
                    self.store_result_limit = PAGE_SIZE;
                    self.store_results.clear();
                    if self.store_loading {
                        self.store_refresh_pending = true;
                    } else {
                        self.start_store_task(false);
                    }
                }
            }
            Action::ToggleStoreSort => {
                self.store_sort_by_name = !self.store_sort_by_name;
                self.store_result_limit = PAGE_SIZE;
                self.store_results.clear();
                if self.store_loading {
                    self.store_refresh_pending = true;
                } else {
                    self.start_store_task(false);
                }
            }
            Action::ClearStoreFilters => {
                if self.store_genre_filter != 0 || self.store_sort_by_name {
                    self.store_genre_filter = 0;
                    self.store_sort_by_name = false;
                    self.store_result_limit = PAGE_SIZE;
                    self.store_results.clear();
                    if self.store_loading {
                        self.store_refresh_pending = true;
                    } else {
                        self.start_store_task(false);
                    }
                }
            }
            Action::SearchStore => {
                self.store_result_limit = PAGE_SIZE;
                self.store_results.clear();
                self.start_store_task(false);
            }
            Action::ShowMoreStore => {
                if !self.store_loading
                    && self.store_result_limit < 500
                    && self.store_results.len() >= self.store_result_limit
                {
                    self.store_result_limit = (self.store_result_limit + PAGE_SIZE).min(500);
                    self.start_store_task(false);
                }
            }
            Action::SyncMasterCatalog => self.start_store_task(true),
            Action::OpenCatalogStore(index) => {
                if let Some(url) = self
                    .store_detail
                    .as_ref()
                    .and_then(|detail| detail.stores.get(index))
                    .and_then(|store| store.url.as_deref())
                {
                    if let Err(error) = open_external_url(url) {
                        self.notify(
                            ToastKind::Error,
                            crate::locale::tf(
                                "app.impossible_d_ouvrir_la_boutique",
                                &[("error", &(error).to_string())],
                            ),
                        );
                    }
                }
                self.render(false);
            }
            Action::OpenCatalogDetailPromotion(index) => {
                let url = self
                    .store_detail
                    .as_ref()
                    .and_then(|detail| detail.promotions.get(index))
                    .map(|promotion| promotion.source_url.as_str());
                match url {
                    Some(url) => {
                        if let Err(error) = open_external_url(url) {
                            self.notify(
                                ToastKind::Error,
                                crate::locale::tf(
                                    "app.impossible_d_ouvrir_l_offre_officielle",
                                    &[("error", &(error).to_string())],
                                ),
                            );
                        }
                    }
                    None => self.notify(ToastKind::Info, "app.cette_offre_n_est_plus_disponible"),
                }
                self.render(false);
            }
            Action::SelectCatalogGame(amethys_id) => {
                // A product selection takes priority over an in-flight search
                // or pagination request. Replacing the receiver discards its
                // eventual response without blocking navigation.
                let (sender, receiver) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let result = crate::core_client::get_master_catalog_game(amethys_id);
                    let _ = sender.send(StoreTaskResult::Detail(result.map(Box::new)));
                });
                self.store_receiver = Some(receiver);
                self.store_loading = true;
                self.store_error = None;
                self.store_detail = None;
                self.page = Page::StoreProduct;
                self.keyboard_focus = None;
                self.start_page_fade();
                self.render(true);
            }
            Action::BackToStore => {
                self.page = Page::Store;
                self.keyboard_focus = None;
                self.start_page_fade();
                if self.store_refresh_pending {
                    self.start_store_task(false);
                } else {
                    self.render(true);
                }
            }
            Action::SelectGame(index) => {
                if let Some(game) = self.games.get(index) {
                    self.executable_draft = game.executable.clone().unwrap_or_default();
                    self.selected_game = Some(index);
                    self.page = Page::Product;
                    self.keyboard_focus = None;
                    self.start_page_fade();
                    self.render(true);
                }
            }
            Action::LibFilter(i) => {
                self.st.lib_filter = i;
                self.library_limit = PAGE_SIZE;
                self.render(false);
            }
            Action::LibStatusFilter(i) => {
                self.library_status_filter = i.min(4);
                self.library_limit = PAGE_SIZE;
                if let Some(store) = self.media_store {
                    let path = store.root().join(DESKTOP_PREFERENCES_FILE);
                    if let Err(error) = save_library_preferences(
                        &path,
                        self.library_sort,
                        self.library_status_filter,
                    ) {
                        self.notify(
                            ToastKind::Error,
                            crate::locale::tf(
                                "app.filtre_de_disponibilite_non_enregistre",
                                &[("error", &(error).to_string())],
                            ),
                        );
                    }
                } else {
                    self.notify(
                        ToastKind::Error,
                        "app.stockage_des_preferences_indisponible_le_filtre",
                    );
                }
                self.render(false);
            }
            Action::ToggleLanguageMenu => {
                self.language_menu_open = !self.language_menu_open;
                if self.language_menu_open {
                    self.currency_menu_open = false;
                }
                self.render(false);
            }
            Action::SetLanguage(index) => {
                if crate::locale::language_options()
                    .iter()
                    .any(|(locale_index, _)| *locale_index == index)
                {
                    self.desktop_settings.locale = index;
                    self.desktop_settings.pricing_country =
                        crate::locale::pricing_country_for_preferences(
                            self.desktop_settings.locale,
                            &self.desktop_settings.currency,
                        );
                    crate::locale::reload_translations();
                    if !self.persist_desktop_settings() {
                        // A failed save restores the previous durable settings.
                        // Reload its language too, so rendered copy matches state.
                        crate::locale::reload_translations();
                    }
                }
                if let Some(tokens) = self.account_tokens.as_ref() {
                    if self.account_receiver.is_none() {
                        self.start_account_task(AccountTask::SyncAccountLocale {
                            access_token: Zeroizing::new(tokens.access_token.clone()),
                            locale: crate::locale::locale(self.desktop_settings.locale)
                                .tag
                                .clone(),
                        });
                    }
                }
                self.language_menu_open = false;
                self.render(false);
            }
            Action::ToggleCurrencyMenu => {
                self.currency_menu_open = !self.currency_menu_open;
                if self.currency_menu_open {
                    self.language_menu_open = false;
                }
                self.render(false);
            }
            Action::SetCurrency(index) => {
                if let Some(currency) = crate::locale::currency_options().get(index) {
                    self.desktop_settings.currency = currency.clone();
                    self.desktop_settings.pricing_country =
                        crate::locale::pricing_country_for_preferences(
                            self.desktop_settings.locale,
                            &self.desktop_settings.currency,
                        );
                    self.persist_desktop_settings();
                }
                self.currency_menu_open = false;
                self.render(false);
            }
            Action::SetStartupPage(page) => {
                self.desktop_settings.startup_page = page.min(1);
                self.persist_desktop_settings();
                self.render(false);
            }
            Action::FocusAccountEmail => {
                self.account_input = Some(pages::AccountField::Email);
                self.render(false);
            }
            Action::FocusAccountPassword => {
                self.account_input = Some(pages::AccountField::Password);
                self.render(false);
            }
            Action::FocusAccountPasswordConfirm => {
                self.account_input = Some(pages::AccountField::PasswordConfirm);
                self.render(false);
            }
            Action::FocusRegisterDisplayName => {
                self.account_input = Some(pages::AccountField::RegisterDisplayName);
                self.render(false);
            }
            Action::FocusRegisterFirstName => {
                self.account_input = Some(pages::AccountField::RegisterFirstName);
                self.render(false);
            }
            Action::FocusRegisterLastName => {
                self.account_input = Some(pages::AccountField::RegisterLastName);
                self.render(false);
            }
            Action::CycleRegisterAgeBand => {
                self.account_register_age_band = match self.account_register_age_band.as_str() {
                    "under_13" => "13_15",
                    "13_15" => "16_17",
                    "16_17" => "18_plus",
                    _ => "under_13",
                }
                .to_owned();
                self.render(false);
            }
            Action::FocusRegisterHandle => {
                self.account_register_handle_touched = true;
                self.account_input = Some(pages::AccountField::RegisterHandle);
                self.render(false);
            }
            Action::FocusAccountProof => {
                self.account_input = Some(pages::AccountField::Proof);
                self.render(false);
            }
            Action::FocusAccountCode => {
                self.account_input = Some(pages::AccountField::Code);
                self.render(false);
            }
            Action::FocusSocialHandle => {
                self.account_input = Some(pages::AccountField::SocialHandle);
                self.render(false);
            }
            Action::FocusSocialBio => {
                self.account_input = Some(pages::AccountField::SocialBio);
                self.render(false);
            }
            Action::BlockPointer => {}
            Action::ToggleFriendsAdd => {
                self.friends_add_open = !self.friends_add_open;
                self.account_input = self
                    .friends_add_open
                    .then_some(pages::AccountField::FriendHandle);
                self.render(false);
            }
            Action::FocusFriendHandle => {
                self.account_input = Some(pages::AccountField::FriendHandle);
                self.render(false);
            }
            Action::AccountUploadAvatar => {
                self.choose_profile_asset(crate::account_client::ProfileAssetKind::Avatar);
                self.render(false);
            }
            Action::AccountUploadBanner => {
                self.choose_profile_asset(crate::account_client::ProfileAssetKind::Banner);
                self.render(false);
            }
            Action::AccountDeleteAvatar | Action::AccountDeleteBanner => {
                let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                else {
                    self.account_error =
                        Some("app.connecte_toi_pour_modifier_ton_profil".to_owned());
                    self.render(false);
                    return;
                };
                let kind = if matches!(action, Action::AccountDeleteAvatar) {
                    crate::account_client::ProfileAssetKind::Avatar
                } else {
                    crate::account_client::ProfileAssetKind::Banner
                };
                self.start_account_task(AccountTask::DeleteProfileAsset { access_token, kind });
                self.render(false);
            }
            Action::AccountSaveSocialProfile => {
                let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                else {
                    self.account_error =
                        Some("app.connecte_toi_pour_modifier_ton_profil".to_owned());
                    self.render(false);
                    return;
                };
                if self.account_social_handle.trim().len() < 3 {
                    self.account_error =
                        Some("app.le_pseudonyme_doit_contenir_au_moins".to_owned());
                    self.render(false);
                    return;
                }
                self.account_input = None;
                self.start_account_task(AccountTask::SaveSocialProfile {
                    access_token,
                    handle: self.account_social_handle.trim().to_owned(),
                    bio: self.account_social_bio.trim().to_owned(),
                    profile_visibility: self.account_profile_visibility.clone(),
                    activity_visibility: self.account_activity_visibility.clone(),
                    show_presence: self.account_show_presence,
                    show_game_activity: self.account_show_game_activity,
                    preferred_locale: crate::locale::locale(self.desktop_settings.locale)
                        .tag
                        .clone(),
                });
            }
            Action::AccountCreateFamily => {
                self.start_family_action(FamilyOperation::Create);
            }
            Action::AccountInviteFamilyChild => {
                let handle = self.account_friend_handle.trim().to_owned();
                if handle.is_empty() {
                    self.account_error = Some("Saisis le pseudonyme du compte à inviter.".to_owned());
                    self.render(false);
                    return;
                }
                if let Some(family_id) = self.account_family_members.iter()
                    .find(|member| {
                        member.role == "guardian"
                            && member.status == "active"
                            && member.handle.as_deref() == Some(self.account_social_handle.as_str())
                    })
                    .map(|member| member.family_id)
                {
                    self.start_family_action(FamilyOperation::Invite { family_id, handle });
                } else {
                    self.account_error = Some("Crée un espace familial avant d'inviter un enfant.".to_owned());
                }
            }
            Action::AccountAcceptFamilyInvitation(index) => {
                if let Some(member) = self.account_family_members.get(index) {
                    if member.role == "child"
                        && member.status == "invited"
                        && member.handle.as_deref() == Some(self.account_social_handle.as_str())
                    {
                        self.start_family_action(FamilyOperation::Accept { family_id: member.family_id });
                    }
                }
            }
            Action::AccountDeclineFamilyInvitation(index) => {
                if let Some(member) = self.account_family_members.get(index) {
                    if member.role == "child"
                        && member.status == "invited"
                        && member.handle.as_deref() == Some(self.account_social_handle.as_str())
                    {
                        self.start_family_action(FamilyOperation::Decline { family_id: member.family_id });
                    }
                }
            }
            Action::AccountRemoveFamilyChild(index) => {
                if let Some(member) = self.account_family_members.get(index) {
                    if member.role == "child"
                        && member.status == "active"
                        && self.account_family_members.iter().any(|guardian| {
                            guardian.role == "guardian"
                                && guardian.status == "active"
                                && guardian.handle.as_deref() == Some(self.account_social_handle.as_str())
                                && guardian.family_id == member.family_id
                        })
                    {
                        self.start_family_action(FamilyOperation::Remove {
                            family_id: member.family_id,
                            child_account_id: member.account_id,
                        });
                    }
                }
            }
            Action::ToggleFamilyChildPolicy(index, field) => {
                self.update_family_child_policy(index, Some(field), None);
            }
            Action::SetFamilyChildAgeCategory(index, age) => {
                self.update_family_child_policy(index, None, Some(age));
            }
            Action::AccountRequestFriend => {
                let handle = self.account_friend_handle.trim().to_owned();
                if handle.is_empty() {
                    self.account_error = Some("app.saisis_le_pseudonyme_de_la_personne".to_owned());
                    self.render(false);
                    return;
                }
                self.start_social_friend_action(handle, SocialFriendOperation::Request);
            }
            Action::AccountAcceptFriendRequest(index) => {
                if let Some(request) = self
                    .account_friend_requests
                    .iter()
                    .filter(|r| !r.requested_by_me)
                    .nth(index)
                {
                    self.start_social_friend_action(
                        request.handle.clone(),
                        SocialFriendOperation::Accept,
                    );
                }
            }
            Action::AccountDeclineFriendRequest(index) => {
                if let Some(request) = self
                    .account_friend_requests
                    .iter()
                    .filter(|r| !r.requested_by_me)
                    .nth(index)
                {
                    self.start_social_friend_action(
                        request.handle.clone(),
                        SocialFriendOperation::Decline,
                    );
                }
            }
            Action::AccountRemoveFriend(index) => {
                if let Some(friend) = self.account_friends.get(index) {
                    self.start_social_friend_action(
                        friend.handle.clone(),
                        SocialFriendOperation::Remove,
                    );
                }
            }
            Action::AccountBlockFriend(index) => {
                if let Some(friend) = self.account_friends.get(index) {
                    self.start_social_friend_action(
                        friend.handle.clone(),
                        SocialFriendOperation::Block,
                    );
                }
            }
            Action::AccountCancelFriendRequest(index) => {
                if let Some(request) = self
                    .account_friend_requests
                    .iter()
                    .filter(|r| r.requested_by_me)
                    .nth(index)
                {
                    self.start_social_friend_action(
                        request.handle.clone(),
                        SocialFriendOperation::Remove,
                    );
                }
            }
            Action::SetSocialProfileVisibility(index) => {
                self.account_profile_visibility =
                    ["public", "friends", "private"][index.min(2)].to_owned();
                self.render(false);
            }
            Action::SetSocialActivityVisibility(index) => {
                self.account_activity_visibility =
                    ["public", "friends", "private"][index.min(2)].to_owned();
                self.render(false);
            }
            Action::ToggleSocialPresence => {
                self.account_show_presence = !self.account_show_presence;
                self.render(false);
            }
            Action::ToggleSocialGameActivity => {
                self.account_show_game_activity = !self.account_show_game_activity;
                self.render(false);
            }
            Action::AccountChangePassword => {
                if !self.account_mfa_fresh() {
                    self.account_error =
                        Some("app.confirme_d_abord_ton_authentificateur_totp".to_owned());
                    self.render(false);
                    return;
                }
                if self.account_password.is_empty() || self.account_proof.is_empty() {
                    self.account_error = Some("app.renseigne_le_mot_de_passe_actuel".to_owned());
                    self.render(false);
                    return;
                }
                let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                else {
                    self.account_error = Some("app.aucune_session_active".to_owned());
                    self.render(false);
                    return;
                };
                let current_password = std::mem::take(&mut self.account_password);
                let new_password = std::mem::take(&mut self.account_proof);
                self.account_input = None;
                self.start_account_task(AccountTask::ChangePassword {
                    access_token,
                    current_password,
                    new_password,
                });
            }
            Action::AccountSwitchLogin => {
                self.account_stage = pages::AccountStage::Login;
                self.account_register_step = 0;
                self.account_register_password_confirm.zeroize();
                self.account_password.zeroize();
                self.account_password_visible = false;
                self.account_proof.zeroize();
                self.account_code.zeroize();
                self.account_error = None;
                self.account_status = None;
                self.render(true);
            }
            Action::OpenFriendProfile(index) => {
                if let Some(friend) = self.account_friends.get(index) {
                    let handle = friend.handle.clone();
                    self.open_other_profile(handle);
                }
            }
            Action::ViewTypedProfile => {
                let handle = self
                    .account_friend_handle
                    .trim()
                    .trim_start_matches('@')
                    .to_owned();
                if handle.is_empty() {
                    self.account_error = Some("app.saisis_le_pseudonyme_du_profil_a".to_owned());
                    self.render(false);
                } else {
                    self.open_other_profile(handle);
                }
            }
            Action::ProfileRequestFriend => {
                let handle = self.viewed_handle.clone();
                self.start_social_friend_action(handle, SocialFriendOperation::Request);
            }
            Action::ProfileRemoveFriend => {
                let handle = self.viewed_handle.clone();
                self.start_social_friend_action(handle, SocialFriendOperation::Remove);
            }
            Action::AccountUseRecoveryCode => {
                if self
                    .account_challenge
                    .as_ref()
                    .is_some_and(|challenge| challenge.recovery_challenge.is_some())
                {
                    self.account_stage = pages::AccountStage::LoginRecovery;
                    self.account_code.zeroize();
                    self.account_error = None;
                } else {
                    self.account_error = Some("app.aucun_code_de_secours_n_est".to_owned());
                }
                self.render(false);
            }
            Action::AccountBackToTotp => {
                self.account_stage = pages::AccountStage::LoginTotp;
                self.account_code.zeroize();
                self.account_error = None;
                self.render(false);
            }
            Action::AccountSubmitRecoveryLogin => {
                let Some(challenge) = self.account_challenge.as_ref().cloned() else {
                    self.account_error = Some("app.la_demande_de_connexion_a_expire".to_owned());
                    self.account_stage = pages::AccountStage::Login;
                    self.render(false);
                    return;
                };
                if self.account_code.trim().is_empty() {
                    self.account_error = Some("app.saisis_un_code_de_secours".to_owned());
                    self.render(false);
                } else {
                    let code = std::mem::take(&mut self.account_code);
                    self.start_account_task(AccountTask::VerifyLoginRecovery {
                        challenge,
                        code,
                        email: self.account_email.trim().to_owned(),
                        remember_me: self.account_remember_me,
                    });
                }
            }
            Action::AccountForgotPassword => {
                self.account_stage = pages::AccountStage::ForgotPassword;
                self.account_password.zeroize();
                self.account_password_visible = false;
                self.account_proof.zeroize();
                self.account_code.zeroize();
                self.account_error = None;
                self.account_status = None;
                self.render(true);
            }
            Action::AccountSendOwnResetLink => {
                let email = self.account_email.trim().to_owned();
                if email.is_empty() {
                    self.account_error = Some("app.renseigne_ton_adresse_e_mail".to_owned());
                    self.render(false);
                } else {
                    self.account_reset_from_settings = true;
                    self.start_account_task(AccountTask::RequestPasswordReset { email });
                }
            }
            Action::AccountSendReset => {
                if self.account_email.trim().is_empty() {
                    self.account_error = Some("app.renseigne_ton_adresse_e_mail".to_owned());
                    self.render(false);
                } else {
                    let email = self.account_email.trim().to_owned();
                    self.start_account_task(AccountTask::RequestPasswordReset { email });
                }
            }
            Action::AccountConfirmReset => {
                let proof = self.account_proof.trim();
                let fragment = proof
                    .rsplit_once('#')
                    .map_or(proof, |(_, fragment)| fragment)
                    .trim();
                let token = fragment.strip_prefix("token=").unwrap_or(fragment).trim();
                if token.is_empty() {
                    self.account_error = Some("app.colle_le_lien_recu_par_e".to_owned());
                    self.render(false);
                } else if !password_policy_valid(self.account_password.as_str()) {
                    self.account_error = Some(
                        "Le mot de passe doit faire au moins 8 caractères et contenir une majuscule, une minuscule, un chiffre et un caractère spécial.".to_owned()
                    );
                    self.render(false);
                } else {
                    let token = Zeroizing::new(token.to_owned());
                    self.account_proof.zeroize();
                    let new_password = std::mem::take(&mut self.account_password);
                    self.start_account_task(AccountTask::ConfirmPasswordReset {
                        token,
                        new_password,
                    });
                }
            }
            Action::AccountCopyRecoveryCodes => {
                if let Some(codes) = self.account_recovery_codes.as_ref() {
                    self.account_clipboard_request = Some(Zeroizing::new(codes.codes.join("\n")));
                    self.account_status =
                        Some("app.codes_copies_dans_le_presse_papiers".to_owned());
                }
                self.render(false);
            }
            Action::AccountFinishRecoveryCodes => {
                self.account_recovery_codes = None;
                self.account_stage = if self.account_tokens.is_some() {
                    pages::AccountStage::SignedIn
                } else {
                    pages::AccountStage::Login
                };
                self.account_status = None;
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.start_account_task(AccountTask::LoadSessions { access_token });
                } else {
                    self.render(false);
                }
            }
            Action::AccountSwitchRegistration => {
                self.account_stage = pages::AccountStage::Register;
                self.account_register_step = 0;
                self.account_password.zeroize();
                self.account_register_password_confirm.zeroize();
                self.account_register_display_name.clear();
                self.account_register_first_name.clear();
                self.account_register_last_name.clear();
                self.account_register_age_band = "18_plus".to_owned();
                self.account_register_handle.clear();
                self.account_register_handle_touched = false;
                self.account_register_handle_available = None;
                self.account_register_handle_suggestions.clear();
                self.account_proof.zeroize();
                self.account_code.zeroize();
                self.account_error = None;
                self.account_status = None;
                self.account_input = Some(pages::AccountField::Email);
                self.render(true);
            }
            Action::AccountRegisterNext => {
                if self.account_stage != pages::AccountStage::Register {
                    self.render(false);
                } else if self.account_register_step == 0 {
                    let email = self.account_email.trim();
                    if email.len() > 254
                        || !email.contains('@')
                        || !email
                            .rsplit('@')
                            .next()
                            .is_some_and(|domain| domain.contains('.'))
                    {
                        self.account_error = Some("Saisis une adresse e-mail valide.".to_owned());
                    } else {
                        self.account_register_step = 1;
                        self.account_input = Some(pages::AccountField::Password);
                        self.account_error = None;
                    }
                    self.render(false);
                } else if self.account_register_step == 1 {
                    if !password_policy_valid(self.account_password.as_str()) {
                        self.account_error = Some("Le mot de passe doit faire au moins 8 caractères et contenir une majuscule, une minuscule, un chiffre et un caractère spécial.".to_owned());
                    } else if self.account_password.as_str()
                        != self.account_register_password_confirm.as_str()
                    {
                        self.account_error =
                            Some("Les deux mots de passe ne correspondent pas.".to_owned());
                    } else {
                        self.account_register_step = 2;
                        self.account_input = Some(pages::AccountField::RegisterDisplayName);
                        self.account_error = None;
                    }
                    self.render(false);
                }
            }
            Action::AccountRegisterBack => {
                if self.account_stage == pages::AccountStage::Register
                    && self.account_register_step > 0
                {
                    self.account_register_step -= 1;
                    self.account_input = Some(match self.account_register_step {
                        0 => pages::AccountField::Email,
                        1 => pages::AccountField::Password,
                        _ => pages::AccountField::RegisterDisplayName,
                    });
                    self.account_error = None;
                    self.render(false);
                }
            }
            Action::AccountCheckHandle => {
                let handle = self.account_register_handle.trim().to_owned();
                if !(3..=24).contains(&handle.chars().count())
                    || !handle
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                {
                    self.account_error = Some(
                        "Entre un identifiant de 3 à 24 caractères (lettres, chiffres ou _)."
                            .to_owned(),
                    );
                    self.render(false);
                } else {
                    self.account_error = None;
                    self.account_status = Some("Vérification de la disponibilité…".to_owned());
                    self.start_account_task(AccountTask::CheckHandle { handle });
                }
            }
            Action::AccountUseHandleSuggestion(index) => {
                if let Some(suggestion) =
                    self.account_register_handle_suggestions.get(index).cloned()
                {
                    self.account_register_handle = suggestion;
                    self.account_register_handle_available = None;
                    self.account_register_handle_suggestions.clear();
                    self.account_status = None;
                    self.account_error = None;
                    self.render(false);
                }
            }
            Action::AccountTogglePasswordVisibility => {
                self.account_password_visible = !self.account_password_visible;
                self.render(false);
            }
            Action::AccountToggleRemember => {
                if self.account_stage == pages::AccountStage::Login && !self.account_loading {
                    self.account_remember_me = !self.account_remember_me;
                    if !self.account_remember_me {
                        self.start_account_task(AccountTask::ClearRememberedSession);
                    } else {
                        self.render(false);
                    }
                }
            }
            Action::AccountSubmitLogin => {
                if self.account_email.trim().is_empty() || self.account_password.is_empty() {
                    self.account_error = Some("app.renseigne_ton_adresse_e_mail_et".to_owned());
                    self.render(false);
                } else {
                    let email = self.account_email.trim().to_owned();
                    let password = std::mem::take(&mut self.account_password);
                    self.start_account_task(AccountTask::Login { email, password });
                }
            }
            Action::AccountSubmitRegistration => {
                let display_name = self.account_register_display_name.trim();
                let handle = self.account_register_handle.trim();
                if self.account_stage != pages::AccountStage::Register
                    || self.account_register_step != 2
                {
                    self.account_error =
                        Some("Termine les étapes précédentes de l'inscription.".to_owned());
                    self.render(false);
                } else if display_name.is_empty()
                    || display_name.chars().count() > 80
                    || display_name.chars().any(char::is_control)
                {
                    self.account_error = Some(
                        "Ton pseudo affiché doit contenir entre 1 et 80 caractères.".to_owned(),
                    );
                    self.render(false);
                } else if self.account_register_first_name.trim().is_empty()
                    || self.account_register_last_name.trim().is_empty()
                    || self
                        .account_register_first_name
                        .chars()
                        .any(char::is_control)
                    || self
                        .account_register_last_name
                        .chars()
                        .any(char::is_control)
                    || self.account_register_first_name.chars().count() > 80
                    || self.account_register_last_name.chars().count() > 80
                {
                    self.account_error = Some(
                        "Renseigne un prénom et un nom valides (80 caractères maximum chacun)."
                            .to_owned(),
                    );
                    self.account_input =
                        Some(if self.account_register_first_name.trim().is_empty() {
                            pages::AccountField::RegisterFirstName
                        } else {
                            pages::AccountField::RegisterLastName
                        });
                    self.render(false);
                } else if !(3..=24).contains(&handle.chars().count())
                    || !handle
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                {
                    self.account_error = Some("L'identifiant doit faire 3 à 24 caractères et contenir uniquement des lettres, chiffres ou _.".to_owned());
                    self.render(false);
                } else if !matches!(
                    self.account_register_age_band.as_str(),
                    "under_13" | "13_15" | "16_17" | "18_plus"
                ) {
                    self.account_error = Some("Choisis ta tranche d'âge.".to_owned());
                    self.render(false);
                } else if self.account_register_handle_available != Some(true) {
                    self.account_error =
                        Some("Vérifie d'abord que cet identifiant est disponible.".to_owned());
                    self.render(false);
                } else if !password_policy_valid(self.account_password.as_str())
                    || self.account_password.as_str()
                        != self.account_register_password_confirm.as_str()
                {
                    self.account_register_step = 1;
                    self.account_error =
                        Some("Vérifie ton mot de passe et sa confirmation.".to_owned());
                    self.account_input = Some(pages::AccountField::Password);
                    self.render(false);
                } else {
                    let email = self.account_email.trim().to_owned();
                    let password = std::mem::take(&mut self.account_password);
                    self.account_register_password_confirm.zeroize();
                    self.start_account_task(AccountTask::Register {
                        email,
                        password,
                        display_name: display_name.to_owned(),
                        handle: handle.to_owned(),
                        first_name: self.account_register_first_name.trim().to_owned(),
                        last_name: self.account_register_last_name.trim().to_owned(),
                        age_band: self.account_register_age_band.clone(),
                    });
                }
            }
            Action::AccountVerifyEmail => {
                let code = self.account_proof.trim().to_owned();
                if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
                    self.account_error =
                        Some("Saisis le code à 6 chiffres reçu par e-mail.".to_owned());
                    self.render(false);
                } else {
                    self.account_proof.zeroize();
                    self.start_account_task(AccountTask::VerifyEmail {
                        email: self.account_email.trim().to_owned(),
                        code: Zeroizing::new(code),
                    });
                }
            }
            Action::AccountResendVerification => {
                if self.account_email.trim().is_empty() {
                    self.account_error =
                        Some("app.renseigne_l_adresse_utilisee_lors_de".to_owned());
                    self.render(false);
                } else {
                    self.start_account_task(AccountTask::ResendVerification {
                        email: self.account_email.trim().to_owned(),
                    });
                }
            }
            Action::AccountBeginTotp => {
                if let Some(onboarding_token) = self
                    .account_onboarding
                    .as_ref()
                    .filter(|onboarding| onboarding.expires_at_unix > unix_now())
                    .map(|onboarding| Zeroizing::new(onboarding.onboarding_token.clone()))
                {
                    self.start_account_task(AccountTask::BeginTotp {
                        onboarding_token,
                        email: self.account_email.trim().to_owned(),
                    });
                } else {
                    self.account_onboarding = None;
                    self.account_totp = None;
                    self.account_error = Some("app.le_jeton_de_configuration_a_expire".to_owned());
                    self.render(false);
                }
            }
            Action::AccountRecoverTotp => {
                if self.account_email.trim().is_empty() || self.account_password.is_empty() {
                    self.account_error = Some("app.renseigne_ton_mot_de_passe_pour".to_owned());
                    self.render(false);
                } else {
                    let email = self.account_email.trim().to_owned();
                    let password = std::mem::take(&mut self.account_password);
                    self.start_account_task(AccountTask::RecoverTotp { email, password });
                }
            }
            Action::AccountCopyTotpUri => {
                if let Some(totp) = self.account_totp.as_ref() {
                    self.account_clipboard_request = Some(Zeroizing::new(totp.otpauth_uri.clone()));
                } else {
                    self.account_error = Some("app.la_configuration_totp_n_est_plus".to_owned());
                    self.render(false);
                }
            }
            Action::AccountProceedTotpConfirm => {
                self.account_stage = pages::AccountStage::ConfirmTotp;
                self.account_code.zeroize();
                self.render(false);
            }
            Action::AccountConfirmTotp => {
                let Some(onboarding) = self.account_onboarding.as_ref() else {
                    self.account_error = Some("app.le_jeton_de_configuration_totp_est".to_owned());
                    self.render(false);
                    return;
                };
                let Some(totp) = self.account_totp.as_ref() else {
                    self.account_error =
                        Some("app.genere_d_abord_la_configuration_totp".to_owned());
                    self.render(false);
                    return;
                };
                if self.account_code.len() != 6
                    || !self.account_code.chars().all(|c| c.is_ascii_digit())
                {
                    self.account_error = Some("app.saisis_le_code_a_six_chiffres".to_owned());
                    self.render(false);
                } else {
                    let onboarding_token = Zeroizing::new(onboarding.onboarding_token.clone());
                    let credential_id = totp.credential_id.clone();
                    let code = std::mem::take(&mut self.account_code);
                    self.start_account_task(AccountTask::ConfirmTotp {
                        onboarding_token,
                        credential_id,
                        code,
                    });
                }
            }
            Action::AccountSelectFactor(index) => {
                if index < self.account_factors.len() {
                    self.account_selected_factor = index;
                    self.render(false);
                }
            }
            Action::AccountSubmitTotpLogin => {
                let Some(challenge) = self.account_challenge.as_ref().cloned() else {
                    self.account_error = Some("app.la_demande_de_connexion_a_expire".to_owned());
                    self.account_stage = pages::AccountStage::Login;
                    self.render(false);
                    return;
                };
                let Some((factor_id, _)) = self.account_factors.get(self.account_selected_factor)
                else {
                    self.account_error =
                        Some("app.aucun_authentificateur_totp_disponible".to_owned());
                    self.render(false);
                    return;
                };
                if self.account_code.len() != 6
                    || !self.account_code.chars().all(|c| c.is_ascii_digit())
                {
                    self.account_error = Some("app.saisis_le_code_a_six_chiffres".to_owned());
                    self.render(false);
                } else {
                    let factor_id = factor_id.clone();
                    let code = std::mem::take(&mut self.account_code);
                    self.start_account_task(AccountTask::VerifyLoginTotp {
                        challenge,
                        factor_id,
                        code,
                        email: self.account_email.trim().to_owned(),
                        remember_me: self.account_remember_me,
                    });
                }
            }
            Action::AccountReauthenticate => {
                let Some(tokens) = self.account_tokens.as_ref() else {
                    self.account_error = Some("app.aucune_session_active".to_owned());
                    self.render(false);
                    return;
                };
                let Some((factor_id, _)) = self.account_factors.get(self.account_selected_factor)
                else {
                    self.account_error = Some("app.aucun_facteur_mfa_disponible".to_owned());
                    self.render(false);
                    return;
                };
                if self.account_code.len() != 6
                    || !self.account_code.chars().all(|c| c.is_ascii_digit())
                {
                    self.account_error = Some("app.saisis_le_code_a_six_chiffres".to_owned());
                    self.render(false);
                } else {
                    let access_token = Zeroizing::new(tokens.access_token.clone());
                    let factor_id = factor_id.clone();
                    let code = std::mem::take(&mut self.account_code);
                    self.start_account_task(AccountTask::Reauthenticate {
                        access_token,
                        factor_id,
                        code,
                    });
                }
            }
            Action::AccountRevokeSession(index) => {
                if !self.account_mfa_fresh() {
                    self.account_error =
                        Some("app.confirme_d_abord_ton_authentificateur_totp".to_owned());
                    self.render(false);
                    return;
                }
                let Some(session_id) = self
                    .account_sessions
                    .get(index)
                    .filter(|session| !session.is_current)
                    .map(|session| session.session_id.clone())
                else {
                    return;
                };
                let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                else {
                    return;
                };
                self.start_account_task(AccountTask::RevokeSession {
                    access_token,
                    session_id,
                });
            }
            Action::AccountBeginPasskey => {
                let Some(onboarding_token) = self
                    .account_onboarding
                    .as_ref()
                    .map(|token| Zeroizing::new(token.onboarding_token.clone()))
                else {
                    self.account_error = Some("app.le_jeton_d_activation_a_expire".to_owned());
                    self.render(false);
                    return;
                };
                self.account_error = None;
                self.start_account_task(AccountTask::BeginInitialPasskey { onboarding_token });
            }
            // The browser bridge returns only the WebAuthn assertion; the
            // desktop client completes the challenge and owns the resulting session.
            Action::AccountUsePasskey => {
                let Some(challenge) = self.account_challenge.clone() else {
                    self.account_error = Some("app.la_demande_de_connexion_a_expire".to_owned());
                    self.render(false);
                    return;
                };
                if !challenge.passkey_available {
                    self.account_error =
                        Some("app.aucune_passkey_n_est_enregistree_pour".to_owned());
                    self.render(false);
                    return;
                }
                self.account_error = None;
                self.start_account_task(AccountTask::LoginPasskey {
                    challenge,
                    email: self.account_email.trim().to_owned(),
                    remember_me: self.account_remember_me,
                });
            }
            Action::AccountAddPasskey => {
                if !self.account_mfa_fresh() {
                    self.account_error = Some("app.reconnecte_toi_avec_une_passkey_ou".to_owned());
                    self.render(false);
                    return;
                }
                let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                else {
                    return;
                };
                self.account_error = None;
                self.start_account_task(AccountTask::AddPasskey { access_token });
            }
            Action::AccountRevokePasskey(index) => {
                if !self.account_mfa_fresh() {
                    self.account_error =
                        Some("app.une_authentification_recente_est_necessaire_pour".to_owned());
                    self.render(false);
                    return;
                }
                let Some(credential_id) = self
                    .account_passkeys
                    .get(index)
                    .map(|passkey| passkey.id.clone())
                else {
                    return;
                };
                let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                else {
                    return;
                };
                self.start_account_task(AccountTask::RevokePasskey {
                    access_token,
                    credential_id,
                });
            }
            Action::AccountRevokeOthers => {
                if !self.account_mfa_fresh() {
                    self.account_error =
                        Some("app.confirme_d_abord_ton_authentificateur_totp".to_owned());
                    self.render(false);
                    return;
                }
                let access_token = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()));
                if let Some(access_token) = access_token {
                    self.start_account_task(AccountTask::RevokeOthers { access_token });
                }
            }
            Action::AccountExportData => {
                if !self.account_mfa_fresh() {
                    self.account_error = Some(
                        "Confirme récemment ton authentificateur avant d'exporter les données."
                            .to_owned(),
                    );
                    self.render(false);
                    return;
                }
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.account_error = None;
                    self.start_account_task(AccountTask::ExportAccountData { access_token });
                } else {
                    self.account_error = Some("Connecte-toi pour exporter les données du compte.".to_owned());
                }
            }
            Action::AccountLogout => {
                // Keep the live credentials until the server confirms revocation.
                // If the request fails (offline, timeout, etc.), the user must be
                // able to retry instead of being stranded with an unrevoked session.
                if let Some(access_token) = self
                    .account_tokens
                    .as_ref()
                    .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
                {
                    self.account_challenge = None;
                    self.account_code.zeroize();
                    self.start_account_task(AccountTask::Logout {
                        access_token,
                        clear_saved: self.account_remember_me,
                    });
                } else {
                    self.account_stage = pages::AccountStage::Login;
                    self.render(false);
                }
            }
            Action::SelectSettingsCategory(category) => {
                self.settings_category = category.min(pages::SETTINGS_CATEGORY_COUNT - 1);
                self.keyboard_focus = None;
                self.render(true);
            }
            Action::ToggleCloseAfterLaunch => {
                self.desktop_settings.close_after_launch =
                    !self.desktop_settings.close_after_launch;
                self.persist_desktop_settings();
                self.render(false);
            }
            Action::ToggleKeepAgentRunningOnClose => {
                self.desktop_settings.keep_agent_running_on_close =
                    !self.desktop_settings.keep_agent_running_on_close;
                self.persist_desktop_settings();
                self.render(false);
            }
            Action::ToggleConfirmBeforeRemove => {
                self.desktop_settings.confirm_before_remove =
                    !self.desktop_settings.confirm_before_remove;
                self.persist_desktop_settings();
                self.render(false);
            }
            Action::ToggleNotifications => {
                self.desktop_settings.notifications_enabled =
                    !self.desktop_settings.notifications_enabled;
                self.persist_desktop_settings();
                self.render(false);
            }
            Action::SetAccentColor(color) => {
                self.desktop_settings.accent_color = color & 0x00FF_FFFF;
                self.accent_hex_draft = format!("{:06X}", self.desktop_settings.accent_color);
                self.persist_desktop_settings();
                self.render(false);
            }
            Action::AdjustAccentComponent(component, delta) => {
                let current = self.desktop_settings.accent_color;
                let (mut h, mut s, mut v) = pages::rgb_to_hsv(current);
                match component {
                    0 => h = (h + delta as f32).rem_euclid(360.0),
                    1 => s = (s + delta as f32 / 100.0).clamp(0.0, 1.0),
                    2 => v = (v + delta as f32 / 100.0).clamp(0.0, 1.0),
                    3..=5 => {
                        let shift = (5 - component) * 8;
                        let channel = ((current >> shift) & 255) as i32;
                        let next = (channel + delta as i32).clamp(0, 255) as u32;
                        self.desktop_settings.accent_color =
                            (current & !(255_u32 << shift)) | (next << shift);
                    }
                    _ => {}
                }
                if component <= 2 {
                    self.desktop_settings.accent_color = pages::hsv_to_rgb(h, s, v);
                }
                self.accent_hex_draft = format!("{:06X}", self.desktop_settings.accent_color);
                self.persist_desktop_settings();
                self.render(false);
            }
            Action::SaveAccentColor => {
                let color = self.desktop_settings.accent_color & 0x00FF_FFFF;
                if !self.desktop_settings.custom_colors
                    [..self.desktop_settings.custom_color_count.min(8)]
                    .contains(&color)
                {
                    if self.desktop_settings.custom_color_count < 8 {
                        let i = self.desktop_settings.custom_color_count;
                        self.desktop_settings.custom_colors[i] = color;
                        self.desktop_settings.custom_color_count += 1;
                    } else {
                        self.desktop_settings.custom_colors.copy_within(1..8, 0);
                        self.desktop_settings.custom_colors[7] = color;
                    }
                    self.persist_desktop_settings();
                }
                self.render(false);
            }
            Action::AccentSvPicker | Action::AccentHuePicker => {}
            Action::FocusAccentHex => {
                if !self.accent_hex_focused {
                    self.accent_hex_draft.clear();
                }
                self.accent_hex_focused = true;
                self.search_focused = false;
                self.store_search_focused = false;
                self.executable_focused = false;
                self.keyboard_focus = focus_index_for_action(&self.hits, Action::FocusAccentHex);
                self.render(false);
            }
            Action::SetLibrarySort(i) => {
                let next_sort = i % 2;
                if let Some(store) = self.media_store {
                    let path = store.root().join(DESKTOP_PREFERENCES_FILE);
                    match save_library_preferences(&path, next_sort, self.library_status_filter) {
                        Ok(()) => {
                            self.library_sort = next_sort;
                            self.notify(ToastKind::Success, "app.ordre_de_tri_enregistre_sur_cet");
                        }
                        Err(error) => self.notify(
                            ToastKind::Error,
                            crate::locale::tf(
                                "app.preference_de_tri_non_enregistree",
                                &[("error", &(error).to_string())],
                            ),
                        ),
                    }
                } else {
                    self.notify(
                        ToastKind::Error,
                        "app.stockage_des_preferences_indisponible_le_tri",
                    );
                }
                self.render(false);
            }
            Action::ShowMoreGames => {
                self.library_limit += PAGE_SIZE;
                self.render(false);
            }
            Action::FocusLibrarySearch => {
                self.search_focused = true;
                // The text field participates in the same Tab order as buttons.
                self.keyboard_focus =
                    focus_index_for_action(&self.hits, Action::FocusLibrarySearch);
                self.render(false);
            }
            Action::ClearSearch => {
                self.search_query.clear();
                self.library_limit = PAGE_SIZE;
                self.render(false);
            }
            Action::ClearLibraryFilters => {
                self.search_query.clear();
                self.st.lib_filter = 0;
                self.library_status_filter = 0;
                self.library_limit = PAGE_SIZE;
                if let Some(store) = self.media_store {
                    let path = store.root().join(DESKTOP_PREFERENCES_FILE);
                    if let Err(error) = save_library_preferences(&path, self.library_sort, 0) {
                        self.notify(
                            ToastKind::Error,
                            crate::locale::tf(
                                "app.filtres_reinitialises_mais_non_enregistres",
                                &[("error", &(error).to_string())],
                            ),
                        );
                    }
                }
                self.render(false);
            }
            Action::ChangeGameCover => {
                match self.selected_artwork() {
                    Some((game_id, game_name)) => match crate::file_dialog::pick_image() {
                        Ok(Some(source)) => {
                            let result = self.covers.validate_image(&source).and_then(|()| {
                                let store = self.media_store.ok_or_else(|| {
                                    "app.le_dossier_de_donnees_local_d".to_owned()
                                })?;
                                let imported = store
                                    .import_library_asset(
                                        &game_id,
                                        amethys_media::MediaKind::Cover,
                                        &source,
                                    )
                                    .map_err(|error| error.to_string())?;
                                self.covers.load_library_cover(&game_id, &imported)?;
                                Ok(())
                            });
                            match result {
                                Ok(()) => self.notify_always(
                                    ToastKind::Success,
                                    crate::locale::tf(
                                        "app.jaquette_personnalisee_enregistree_pour",
                                        &[("game_name", &(game_name).to_string())],
                                    ),
                                ),
                                Err(error) => self.notify_always(
                                    ToastKind::Error,
                                    crate::locale::tf(
                                        "app.impossible_d_importer_la_jaquette",
                                        &[("error", &(error).to_string())],
                                    ),
                                ),
                            }
                        }
                        Ok(None) => self
                            .notify_always(ToastKind::Info, "app.aucune_image_n_a_ete_transmise"),
                        Err(error) => self.notify_always(
                            ToastKind::Error,
                            crate::locale::tf(
                                "app.selecteur_d_image_indisponible",
                                &[("error", &(error).to_string())],
                            ),
                        ),
                    },
                    None => self.notify_always(ToastKind::Error, "app.aucun_jeu_n_est_selectionne"),
                }
                self.render(false);
            }
            Action::ResetGameCover => {
                let result = self
                    .selected_artwork()
                    .ok_or_else(|| "app.aucun_jeu_n_est_selectionne".to_owned())
                    .and_then(|(game_id, game_name)| {
                        let store = self
                            .media_store
                            .ok_or_else(|| "app.le_dossier_de_donnees_local_d".to_owned())?;
                        self.covers
                            .reset_library_cover(&game_id, &store.library_root())
                            .map(|removed| (game_name, removed))
                    });
                match result {
                    Ok((name, true)) => self.notify_always(
                        ToastKind::Success,
                        crate::locale::tf(
                            "app.jaquette_personnalisee_supprimee_pour_l_image",
                            &[("name", &(name).to_string())],
                        ),
                    ),
                    Ok((name, false)) => self.notify_always(
                        ToastKind::Info,
                        crate::locale::tf(
                            "app.utilise_deja_son_image_par_defaut",
                            &[("name", &(name).to_string())],
                        ),
                    ),
                    Err(error) => self.notify_always(
                        ToastKind::Error,
                        crate::locale::tf(
                            "app.impossible_de_retablir_l_image_par",
                            &[("error", &(error).to_string())],
                        ),
                    ),
                }
                self.render(false);
            }
            Action::EditExecutable => {
                self.editing_executable = true;
                self.executable_focused = true;
                self.render(false);
            }
            Action::SaveExecutable => {
                if self.mutation_in_progress {
                    self.notify(ToastKind::Info, "app.attendez_la_fin_de_l_operation");
                    self.render(false);
                } else if self.executable_draft.trim().is_empty() {
                    self.editing_executable = true;
                    self.executable_focused = true;
                    self.notify(ToastKind::Error, "app.indiquez_le_chemin_de_l_executable");
                    self.render(false);
                } else if let Some(game) =
                    self.selected_game.and_then(|index| self.games.get(index))
                {
                    let id = game.id.clone();
                    let executable = self.executable_draft.trim().to_owned();
                    self.editing_executable = false;
                    self.executable_focused = false;
                    self.keyboard_focus = None;
                    self.start_core_mutation(CoreMutationTask::SetExecutable { id, executable });
                } else {
                    self.editing_executable = true;
                    self.executable_focused = true;
                    self.notify(ToastKind::Error, "app.aucun_jeu_n_est_selectionne");
                    self.render(false);
                }
            }
            Action::CancelExecutableEdit => {
                self.executable_draft = self
                    .selected_game
                    .and_then(|index| self.games.get(index))
                    .and_then(|game| game.executable.clone())
                    .unwrap_or_default();
                self.editing_executable = false;
                self.executable_focused = false;
                self.keyboard_focus = None;
                self.render(false);
            }
            Action::ScanGames => {
                if !self.scan_in_progress {
                    let (sender, receiver) = std::sync::mpsc::channel();
                    let cancel = Arc::new(AtomicBool::new(false));
                    let worker_cancel = Arc::clone(&cancel);
                    std::thread::spawn(move || {
                        let outcome = amethys_discovery::discover_all_games_with_progress(
                            &worker_cancel,
                            |progress| {
                                let _ = sender.send(ScanMessage::Progress(progress));
                            },
                        );
                        let _ = sender.send(ScanMessage::Finished(outcome));
                    });
                    self.scan_receiver = Some(receiver);
                    self.scan_cancel = Some(cancel);
                    self.scan_progress = None;
                    self.scan_in_progress = true;
                    self.scan_found = None;
                    self.detected_games.clear();
                    self.render(false);
                }
            }
            Action::CancelScan => {
                if let Some(cancel) = &self.scan_cancel {
                    cancel.store(true, Ordering::Relaxed);
                    self.notify(
                        ToastKind::Info,
                        "app.annulation_demandee_le_fournisseur_en_cours",
                    );
                    self.render(false);
                }
            }
            Action::ImportAllDetectedGames => {
                if self.mutation_in_progress {
                    self.notify(ToastKind::Info, "app.attendez_la_fin_de_l_operation");
                    self.render(false);
                    return;
                }
                if self.detected_games.is_empty() {
                    self.notify(ToastKind::Info, "app.aucune_installation_a_importer");
                    self.render(false);
                    return;
                }
                self.start_core_mutation(CoreMutationTask::ImportMany(self.detected_games.clone()));
            }
            Action::ImportDetectedGame(index) => {
                if self.mutation_in_progress {
                    self.notify(ToastKind::Info, "app.attendez_la_fin_de_l_operation");
                    self.render(false);
                    return;
                }
                let Some(detected) = self.detected_games.get(index).cloned() else {
                    self.notify(
                        ToastKind::Error,
                        "app.cette_installation_detectee_n_est_plus",
                    );
                    self.render(false);
                    return;
                };
                let context = (
                    detected.name.clone(),
                    detected.platform.to_owned(),
                    detected.install_path.clone(),
                );
                self.start_core_mutation(CoreMutationTask::Import { detected, context });
            }
            Action::RefreshLibrary => {
                self.start_library_refresh();
            }
            Action::SetPrimaryInstallLocation(location_index) => {
                if self.mutation_in_progress {
                    self.notify(ToastKind::Info, "app.attendez_la_fin_de_l_operation");
                    self.render(false);
                    return;
                }
                let Some(game_index) = self.selected_game else {
                    self.notify(ToastKind::Error, "app.aucun_jeu_n_est_selectionne");
                    self.render(false);
                    return;
                };
                let Some(game) = self.games.get(game_index).cloned() else {
                    self.notify(ToastKind::Error, "app.ce_jeu_n_existe_plus_dans");
                    self.render(false);
                    return;
                };
                let locations = known_install_locations(&game);
                let Some(path) = locations.get(location_index).cloned() else {
                    self.notify(
                        ToastKind::Error,
                        "app.cette_installation_n_est_plus_disponible",
                    );
                    self.render(false);
                    return;
                };
                if status::same_install_path(&game.install_path, &path) {
                    self.notify(
                        ToastKind::Info,
                        "app.cette_installation_est_deja_l_emplacement",
                    );
                    self.render(false);
                    return;
                }
                self.start_core_mutation(CoreMutationTask::SetPrimaryLocation {
                    id: game.id,
                    path,
                });
            }
            Action::RemoveSecondaryInstallLocation(location_index) => {
                if self.mutation_in_progress {
                    self.notify(ToastKind::Info, "app.attendez_la_fin_de_l_operation");
                    self.render(false);
                    return;
                }
                let Some(game_index) = self.selected_game else {
                    self.notify(ToastKind::Error, "app.aucun_jeu_n_est_selectionne");
                    self.render(false);
                    return;
                };
                let Some(game) = self.games.get(game_index) else {
                    self.notify(ToastKind::Error, "app.ce_jeu_n_existe_plus_dans");
                    self.render(false);
                    return;
                };
                let Some(path) = game.install_locations.get(location_index) else {
                    self.notify(
                        ToastKind::Error,
                        "app.cette_installation_n_est_plus_enregistree",
                    );
                    self.render(false);
                    return;
                };
                if status::same_install_path(path, &game.install_path) {
                    self.notify(
                        ToastKind::Error,
                        "app.l_installation_principale_ne_peut_pas",
                    );
                    self.render(false);
                    return;
                }
                self.pending_remove_location =
                    Some((game.id.clone(), game.name.clone(), path.clone()));
                self.keyboard_focus = None;
                self.render(false);
            }
            Action::CancelRemoveSecondaryLocation => {
                self.pending_remove_location = None;
                self.keyboard_focus = None;
                self.render(false);
            }
            Action::ConfirmRemoveSecondaryLocation => {
                if self.mutation_in_progress {
                    self.notify(ToastKind::Info, "app.attendez_la_fin_de_l_operation");
                    self.render(false);
                    return;
                }
                self.keyboard_focus = None;
                let Some((id, _, path)) = self.pending_remove_location.take() else {
                    self.notify(
                        ToastKind::Error,
                        "app.aucune_installation_secondaire_a_retirer",
                    );
                    self.render(false);
                    return;
                };
                self.start_core_mutation(CoreMutationTask::RemoveSecondaryLocation { id, path });
            }
            Action::SelectInstallLocation(location_index) => {
                let Some(game_index) = self.selected_game else {
                    self.notify(ToastKind::Error, "app.aucun_jeu_n_est_selectionne");
                    self.render(false);
                    return;
                };
                let Some(game) = self.games.get(game_index).cloned() else {
                    self.notify(ToastKind::Error, "app.ce_jeu_n_existe_plus_dans");
                    self.render(false);
                    return;
                };
                let locations = known_install_locations(&game);
                let Some(path) = locations.get(location_index).cloned() else {
                    self.notify(
                        ToastKind::Error,
                        "app.cette_installation_n_est_plus_disponible",
                    );
                    self.render(false);
                    return;
                };
                let saved = self
                    .media_store
                    .map(|store| save_install_choice(store.root(), &game.id, &path));
                match saved {
                    Some(Ok(())) => {
                        self.selected_install_locations
                            .insert(game.id.clone(), path.clone());
                        self.statuses[game_index] = status::status_for_installation(&game, &path);
                        self.notify(
                            ToastKind::Success,
                            crate::locale::tf(
                                "app.installation_selectionnee_pour",
                                &[("n1", &(game.name).to_string())],
                            ),
                        );
                    }
                    Some(Err(error)) => self.notify(
                        ToastKind::Error,
                        crate::locale::tf(
                            "app.impossible_d_enregistrer_ce_choix",
                            &[("error", &(error).to_string())],
                        ),
                    ),
                    None => self.notify(
                        ToastKind::Error,
                        "app.le_stockage_des_preferences_est_indisponible",
                    ),
                }
                self.render(false);
            }
            Action::LaunchGame(index) => {
                let result = match self.games.get(index) {
                    Some(game) => {
                        let mut selected = game.clone();
                        if let Some(path) = self.selected_install_locations.get(&game.id) {
                            selected.install_path = path.clone();
                        }
                        crate::core_client::launch_game(&selected).map(|outcome| match outcome {
                            crate::core_client::LaunchOutcome::Steam => crate::locale::tf(
                                "app.demande_de_lancement_transmise_a_steam",
                                &[("n1", &(game.name).to_string())],
                            ),
                            crate::core_client::LaunchOutcome::Executable { process_id } => {
                                crate::locale::tf(
                                    "app.demarrage_demande_processus",
                                    &[
                                        ("n1", &(game.name).to_string()),
                                        ("process_id", &(process_id).to_string()),
                                    ],
                                )
                            }
                        })
                    }
                    None => Err("app.ce_jeu_n_existe_plus_dans".to_owned()),
                };
                match result {
                    Ok(message) => {
                        self.notify(ToastKind::Success, message);
                        if self.desktop_settings.close_after_launch {
                            self.quit_requested = true;
                        }
                    }
                    Err(error) => self.notify(
                        ToastKind::Error,
                        crate::locale::tf(
                            "app.echec_du_lancement",
                            &[("error", &(error).to_string())],
                        ),
                    ),
                }
                self.render(false);
            }
            Action::OpenGameFolder(index) => {
                let folder = self.games.get(index).map(|game| {
                    self.selected_install_locations
                        .get(&game.id)
                        .map(std::path::PathBuf::from)
                        .unwrap_or_else(|| std::path::PathBuf::from(&game.install_path))
                });
                match folder {
                    Some(path) => {
                        if let Err(error) = open_install_folder(&path) {
                            self.notify(ToastKind::Error, error);
                        }
                    }
                    None => self.notify(ToastKind::Info, "app.ce_jeu_n_est_plus_present_2"),
                }
                self.render(false);
            }
            Action::RemoveGame(index) => {
                if self.games.get(index).is_none() {
                    self.notify(ToastKind::Error, "app.ce_jeu_n_existe_plus_dans");
                } else if self.desktop_settings.confirm_before_remove {
                    self.pending_remove = Some(index);
                    // A destructive dialog must never inherit focus from the page
                    // behind it. The dialog renderer will place focus on Cancel.
                    self.keyboard_focus = None;
                } else if self.mutation_in_progress {
                    self.notify(ToastKind::Info, "app.attendez_la_fin_de_l_operation");
                } else if let Some(id) = self.games.get(index).map(|game| game.id.clone()) {
                    self.start_core_mutation(CoreMutationTask::Remove { id });
                }
                self.render(false);
            }
            Action::CancelRemoveGame => {
                self.pending_remove = None;
                self.keyboard_focus = None;
                self.render(false);
            }
            Action::ConfirmRemoveGame => {
                if self.mutation_in_progress {
                    self.notify(ToastKind::Info, "app.attendez_la_fin_de_l_operation");
                    self.render(false);
                    return;
                }
                self.keyboard_focus = None;
                let Some(id) = self
                    .pending_remove
                    .take()
                    .and_then(|index| self.games.get(index).map(|game| game.id.clone()))
                else {
                    self.notify(ToastKind::Error, "app.ce_jeu_n_existe_plus_dans");
                    self.render(false);
                    return;
                };
                self.pending_remove = None;
                self.start_core_mutation(CoreMutationTask::Remove { id });
            }
        }
    }

    // ---------------------------------------------------------------- geometry
    /// Screen-space rectangle of a page-space region, clipped to its viewport.
    fn screen_rect(&self, rect: Rect, fixed: bool) -> Option<Rect> {
        let off = self.scroll.offset() as i32;
        let (x0, y0) = (rect.x as i32, rect.y as i32 - if fixed { 0 } else { off });
        let (x1, y1) = (x0 + rect.width as i32, y0 + rect.height as i32);
        let (cx0, cx1) = if fixed {
            (0, self.win_w)
        } else {
            (self.side_px(), self.win_w)
        };
        let (a, b, c, d) = (x0.max(cx0), y0.max(0), x1.min(cx1), y1.min(self.win_h));
        (c > a && d > b).then(|| Rect::new(a as u32, b as u32, (c - a) as u32, (d - b) as u32))
    }

    /// Screen-space, viewport-clipped bounds of every hit region.
    fn screen_bounds(&self) -> (Vec<Rect>, Vec<bool>) {
        let mut bounds = Vec::with_capacity(self.hits.len());
        let mut enabled = Vec::with_capacity(self.hits.len());
        for hit in &self.hits {
            match self.screen_rect(hit.rect, hit.fixed) {
                Some(rect) => {
                    bounds.push(rect);
                    enabled.push(true);
                }
                None => {
                    bounds.push(Rect::new(0, 0, 0, 0));
                    enabled.push(false);
                }
            }
        }
        (bounds, enabled)
    }

    /// Screen position of the first visible region whose action matches (used by the scripted replay).
    pub fn find_hit(&self, matches: impl Fn(Action) -> bool) -> Option<Point> {
        self.hits.iter().find_map(|hit| {
            if !matches(hit.action) {
                return None;
            }
            self.screen_rect(hit.rect, hit.fixed)
                .map(|r| Point::new((r.x + r.width / 2) as i32, (r.y + r.height / 2) as i32))
        })
    }

    /// Scrolls (smoothly) so a keyboard-focused region is comfortably in view.
    fn ensure_visible(&mut self, index: usize) {
        let Some(hit) = self.hits.get(index) else {
            return;
        };
        if hit.fixed {
            return;
        }
        let (top, bottom) = (hit.rect.y as f32, (hit.rect.y + hit.rect.height) as f32);
        let (view_top, view_bottom) = (self.scroll_target, self.scroll_target + self.win_h as f32);
        if top < view_top + 24.0 || bottom > view_bottom - 24.0 {
            let max = self.scroll.max_offset() as f32;
            self.scroll_target = (top - self.win_h as f32 / 3.0).clamp(0.0, max);
        }
    }

    // ------------------------------------------------------------------ drawing
    fn blit(&self, fb: &mut Framebuffer) {
        let (cw, fw) = (self.content.width() as usize, fb.width() as usize);
        if cw != fw {
            return;
        }
        let rows = (fb.height() as usize).min(self.win_h as usize);
        let offset = self.scroll.offset() as usize;
        let sidebar_w = self.side_px() as usize;
        let source = self.content.pixels();
        let target = fb.pixels_mut();
        let available = self.content.height() as usize;
        for y in 0..rows {
            let dst = y * fw;
            target[dst..dst + sidebar_w].copy_from_slice(&source[y * cw..y * cw + sidebar_w]);
            let sy = (y + offset).min(available - 1);
            target[dst + sidebar_w..dst + fw]
                .copy_from_slice(&source[sy * cw + sidebar_w..(sy + 1) * cw]);
        }
    }

    fn overlay_scaled(
        &self,
        fb: &mut Framebuffer,
        at: (i32, i32, i32, i32),
        opacity: f32,
        scale: f32,
        draw: impl FnOnce(&mut Painter),
    ) {
        let (x, y, w, h) = at;
        if opacity <= 0.0
            || w <= 0
            || h <= 0
            || x < 0
            || y < 0
            || x + w > fb.width() as i32
            || y + h > fb.height() as i32
        {
            return;
        }
        let fw = fb.width() as usize;
        let (uw, uh) = (w as usize, h as usize);
        let mut p = Painter::new(w as u32, h as u32, self.fonts)
            .with_scale(scale)
            .with_locale(self.desktop_settings.locale);
        for row in 0..uh {
            let s = (y as usize + row) * fw + x as usize;
            p.fb.pixels_mut()[row * uw..(row + 1) * uw].copy_from_slice(&fb.pixels()[s..s + uw]);
        }
        draw(&mut p);
        let t = opacity.min(1.0);
        for row in 0..uh {
            let d = (y as usize + row) * fw + x as usize;
            let src = &p.fb.pixels()[row * uw..(row + 1) * uw];
            let dst = &mut fb.pixels_mut()[d..d + uw];
            if t >= 1.0 {
                dst.copy_from_slice(src);
            } else {
                for (o, n) in dst.iter_mut().zip(src) {
                    let mix = |a: u8, b: u8| {
                        (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8
                    };
                    *o = Color::rgb(mix(o.r, n.r), mix(o.g, n.g), mix(o.b, n.b));
                }
            }
        }
    }

    /// Updates the hover fades from the current interaction state.
    fn update_fades(&mut self, dt: f32) {
        let current = self
            .inter
            .hovered()
            .and_then(|i| self.hits.get(i))
            .map(|h| (h.action, h.rect));
        for fade in &mut self.fades {
            let is_current = current
                .is_some_and(|(action, rect)| action == fade.action && same_rect(rect, fade.rect));
            let (target, seconds) = if is_current {
                (1.0, HOVER_IN_S)
            } else {
                (0.0, HOVER_OUT_S)
            };
            fade.level = step_level(fade.level, target, dt, seconds);
        }
        if let (Some((action, rect)), Some(i)) = (current, self.inter.hovered()) {
            if !self
                .fades
                .iter()
                .any(|f| f.action == action && same_rect(f.rect, rect))
            {
                let hit = &self.hits[i];
                self.fades.push(Fade {
                    action,
                    rect,
                    radius: hit.radius,
                    fixed: hit.fixed,
                    hover: hit.hover,
                    level: 0.0,
                });
            }
        }
        let keep = current;
        self.fades.retain(|f| {
            f.level > 0.0
                || keep.is_some_and(|(action, rect)| action == f.action && same_rect(rect, f.rect))
        });
    }

    fn fades_animating(&self) -> bool {
        let current = self
            .inter
            .hovered()
            .and_then(|i| self.hits.get(i))
            .map(|h| (h.action, h.rect));
        self.fades.iter().any(|f| {
            let is_current =
                current.is_some_and(|(action, rect)| action == f.action && same_rect(rect, f.rect));
            if is_current {
                f.level < 1.0
            } else {
                f.level > 0.0
            }
        })
    }

    fn paint_fades(&self, fb: &mut Framebuffer, pressed: bool) {
        for fade in &self.fades {
            let level = ease_out(fade.level);
            if level <= 0.01 {
                continue;
            }
            let Some(r) = self.screen_rect(fade.rect, fade.fixed) else {
                continue;
            };
            let scaled = |a: f32| (a * level).round().clamp(0.0, 255.0) as u8;
            let boost = if pressed && fade.level >= 0.99 {
                1.9
            } else {
                1.0
            };
            match fade.hover {
                Hover::Glow => {
                    fill_rr(
                        fb,
                        r,
                        fade.radius,
                        Color::rgba(185, 162, 255, scaled(26.0 * boost)),
                    );
                    stroke_rr(
                        fb,
                        r,
                        fade.radius,
                        Color::rgba(185, 162, 255, scaled(200.0)),
                    );
                }
                Hover::Card => {
                    fill_rr(
                        fb,
                        r,
                        fade.radius,
                        Color::rgba(255, 255, 255, scaled(10.0 * boost)),
                    );
                    stroke_rr(
                        fb,
                        r,
                        fade.radius,
                        Color::rgba(205, 188, 255, scaled(240.0)),
                    );
                    stroke_rr(
                        fb,
                        inset(r, 1),
                        fade.radius.saturating_sub(1),
                        Color::rgba(185, 162, 255, scaled(110.0)),
                    );
                }
                Hover::Soft => {
                    fill_rr(
                        fb,
                        r,
                        fade.radius,
                        Color::rgba(255, 255, 255, scaled(16.0 * boost)),
                    );
                }
                Hover::None => {}
                Hover::Danger => {
                    fill_rr(
                        fb,
                        r,
                        fade.radius,
                        Color::rgba(242, 107, 126, scaled(30.0 * boost)),
                    );
                    stroke_rr(
                        fb,
                        r,
                        fade.radius,
                        Color::rgba(242, 107, 126, scaled(210.0)),
                    );
                }
            }
        }
    }

    fn page_fade_alpha(&self) -> Option<u8> {
        let started = self.page_fade?;
        let t = started.elapsed().as_secs_f32() / PAGE_FADE_S;
        (t < 1.0).then(|| ((1.0 - ease_out(t)) * 235.0).round() as u8)
    }

    /// Tracks pointer movement over the HSV picker until the mouse button is released.
    fn update_accent_picker_drag(&mut self, input: &InputState) {
        if input.left_mouse_pressed {
            self.accent_picker_drag = input.mouse_position.and_then(|point| {
                self.hits
                    .iter()
                    .find(|hit| {
                        matches!(hit.action, Action::AccentSvPicker | Action::AccentHuePicker)
                            && hit.rect.contains(point)
                    })
                    .map(|hit| hit.action)
            });
        }
        if input.left_mouse_down {
            if let (Some(action), Some(point)) = (self.accent_picker_drag, input.mouse_position) {
                if let Some(rect) = self
                    .hits
                    .iter()
                    .find(|hit| hit.action == action)
                    .map(|hit| hit.rect)
                {
                    let rw = rect.width.saturating_sub(1).max(1) as f32;
                    let rh = rect.height.saturating_sub(1).max(1) as f32;
                    let px = ((point.x as f32 - rect.x as f32) / rw).clamp(0.0, 1.0);
                    let py = ((point.y as f32 - rect.y as f32) / rh).clamp(0.0, 1.0);
                    let (mut h, mut s, mut v) =
                        pages::rgb_to_hsv(self.desktop_settings.accent_color);
                    match action {
                        Action::AccentSvPicker => {
                            s = px;
                            v = 1.0 - py;
                        }
                        Action::AccentHuePicker => h = px * 360.0,
                        _ => {}
                    }
                    self.desktop_settings.accent_color = pages::hsv_to_rgb(h, s, v);
                    self.accent_hex_draft = format!("{:06X}", self.desktop_settings.accent_color);
                    self.render(false);
                }
            }
        }
        if input.left_mouse_released && self.accent_picker_drag.take().is_some() {
            self.persist_desktop_settings();
        }
    }

    /// Pages, hover, scrollbar. `mask` hides the pointer from the page (used while it is over the overlays).
    fn draw_scene(&mut self, fb: &mut Framebuffer, real: &InputState, mask: bool, dt: f32) {
        let blank = InputState::default();
        let input = if mask { &blank } else { real };
        let main = Rect::new(
            self.side_px() as u32,
            0,
            (self.win_w - self.side_px()).max(1) as u32,
            self.win_h as u32,
        );
        let pointer = input.mouse_position;
        let in_main = pointer.is_some_and(|p| main.contains(p));
        if !mask && self.page == Page::Settings {
            self.update_accent_picker_drag(input);
        }

        // Smooth scrolling toward the wheel target (frozen while a dialog is open).
        if input.scroll_delta_y != 0
            && in_main
            && self.pending_remove.is_none()
            && !self.login_prompt_open
            && !self.account_menu_open
            && !self.friends_panel_open
        {
            let max = self.scroll.max_offset() as f32;
            self.scroll_target = (self.scroll_target + input.scroll_delta_y as f32).clamp(0.0, max);
        }
        if (self.scroll_target - self.scroll_pos).abs() > 0.5 {
            let k = 1.0 - (-dt * SCROLL_RATE).exp();
            self.scroll_pos += (self.scroll_target - self.scroll_pos) * k;
        } else {
            self.scroll_pos = self.scroll_target;
        }
        self.scroll.set_offset(self.scroll_pos.round() as u32);

        // hover / press / click through GhostEngine's interaction model
        let (bounds, enabled) = self.screen_bounds();
        let events = self.inter.update(
            pointer,
            input.left_mouse_pressed,
            input.left_mouse_released,
            &enabled,
            &bounds,
        );
        let clicked_index = events.clicked;
        let clicked = clicked_index.map(|index| self.hits[index].action);
        self.update_fades(dt);
        let pressed = self
            .inter
            .hovered()
            .is_some_and(|i| self.inter.is_pressed(i));
        if let Some(index) = clicked_index {
            // A pointer activation also establishes the keyboard starting point,
            // so the next Tab continues from the control the user just used.
            self.keyboard_focus = Some(index);
        }
        if let Some(action) = clicked {
            self.apply(action);
        }

        self.blit(fb);
        if let Some(alpha_value) = self.page_fade_alpha() {
            fb_fill(
                fb,
                self.side_px(),
                0,
                self.win_w - self.side_px(),
                self.win_h,
                Color::rgba(gfx::BG.r, gfx::BG.g, gfx::BG.b, alpha_value),
            );
        }

        // Floating friends button (hidden while its drawer is open).
        if self.account_tokens.is_some()
            && self.page != Page::Account
            && !self.friends_panel_open
            && !self.login_prompt_open
            && self.pending_remove.is_none()
            && self.pending_remove_location.is_none()
        {
            let scale = self.lay.scale;
            let (bx, by, bw, bh) = pages::friends_button_rect(&self.lay);
            let px = |value: i32| (value as f32 * scale).round() as i32;
            let at = (px(bx), px(by), px(bx + bw) - px(bx), px(by + bh) - px(by));
            let pending = self
                .account_friend_requests
                .iter()
                .filter(|request| !request.requested_by_me)
                .count();
            self.overlay_scaled(fb, at, 1.0, scale, |painter| {
                pages::friends_button_overlay(painter, pending, false);
            });
        }

        // The category list of the settings stays in place while the content
        // scrolls beside it (it is drawn here, not in the scrolled page image).
        if self.page == Page::Settings {
            if let Some((nx, ny, nw, nh)) = pages::settings_nav_pinned(&self.lay) {
                let scale = self.lay.scale;
                let px = |value: i32| (value as f32 * scale).round() as i32;
                // Once the title has scrolled away, the list rides up to the top.
                let off = self.scroll.offset() as i32;
                let top = (px(ny) - off).max(px(20));
                let dy = top - px(ny);
                let delta = dy - self.settings_nav_dy;
                if delta != 0 {
                    for hit in &mut self.hits {
                        if matches!(hit.action, Action::SelectSettingsCategory(_)) {
                            hit.rect.y = (hit.rect.y as i32 + delta).max(0) as u32;
                        }
                    }
                    self.settings_nav_dy = dy;
                }
                let at = (px(nx), top, px(nx + nw) - px(nx), px(ny + nh) - px(ny));
                let selected = self.settings_category;
                self.overlay_scaled(fb, at, 1.0, scale, |painter| {
                    pages::settings_nav_overlay(painter, selected);
                });
            }
        }

        if clicked.is_none() {
            self.paint_fades(fb, pressed);
        }
        if let Some(index) = self.keyboard_focus {
            if let Some(hit) = self.hits.get(index) {
                if let Some(r) = self.screen_rect(hit.rect, hit.fixed) {
                    fill_rr(fb, r, hit.radius, Color::rgba(185, 162, 255, 22));
                    stroke_rr(fb, r, hit.radius, Color::rgba(222, 208, 255, 245));
                    stroke_rr(
                        fb,
                        inset(r, 1),
                        hit.radius.saturating_sub(1),
                        Color::rgba(185, 162, 255, 140),
                    );
                }
            }
        }

        // overlay scrollbar, visible while the pointer is over the content or the page is moving
        let moving = (self.scroll_target - self.scroll_pos).abs() > 0.5;
        if self.scroll.is_scrollable() && (in_main || moving) {
            let (vh, max) = (self.win_h as f32, self.scroll.max_offset() as f32);
            let thumb = ((vh * vh / (vh + max)) as u32).max(48);
            let travel = (self.win_h as u32).saturating_sub(thumb + 8);
            let y = 4 + (self.scroll.offset() as f32 / max.max(1.0) * travel as f32) as u32;
            fill_rr(
                fb,
                Rect::new(self.win_w as u32 - 10, y, 6, thumb),
                3,
                Color::rgba(185, 162, 255, 120),
            );
        }
    }

    fn draw_toast(&self, fb: &mut Framebuffer) {
        let Some(toast) = &self.toast else { return };
        let age = toast.born.elapsed().as_secs_f32();
        let opacity = toast_opacity(age, toast.life());
        if opacity <= 0.0 {
            return;
        }
        let mut probe = Painter::new(1, 1, self.fonts).with_locale(self.desktop_settings.locale);
        let scale = self.lay.scale;
        let logical_w = (self.win_w as f32 / scale).round() as i32;
        let max_w = (logical_w - self.lay.side_w - 32).clamp(120, 540);
        let text_w = max_w - 72;
        let lines = probe
            .wrap(&toast.text, 13.0, W::Med, text_w)
            .len()
            .clamp(1, 3) as i32;
        let wide = lines > 1 || probe.width(&toast.text, 13.0, W::Med) > text_w as f32;
        let w = if wide {
            max_w
        } else {
            (probe.width(&toast.text, 13.0, W::Med).round() as i32 + 72).max(220)
        };
        let h = (lines * 20 + 28).max(56);
        let slide = ((1.0 - ease_out(age / 0.22)) * 14.0).round() as i32;
        let (x, y) = (
            self.lay.side_w + 12,
            (self.win_h as f32 / scale).round() as i32 - 12 - h + slide,
        );
        let (accent, soft, icon) = match toast.kind {
            ToastKind::Success => (gfx::GREEN, gfx::GREEN_DARK, Icon::Check),
            ToastKind::Error => (gfx::RED, gfx::RED_DARK, Icon::Alert),
            ToastKind::Info => (gfx::VIO, gfx::ACT, Icon::Info),
        };
        let text = toast.text.clone();
        let px = |value: i32| (value as f32 * scale).round() as i32;
        self.overlay_scaled(
            fb,
            (px(x - 20), px(y - 12), px(w + 40), px(h + 40)),
            opacity,
            scale,
            move |p| {
                p.shadow(20, 12, w, h, 16, 14, 150);
                p.rrect(20, 12, w, h, 16, gfx::PANEL_HI);
                p.rrect_line(20, 12, w, h, 16, alpha(accent, 130));
                p.circle(20 + 34, 12 + h / 2, 15, soft);
                p.icon(icon, 20 + 34 - 8, 12 + h / 2 - 8, 16, accent, soft);
                p.paragraph(
                    20 + 62,
                    12 + (h - lines * 20) / 2,
                    text_w,
                    20,
                    &text,
                    13.0,
                    W::Med,
                    gfx::TXT,
                    3,
                );
            },
        );
    }

    // ------------------------------------------------------------ stats overlay
    fn chip_rect(&self) -> Rect {
        let px = |value: i32| (value as f32 * self.lay.scale).round() as u32;
        Rect::new(
            self.win_w as u32 - px(12 + 250),
            self.win_h as u32 - px(12 + 34),
            px(250),
            px(34),
        )
    }

    fn stats_panel_scale(&self) -> f32 {
        fit_stats_panel_scale(
            self.win_w.max(0) as u32,
            self.win_h.max(0) as u32,
            self.lay.scale,
        )
    }

    fn panel_rect(&self) -> Rect {
        let scale = self.stats_panel_scale();
        let px = |value: i32| (value as f32 * scale).round() as u32;
        let x = (self.win_w as u32).saturating_sub(px(12 + PANEL_W));
        let y = (self.win_h as u32)
            .saturating_sub(px(12 + 34 + 8 + PANEL_H))
            .max(px(8));
        Rect::new(x, y, px(PANEL_W), px(PANEL_H))
    }

    fn bench_button(&self) -> Rect {
        let p = self.panel_rect();
        let px = |value: i32| (value as f32 * self.stats_panel_scale()).round() as u32;
        Rect::new(
            p.x + px(20),
            p.y + px(PANEL_H - 20 - 44 - 44),
            px(200),
            px(44),
        )
    }

    fn avg_frame_ms(&self) -> f64 {
        if self.frame_ms.is_empty() {
            0.0
        } else {
            self.frame_ms.iter().sum::<f64>() / self.frame_ms.len() as f64
        }
    }

    /// Measures page rendering and full frames on this machine (blocks for ~1-3 s).
    fn run_bench(&mut self, fb: &mut Framebuffer) {
        let n = 10;
        let mut times = Vec::new();
        for _ in 0..n {
            let t = Instant::now();
            self.render(false);
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let idle = InputState::default();
        let frames = 200;
        let t = Instant::now();
        for _ in 0..frames {
            self.draw_scene(fb, &idle, false, 0.016);
        }
        let frame_avg = t.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
        self.bench = Some(Bench {
            page_avg: times.iter().sum::<f64>() / f64::from(n),
            page_min: times.iter().cloned().fold(f64::MAX, f64::min),
            page_max: times.iter().cloned().fold(0.0, f64::max),
            page_n: n,
            frame_avg,
            frame_n: frames,
        });
    }

    fn draw_overlay(&self, fb: &mut Framebuffer) {
        let avg = self.avg_frame_ms();
        let fps_text = if avg > 0.0 {
            format!("{:.0} FPS", 1000.0 / avg)
        } else {
            crate::locale::translate("app.idle", self.desktop_settings.locale)
        };
        let chip = self.chip_rect();
        let label = format!("GhostEngine · {:.1} ms · {fps_text}", self.work_ms);
        let scale = self.lay.scale;
        let px = |value: i32| (value as f32 * scale).round() as i32;
        self.overlay_scaled(
            fb,
            (chip.x as i32, chip.y as i32, px(250), px(34)),
            1.0,
            scale,
            |c| {
                c.rrect(0, 0, 250, 34, 17, gfx::ACT);
                c.rrect_line(0, 0, 250, 34, 17, alpha(gfx::VIO, 200));
                c.circle(18, 17, 5, gfx::GREEN);
                c.text(32, 0, 34, &label, 13.0, W::Semi, gfx::ACT_TXT);
            },
        );
        if !self.stats_open {
            return;
        }
        let stats = self.covers.stats();
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let fps = if avg > 0.0 { 1000.0 / avg } else { 0.0 };
        let rows = [
            (
                "app.animation_frame_time_60_frame",
                if avg > 0.0 {
                    format!("{avg:.2} ms · {fps:.0} FPS")
                } else {
                    "app.no_animation_running".to_owned()
                },
            ),
            ("app.last_frame_workload", format!("{:.2} ms", self.work_ms)),
            ("app.last_page_render", format!("{:.0} ms", self.page_ms)),
            (
                "app.framebuffer",
                format!(
                    "{}×{} RGBA · {:.1} MB",
                    self.win_w,
                    self.win_h,
                    f64::from(self.win_w * self.win_h * 4) / 1_048_576.0
                ),
            ),
            (
                "app.decoded_images",
                crate::locale::translate("app.files_ms", self.desktop_settings.locale)
                    .replace("{count}", &self.covers.files.to_string())
                    .replace("{time}", &format!("{:.0}", self.covers.decode_ms)),
            ),
            (
                "app.texture_cache",
                crate::locale::translate("app.entries_mb", self.desktop_settings.locale)
                    .replace("{count}", &stats.entries.to_string())
                    .replace(
                        "{size}",
                        &format!("{:.1}", stats.used_bytes as f64 / 1_048_576.0),
                    ),
            ),
            ("app.available_cpu_threads", format!("{threads}")),
        ];
        let bench_label = self.bench;
        let panel = self.panel_rect();
        let panel_scale = self.stats_panel_scale();
        let panel_px = |value: i32| (value as f32 * panel_scale).round() as i32;
        let by = ((self.bench_button().y - panel.y) as f32 / panel_scale).round() as i32;
        self.overlay_scaled(
            fb,
            (
                panel.x as i32,
                panel.y as i32,
                panel_px(PANEL_W),
                panel_px(PANEL_H),
            ),
            1.0,
            panel_scale,
            |p| {
                p.shadow(0, 0, PANEL_W, PANEL_H, 18, 8, 60);
                p.rrect(0, 0, PANEL_W, PANEL_H, 18, gfx::PANEL);
                p.rrect_line(0, 0, PANEL_W, PANEL_H, 18, alpha(gfx::VIO, 200));
                p.text(
                    20,
                    16,
                    28,
                    "app.ghostengine_live_metrics",
                    17.0,
                    W::Disp,
                    gfx::TXT,
                );
                let mut y = 56;
                for (k, v) in &rows {
                    p.fill(20, y, PANEL_W - 40, 1, gfx::LINE);
                    p.text(20, y + 1, 26, k, 12.5, W::Reg, gfx::MUT);
                    p.text_right(PANEL_W - 20, y + 1, 26, v, 12.5, W::Med, gfx::TXT);
                    y += 28;
                }
                y += 10;
                p.text(
                    20,
                    y,
                    18,
                    "app.engine_features_used_here",
                    11.0,
                    W::Semi,
                    gfx::MUT,
                );
                y += 22;
                for line in [
                    "app.anti_aliased_rounded_rectangles_circles",
                    "app.linear_radial_gradients_gaussian_blur",
                    "app.png_jpeg_decoding_texturecache_mipmaps",
                    "app.opentype_text_shaping_in_5",
                    "app.scrollviewport_uiinteraction_desktophost_hostruncontrol",
                ] {
                    p.text(20, y, 18, line, 12.0, W::Reg, gfx::SOFT);
                    y += 19;
                }
                p.rrect(20, by, 200, 44, 12, gfx::VIO);
                let label = "app.run_benchmark";
                let tw = p.width(label, 14.0, W::Semi).round() as i32;
                p.text(
                    20 + (200 - tw) / 2,
                    by,
                    44,
                    label,
                    14.0,
                    W::Semi,
                    gfx::VIO_DARK,
                );
                let (l1, l2) = match bench_label {
                    Some(b) => (
                        crate::locale::translate(
                            "app.page_render_ms_min_max",
                            self.desktop_settings.locale,
                        )
                        .replace("{avg}", &format!("{:.0}", b.page_avg))
                        .replace("{min}", &format!("{:.0}", b.page_min))
                        .replace("{max}", &format!("{:.0}", b.page_max))
                        .replace("{count}", &b.page_n.to_string()),
                        crate::locale::translate(
                            "app.full_frame_ms_fps_frames",
                            self.desktop_settings.locale,
                        )
                        .replace("{ms}", &format!("{:.2}", b.frame_avg))
                        .replace("{fps}", &format!("{:.0}", 1000.0 / b.frame_avg))
                        .replace("{frames}", &b.frame_n.to_string()),
                    ),
                    None => (
                        "app.measure_rendering_on_this_machine".to_owned(),
                        String::new(),
                    ),
                };
                p.text(20, by + 52, 18, &l1, 12.0, W::Reg, gfx::SOFT);
                p.text(20, by + 70, 18, &l2, 12.0, W::Reg, gfx::SOFT);
            },
        );
    }

    // -------------------------------------------------------------------- input
    fn update_family_child_policy(
        &mut self,
        index: usize,
        toggle: Option<FamilyPolicyField>,
        maximum_age_category: Option<i16>,
    ) {
        if !self.account_mfa_fresh() {
            self.account_error = Some(
                "Confirme récemment ton authentificateur avant de modifier les règles familiales."
                    .to_owned(),
            );
            self.render(false);
            return;
        }
        let Some((family_id, child_account_id, mut policy)) = (|| {
            let member = self.account_family_members.get(index)?;
            let guardian = self.account_family_members.iter().any(|candidate| {
                candidate.family_id == member.family_id
                    && candidate.role == "guardian"
                    && candidate.status == "active"
                    && candidate.handle.as_deref() == Some(self.account_social_handle.as_str())
            });
            if !guardian || member.role != "child" || member.status != "active" {
                return None;
            }
            Some((
                member.family_id,
                member.account_id,
                crate::account_client::FamilyChildPolicy {
                    maximum_age_category: member.maximum_age_category.unwrap_or(12),
                    allow_profile_discovery: member.allow_profile_discovery.unwrap_or(false),
                    allow_friend_requests: member.allow_friend_requests.unwrap_or(false),
                    allow_chat: member.allow_chat.unwrap_or(false),
                    allow_external_connections: member.allow_external_connections.unwrap_or(false),
                    allow_mature_content: member.allow_mature_content.unwrap_or(false),
                    require_purchase_approval: member.require_purchase_approval.unwrap_or(true),
                },
            ))
        })() else {
            self.account_error = Some("Tu n'es pas autorisé à modifier cette règle familiale.".to_owned());
            self.render(false);
            return;
        };
        if let Some(age) = maximum_age_category {
            if !(12..=18).contains(&age) {
                self.account_error = Some("La catégorie d'âge doit être comprise entre 12 et 18.".to_owned());
                self.render(false);
                return;
            }
            policy.maximum_age_category = age;
        }
        if let Some(field) = toggle {
            match field {
                FamilyPolicyField::ProfileDiscovery => {
                    policy.allow_profile_discovery = !policy.allow_profile_discovery;
                }
                FamilyPolicyField::FriendRequests => {
                    policy.allow_friend_requests = !policy.allow_friend_requests;
                }
                FamilyPolicyField::Chat => policy.allow_chat = !policy.allow_chat,
                FamilyPolicyField::ExternalConnections => {
                    policy.allow_external_connections = !policy.allow_external_connections;
                }
                FamilyPolicyField::MatureContent => {
                    policy.allow_mature_content = !policy.allow_mature_content;
                }
                FamilyPolicyField::PurchaseApproval => {
                    policy.require_purchase_approval = !policy.require_purchase_approval;
                }
            }
        }
        self.account_error = None;
        self.start_family_action(FamilyOperation::UpdatePolicy {
            family_id,
            child_account_id,
            policy,
        });
    }

    fn start_family_action(&mut self, operation: FamilyOperation) {
        let Some(access_token) = self
            .account_tokens
            .as_ref()
            .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
        else {
            self.account_error = Some("Connecte-toi pour gérer ton espace familial.".to_owned());
            return;
        };
        self.start_account_task(AccountTask::FamilyAction {
            access_token,
            operation,
        });
    }

    fn start_social_friend_action(&mut self, handle: String, operation: SocialFriendOperation) {
        let Some(access_token) = self
            .account_tokens
            .as_ref()
            .map(|tokens| Zeroizing::new(tokens.access_token.clone()))
        else {
            self.account_error = Some("app.connecte_toi_pour_gerer_tes_amis".to_owned());
            self.render(false);
            return;
        };
        self.account_input = None;
        self.start_account_task(AccountTask::FriendAction {
            access_token,
            handle,
            operation,
        });
    }

    fn handle_text_input(&mut self, input: &InputState) {
        // Account forms are immutable while their background request is active.
        // This avoids silently accumulating stale credentials/codes for the next action.
        if self.account_loading {
            return;
        }
        if let Some(field) = self.account_input {
            let max_chars = match field {
                pages::AccountField::Email => 254,
                pages::AccountField::Password | pages::AccountField::PasswordConfirm => 1024,
                pages::AccountField::RegisterDisplayName => 80,
                pages::AccountField::RegisterFirstName | pages::AccountField::RegisterLastName => {
                    80
                }
                pages::AccountField::RegisterHandle => 24,
                pages::AccountField::Proof => {
                    if self.account_stage == pages::AccountStage::VerifyEmail {
                        6
                    } else if self.account_tokens.is_some() {
                        1024
                    } else {
                        512
                    }
                }
                pages::AccountField::Code => {
                    if self.account_stage == pages::AccountStage::LoginRecovery {
                        40
                    } else {
                        8
                    }
                }
                pages::AccountField::SocialHandle => 24,
                pages::AccountField::SocialBio => 280,
                pages::AccountField::FriendHandle => 24,
            };
            let mut changed = false;
            {
                let target = match field {
                    pages::AccountField::Email => &mut self.account_email,
                    pages::AccountField::Password => &mut *self.account_password,
                    pages::AccountField::PasswordConfirm => {
                        &mut *self.account_register_password_confirm
                    }
                    pages::AccountField::RegisterDisplayName => {
                        &mut self.account_register_display_name
                    }
                    pages::AccountField::RegisterFirstName => &mut self.account_register_first_name,
                    pages::AccountField::RegisterLastName => &mut self.account_register_last_name,
                    pages::AccountField::RegisterHandle => &mut self.account_register_handle,
                    pages::AccountField::Proof => &mut *self.account_proof,
                    pages::AccountField::Code => &mut *self.account_code,
                    pages::AccountField::SocialHandle => &mut self.account_social_handle,
                    pages::AccountField::SocialBio => &mut self.account_social_bio,
                    pages::AccountField::FriendHandle => &mut self.account_friend_handle,
                };
                if input.backspace_pressed {
                    changed |= target.pop().is_some();
                }
                let mut insert = |value: &str| {
                    let filtered = if field == pages::AccountField::Code
                        && self.account_stage != pages::AccountStage::LoginRecovery
                    {
                        value
                            .chars()
                            .filter(char::is_ascii_digit)
                            .collect::<String>()
                    } else if field == pages::AccountField::RegisterHandle {
                        value
                            .chars()
                            .filter(|character| {
                                character.is_ascii_alphanumeric() || *character == '_'
                            })
                            .collect::<String>()
                    } else {
                        value.to_owned()
                    };
                    changed |= append_text_bounded(target, &filtered, max_chars);
                };
                if input.paste_pressed {
                    if let Some(value) = input.clipboard_text.as_deref() {
                        insert(value);
                    }
                }
                if !input.text_events.is_empty() {
                    for event in &input.text_events {
                        match event {
                            ghostengine::TextInputEvent::Insert(value)
                            | ghostengine::TextInputEvent::CompositionCommit(value) => {
                                insert(value)
                            }
                            ghostengine::TextInputEvent::CompositionUpdate(_)
                            | ghostengine::TextInputEvent::CompositionCancel => {}
                        }
                    }
                } else {
                    for character in &input.pressed_characters {
                        insert(&character.to_string());
                    }
                }
            }
            if changed && field == pages::AccountField::RegisterHandle {
                // A handle edit invalidates every result tied to the previous value.
                // Keep the registration button gated until the new handle is checked.
                self.account_register_handle_available = None;
                self.account_register_handle_suggestions.clear();
                self.account_status = None;
                self.account_error = None;
            }
            if changed
                && field == pages::AccountField::RegisterDisplayName
                && !self.account_register_handle_touched
            {
                self.account_register_handle = self
                    .account_register_display_name
                    .chars()
                    .map(|character| {
                        if character.is_ascii_alphanumeric() {
                            character.to_ascii_lowercase()
                        } else if character.is_whitespace() || character == '-' {
                            '_'
                        } else {
                            '\0'
                        }
                    })
                    .filter(|character| *character != '\0')
                    .take(24)
                    .collect();
                self.account_register_handle_available = None;
                self.account_register_handle_suggestions.clear();
            }
            if input.enter_pressed {
                let next_action = match field {
                    pages::AccountField::Email => Some(
                        if self.account_stage == pages::AccountStage::ForgotPassword {
                            Action::AccountSendReset
                        } else if self.account_stage == pages::AccountStage::Register {
                            Action::AccountRegisterNext
                        } else {
                            Action::FocusAccountPassword
                        },
                    ),
                    pages::AccountField::Password => {
                        Some(if self.account_stage == pages::AccountStage::Register {
                            Action::FocusAccountPasswordConfirm
                        } else if self.account_tokens.is_some() {
                            Action::FocusAccountProof
                        } else {
                            match self.account_stage {
                                pages::AccountStage::Register => Action::AccountSubmitRegistration,
                                pages::AccountStage::SetupTotp => Action::AccountRecoverTotp,
                                pages::AccountStage::ResetPassword => Action::AccountConfirmReset,
                                _ => Action::AccountSubmitLogin,
                            }
                        })
                    }
                    pages::AccountField::PasswordConfirm => Some(Action::AccountRegisterNext),
                    pages::AccountField::RegisterFirstName => Some(Action::FocusRegisterLastName),
                    pages::AccountField::RegisterLastName => Some(Action::FocusRegisterDisplayName),
                    pages::AccountField::RegisterDisplayName => Some(Action::FocusRegisterHandle),
                    pages::AccountField::RegisterHandle => Some(Action::AccountSubmitRegistration),
                    pages::AccountField::Proof => Some(if self.account_tokens.is_some() {
                        Action::AccountChangePassword
                    } else if self.account_stage == pages::AccountStage::ResetPassword {
                        Action::FocusAccountPassword
                    } else {
                        Action::AccountVerifyEmail
                    }),
                    pages::AccountField::Code => Some(match self.account_stage {
                        pages::AccountStage::LoginTotp => Action::AccountSubmitTotpLogin,
                        pages::AccountStage::LoginRecovery => Action::AccountSubmitRecoveryLogin,
                        pages::AccountStage::SignedIn => Action::AccountReauthenticate,
                        _ => Action::AccountConfirmTotp,
                    }),
                    pages::AccountField::SocialHandle | pages::AccountField::SocialBio => {
                        Some(Action::AccountSaveSocialProfile)
                    }
                    pages::AccountField::FriendHandle => Some(Action::AccountRequestFriend),
                };
                if let Some(action) = next_action {
                    self.apply(action);
                    return;
                }
            }
            if changed {
                self.render(false);
            }
            return;
        }
        if self.accent_hex_focused {
            let mut next = self.accent_hex_draft.clone();
            let mut changed = false;
            if input.backspace_pressed {
                changed |= next.pop().is_some();
            }
            let mut insert = |value: &str| {
                for character in value
                    .chars()
                    .filter(|character| character.is_ascii_hexdigit())
                {
                    if next.len() == 6 {
                        break;
                    }
                    next.push(character.to_ascii_uppercase());
                    changed = true;
                }
            };
            if input.paste_pressed {
                if let Some(value) = input.clipboard_text.as_deref() {
                    insert(value.trim().trim_start_matches('#'));
                }
            }
            if !input.text_events.is_empty() {
                for event in &input.text_events {
                    match event {
                        ghostengine::TextInputEvent::Insert(value)
                        | ghostengine::TextInputEvent::CompositionCommit(value) => insert(value),
                        ghostengine::TextInputEvent::CompositionUpdate(_)
                        | ghostengine::TextInputEvent::CompositionCancel => {}
                    }
                }
            } else {
                for character in &input.pressed_characters {
                    insert(&character.to_string());
                }
            }
            self.accent_hex_draft = next;
            let submitted = input.enter_pressed;
            if submitted && self.accent_hex_draft.len() == 6 {
                if let Ok(color) = u32::from_str_radix(&self.accent_hex_draft, 16) {
                    self.desktop_settings.accent_color = color;
                    self.persist_desktop_settings();
                    self.accent_hex_focused = false;
                }
            }
            if changed || submitted {
                self.render(false);
            }
            return;
        }
        if !self.search_focused && !self.store_search_focused && !self.executable_focused {
            return;
        }
        let mut changed = false;
        let searching = self.search_focused;
        let store_searching = self.store_search_focused;
        let max_chars = if searching || store_searching {
            MAX_SEARCH_QUERY_CHARS
        } else {
            MAX_EXECUTABLE_PATH_CHARS
        };
        let target = if searching {
            &mut self.search_query
        } else if store_searching {
            &mut self.store_query
        } else {
            &mut self.executable_draft
        };
        if input.backspace_pressed {
            changed |= target.pop().is_some();
        }
        if input.paste_pressed {
            if let Some(text) = input.clipboard_text.as_deref() {
                changed |= append_text_bounded(target, text, max_chars);
            }
        }
        if !input.text_events.is_empty() {
            for event in &input.text_events {
                match event {
                    ghostengine::TextInputEvent::Insert(text)
                    | ghostengine::TextInputEvent::CompositionCommit(text) => {
                        changed |= append_text_bounded(target, text, max_chars);
                    }
                    ghostengine::TextInputEvent::CompositionUpdate(_)
                    | ghostengine::TextInputEvent::CompositionCancel => {}
                }
            }
        } else {
            for character in &input.pressed_characters {
                changed |= append_text_bounded(target, &character.to_string(), max_chars);
            }
        }
        if searching && changed {
            self.library_limit = PAGE_SIZE;
        }
        if store_searching && changed {
            self.store_result_limit = PAGE_SIZE;
        }
        let submitted = input.enter_pressed && (searching || store_searching);
        if submitted {
            self.search_focused = false;
            self.store_search_focused = false;
        }
        if changed || submitted {
            if submitted && store_searching {
                self.store_results.clear();
                self.start_store_task(false);
            } else if changed && store_searching && self.page == Page::Store {
                // Typing must not repaint up to 48 game covers on every keypress.
                self.redraw_store_search_only();
            } else {
                self.render(false);
            }
        }
    }

    fn handle_tab(&mut self, input: &InputState) {
        self.keyboard_focus =
            if self.pending_remove.is_some() || self.pending_remove_location.is_some() {
                next_modal_focus_index(&self.hits, self.keyboard_focus, input.shift_down)
            } else {
                next_focus_index(self.keyboard_focus, self.hits.len(), input.shift_down)
            };
        if let Some(next) = self.keyboard_focus {
            self.ensure_visible(next);
        }
    }

    /// Drains scan messages; renders at most once per call.
    fn poll_scan(&mut self) {
        let mut dirty = false;
        loop {
            let message = match self
                .scan_receiver
                .as_ref()
                .map(|receiver| receiver.try_recv())
            {
                Some(Ok(message)) => message,
                Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                    self.finish_scan_state();
                    self.notify(ToastKind::Error, "app.la_detection_des_jeux_s_est");
                    dirty = true;
                    break;
                }
                Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => break,
            };
            dirty = true;
            match message {
                ScanMessage::Progress(progress) => self.scan_progress = Some(progress),
                ScanMessage::Finished(outcome) => {
                    self.finish_scan_state();
                    // Match the CLI's identity-first rules: equal paths on different
                    // platforms or with distinct known IDs must remain separate entries.
                    let detected = deduplicate_detected_games(&self.games, outcome.games);
                    let count = detected.len();
                    self.detected_games = detected;
                    self.scan_found = Some(count);
                    if outcome.cancelled {
                        self.notify(
                            ToastKind::Info,
                            crate::locale::tf(
                                "app.detection_annulee_installation_s_trouvee_s",
                                &[("count", &(count).to_string())],
                            ),
                        );
                    } else if count == 0 {
                        self.notify(
                            ToastKind::Info,
                            "app.detection_terminee_aucune_nouvelle_installation",
                        );
                    } else {
                        self.notify(
                            ToastKind::Success,
                            crate::locale::tf(
                                "app.installation_s_detectee_s_a_importer",
                                &[("count", &(count).to_string())],
                            ),
                        );
                    }
                    break;
                }
            }
        }
        if dirty {
            self.render(false);
        }
    }

    fn finish_scan_state(&mut self) {
        self.scan_receiver = None;
        self.scan_cancel = None;
        self.scan_in_progress = false;
        self.scan_progress = None;
    }

    /// Runs one frame: input -> state -> pixels. The result tells the window whether to
    /// close and whether another frame is needed right away (animation in progress).
    /// Takes a one-shot sensitive value requested by the account UI for native clipboard delivery.
    pub fn take_account_clipboard_request(&mut self) -> Option<Zeroizing<String>> {
        self.account_clipboard_request.take()
    }

    /// Reports native clipboard delivery without exposing the provisioning secret in logs.
    pub fn report_account_clipboard_result(&mut self, result: Result<(), String>) {
        self.account_status = Some(match result {
            Ok(()) => "app.uri_totp_copiee_dans_le_presse".to_owned(),
            Err(_) => "app.copie_impossible_le_presse_papiers_systeme".to_owned(),
        });
        self.render(false);
    }

    pub fn frame(&mut self, fb: &mut Framebuffer, input: &InputState) -> FrameOutcome {
        crate::locale::set_current(self.desktop_settings.locale);
        let start = Instant::now();
        let dt = self.last_frame.map_or(0.016, |last| {
            start.duration_since(last).as_secs_f32().min(0.1)
        });
        if let Some(last) = self.last_frame {
            let gap = start.duration_since(last).as_secs_f64() * 1000.0;
            // Gaps caused by waiting for input are not frame times.
            if gap < 100.0 {
                self.frame_ms.push_back(gap);
                if self.frame_ms.len() > 60 {
                    self.frame_ms.pop_front();
                }
            }
        }
        self.last_frame = Some(start);

        let (w, h) = (fb.width() as i32, fb.height() as i32);
        if w < MIN_W as i32 || h < MIN_H as i32 {
            return FrameOutcome::idle();
        }
        if (w, h) != (self.win_w, self.win_h) || self.content.width() != fb.width() {
            self.resize(w, h);
        }

        self.poll_library_load();
        self.poll_core_mutation();
        self.poll_store_task();
        self.poll_scan();
        self.poll_update_task();
        self.poll_account_task();

        // Core discovers missing executables asynchronously. Keep the visible
        // library synchronized so newly persisted paths become launchable
        // without requiring the user to close and reopen Amethys.
        if self.page == Page::Library
            && !self.library_loading
            && !self.mutation_in_progress
            && self.statuses.iter().any(|status| {
                matches!(
                    status.kind,
                    status::StatusKind::NeedsExecutable | status::StatusKind::InvalidExecutable
                )
            })
            && start.duration_since(self.last_auto_library_refresh)
                >= std::time::Duration::from_secs(8)
        {
            self.last_auto_library_refresh = start;
            self.start_library_request(true);
            self.library_silent_refresh = true;
        }

        let escape = input.escape_down && !self.esc_was_down;
        self.esc_was_down = input.escape_down;
        if escape {
            if self.scan_in_progress {
                if let Some(cancel) = &self.scan_cancel {
                    cancel.store(true, Ordering::Relaxed);
                    self.notify(ToastKind::Info, "app.annulation_de_la_detection_demandee");
                }
            } else if self.login_prompt_open {
                self.dismiss_login_prompt();
                self.render(false);
            } else if self.page == Page::Account && self.account_input.is_none() {
                self.apply(Action::CloseAccountWindow);
            } else if self.friends_panel_open {
                self.friends_panel_open = false;
                self.friends_add_open = false;
                self.render(false);
            } else if self.account_menu_open {
                self.account_menu_open = false;
                self.render(false);
            } else if self.pending_remove.is_some() || self.pending_remove_location.is_some() {
                self.pending_remove = None;
                self.pending_remove_location = None;
                self.keyboard_focus = None;
                self.render(false);
            } else if self.editing_executable {
                // Escape discards the draft and restores the executable saved by Core.
                self.apply(Action::CancelExecutableEdit);
            } else if self.account_input.is_some() {
                self.account_input = None;
                self.render(false);
            } else if self.accent_hex_focused {
                self.accent_hex_focused = false;
                self.accent_hex_draft = format!("{:06X}", self.desktop_settings.accent_color);
                self.render(false);
            } else if self.search_focused || self.store_search_focused {
                self.search_focused = false;
                self.store_search_focused = false;
                self.render(false);
            } else if self.stats_open {
                self.stats_open = false;
            } else if self.page == Page::StoreProduct {
                self.apply(Action::BackToStore);
            } else if self.page == Page::Product {
                self.apply(Action::Go(Page::Library));
            } else {
                return FrameOutcome::quit();
            }
        }

        let had_text_focus = self.search_focused
            || self.executable_focused
            || self.accent_hex_focused
            || self.account_input.is_some();
        self.handle_text_input(input);
        if input.tab_pressed {
            if self.search_focused {
                // Leave the search field and move focus to the next actionable control
                // in the same key press, rather than requiring a second Tab.
                self.search_focused = false;
                self.render(false);
                self.handle_tab(input);
            } else if self.executable_focused {
                // Keep edit mode active while moving keyboard focus from the text field
                // to Save (Tab) or Cancel (Shift+Tab).
                self.executable_focused = false;
                self.render(false);
                let target = if input.shift_down {
                    Action::CancelExecutableEdit
                } else {
                    Action::SaveExecutable
                };
                if let Some(index) = self.hits.iter().position(|hit| hit.action == target) {
                    self.keyboard_focus = Some(index);
                    self.ensure_visible(index);
                }
            } else if self.account_input.is_some() {
                self.account_input = None;
                self.render(false);
                self.handle_tab(input);
            } else if self.accent_hex_focused {
                self.accent_hex_focused = false;
                self.accent_hex_draft = format!("{:06X}", self.desktop_settings.accent_color);
                self.render(false);
                self.handle_tab(input);
            } else if !had_text_focus {
                self.handle_tab(input);
            }
        }
        if input.enter_pressed && self.executable_focused {
            // Enter submits the executable field just like the Save button.
            self.apply(Action::SaveExecutable);
        } else if input.enter_pressed
            && !had_text_focus
            && !self.search_focused
            && !self.executable_focused
        {
            if let Some(action) = self
                .keyboard_focus
                .and_then(|i| self.hits.get(i))
                .map(|h| h.action)
            {
                self.apply(action);
            }
        }

        let pointer = input.mouse_position;
        let over_chip = pointer.is_some_and(|p| self.chip_rect().contains(p));
        let over_panel = self.stats_open && pointer.is_some_and(|p| self.panel_rect().contains(p));
        let mut bench_now = false;
        if input.left_mouse_pressed {
            if over_chip {
                self.stats_open = !self.stats_open;
            } else if over_panel && pointer.is_some_and(|p| self.bench_button().contains(p)) {
                bench_now = true;
            }
        }
        self.draw_scene(fb, input, over_chip || over_panel, dt);
        if bench_now {
            self.run_bench(fb);
            self.draw_scene(fb, &InputState::default(), false, 0.016);
        }
        self.draw_toast(fb);
        if self
            .toast
            .as_ref()
            .is_some_and(|t| t.born.elapsed().as_secs_f32() > t.life())
        {
            self.toast = None;
        }
        self.draw_overlay(fb);
        if !bench_now {
            self.work_ms = start.elapsed().as_secs_f64() * 1000.0;
        }

        if self.quit_requested {
            return FrameOutcome::quit();
        }

        let animating = self.fades_animating()
            || (self.scroll_target - self.scroll_pos).abs() > 0.5
            || self.page_fade_alpha().is_some()
            || self.toast.is_some()
            || self.scan_in_progress
            || self.library_loading
            // Store workers are polled at the start of each frame. Keep frames
            // flowing while a request is active, otherwise an idle window can
            // stop polling before the result arrives.
            || self.store_loading
            || self.mutation_in_progress
            || self.update_busy;
        if animating {
            // The native host schedules the next frame without blocking this callback.
            FrameOutcome::animating()
        } else {
            FrameOutcome::idle()
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let keep_agent_running =
            self.desktop_settings.keep_agent_running_on_close && !self.force_stop_agent_on_close;
        if keep_agent_running {
            // Let an in-flight Core startup finish after the window closes.
            // Dropping the JoinHandle detaches this worker instead of cancelling it.
            drop(self.library_task.take());
        } else {
            // Prevent background work from starting a new agent during shutdown.
            crate::core_client::begin_desktop_shutdown();
            if let Some(task) = self.library_task.take() {
                let _ = task.join();
            }
        }
        crate::core_client::finish_desktop_session(keep_agent_running);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_genre_filter_zero_means_all_genres() {
        assert_eq!(store_genre_filter_value(0), None);
        assert_eq!(store_genre_filter_value(1), Some("Action"));
        assert_eq!(store_genre_filter_value(3), Some("Indie"));
        assert_eq!(
            store_genre_filter_value(pages::STORE_GENRE_FILTERS.len() + 1),
            None
        );
    }

    #[test]
    fn text_input_rejects_control_characters_and_respects_unicode_character_limits() {
        let mut value = String::new();
        assert!(append_text_bounded(&mut value, "été\n\u{0000} 🎮", 5));
        assert_eq!(value, "été 🎮");
        assert!(!append_text_bounded(&mut value, "overflow", 5));
        assert_eq!(value, "été 🎮");
    }

    #[test]
    fn text_input_limits_search_and_executable_fields_independently() {
        let mut query = String::new();
        assert!(append_text_bounded(
            &mut query,
            &"q".repeat(300),
            MAX_SEARCH_QUERY_CHARS
        ));
        assert_eq!(query.chars().count(), 256);
        assert!(!append_text_bounded(
            &mut query,
            "extra",
            MAX_SEARCH_QUERY_CHARS
        ));

        let mut executable = String::new();
        assert!(append_text_bounded(
            &mut executable,
            &"x".repeat(MAX_EXECUTABLE_PATH_CHARS + 100),
            MAX_EXECUTABLE_PATH_CHARS,
        ));
        assert_eq!(executable.chars().count(), 4_096);
    }

    #[test]
    fn bulk_import_failure_summary_reports_multiple_failures_and_bounds_each_detail() {
        let failed = ["One", "Two", "Three", "Four"].map(|name| {
            (
                amethys_discovery::DetectedGame {
                    platform_id: None,
                    name: name.to_owned(),
                    install_path: std::path::PathBuf::from(format!("/games/{name}")),
                    platform: "Tests",
                },
                format!("{name} error"),
            )
        });
        assert_eq!(
            bulk_import_failure_summary(&failed),
            "One : One error · Two : Two error · Three : Three error · + 1 autre(s)",
        );
        assert_eq!(bulk_import_failure_summary(&failed[..1]), "One : One error");

        let oversized = [(
            amethys_discovery::DetectedGame {
                platform_id: None,
                name: "Game ".repeat(100),
                install_path: std::path::PathBuf::from("/games/oversized"),
                platform: "Tests",
            },
            "system error ".repeat(200),
        )];
        let summary = bulk_import_failure_summary(&oversized);
        assert!(summary.chars().count() <= 48 + 3 + 160 + 1);
        assert!(summary.contains('…'));
        assert!(!summary.contains('\n'));
    }

    #[test]
    fn bulk_import_keeps_failed_installations_available_for_retry() {
        let detected = |name: &str| amethys_discovery::DetectedGame {
            platform_id: Some(name.to_owned()),
            name: name.to_owned(),
            install_path: std::path::PathBuf::from(format!("/games/{name}")),
            platform: "Tests",
        };
        let success = IpcGameEntry {
            id: "imported".to_owned(),
            name: "Imported".to_owned(),
            platform: "Tests".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/one".to_owned(),
            install_locations: Vec::new(),
            executable: None,
        };
        let (imported, failed) = partition_bulk_import_results(vec![
            (detected("one"), Ok(success)),
            (detected("two"), Err("database unavailable".to_owned())),
            (detected("three"), Err("invalid path".to_owned())),
        ]);
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].name, "one");
        assert_eq!(failed.len(), 2);
        assert_eq!(failed[0].0.name, "two");
        assert_eq!(failed[1].0.name, "three");
    }

    #[test]
    fn store_offline_state_reflects_failed_sync_even_when_cache_is_unavailable() {
        let successful_sync = StoreTaskResult::Synchronized(Ok(("42".to_owned(), 100)));
        assert!(!store_offline_after_result(true, &successful_sync));

        let cached_fallback = StoreTaskResult::SynchronizedFallback {
            sync_error: "network unavailable".to_owned(),
            result: Ok(Vec::new()),
            discovery_fallback: false,
        };
        assert!(store_offline_after_result(false, &cached_fallback));

        let unavailable_cache = StoreTaskResult::SynchronizedFallback {
            sync_error: "network unavailable".to_owned(),
            result: Err("cache unavailable".to_owned()),
            discovery_fallback: false,
        };
        assert!(
            store_offline_after_result(false, &unavailable_cache),
            "a failed network synchronization remains offline even when no cache can be displayed",
        );

        let ordinary_search = StoreTaskResult::Search(Ok(Vec::new()));
        assert!(store_offline_after_result(true, &ordinary_search));
    }

    #[test]
    fn store_navigation_retries_pending_refresh_after_leaving_the_store() {
        assert_eq!(
            store_navigation_refresh_action(true, false, true, true),
            Some(false),
            "a pending request must resume when the user returns to the Store",
        );
        assert_eq!(
            store_navigation_refresh_action(true, false, false, false),
            Some(true),
            "the first Store visit must synchronize the catalogue",
        );
        assert_eq!(
            store_navigation_refresh_action(true, true, true, true),
            None,
            "an active worker must not be duplicated",
        );
        assert_eq!(
            store_navigation_refresh_action(false, false, true, true),
            None,
            "navigation to another page must not start a Store request",
        );
        assert_eq!(
            store_navigation_refresh_action(true, false, false, true),
            None,
            "a current catalogue with no pending request needs no refresh",
        );
    }

    #[test]
    fn library_refresh_preserves_platform_filter_by_identity_when_platforms_change() {
        let game = |id: &str, platform: &str| IpcGameEntry {
            id: id.to_owned(),
            name: id.to_owned(),
            platform: platform.to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: format!("/games/{id}"),
            install_locations: Vec::new(),
            executable: None,
        };
        let previous = vec![game("steam", "Steam"), game("gog", "GOG")];
        // A newly detected Epic installation sorts before GOG and Steam.
        let refreshed = vec![
            game("steam", "Steam"),
            game("gog", "GOG"),
            game("epic", "Epic Games"),
        ];

        assert_eq!(
            library_filter_after_refresh(&previous, 2, &refreshed),
            3,
            "the Steam filter must follow its platform identity after indexes shift",
        );
        assert_eq!(library_filter_after_refresh(&previous, 1, &refreshed), 2);
        assert_eq!(library_filter_after_refresh(&previous, 0, &refreshed), 0);
        assert_eq!(
            library_filter_after_refresh(&previous, 2, &[game("epic", "Epic Games")]),
            0,
            "a removed platform filter must safely fall back to all games",
        );
        assert_eq!(
            library_filter_after_refresh(&previous, 99, &refreshed),
            0,
            "an invalid filter must not hide every game",
        );
    }

    #[test]
    fn desktop_settings_round_trip_and_reject_invalid_values() {
        let root =
            std::env::temp_dir().join(format!("amethys-desktop-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("settings directory");
        let path = root.join(DESKTOP_SETTINGS_FILE);

        assert_eq!(load_desktop_settings(&path), DesktopSettings::default());
        let expected = DesktopSettings {
            startup_page: 1,
            close_after_launch: true,
            keep_agent_running_on_close: true,
            confirm_before_remove: false,
            notifications_enabled: false,
            accent_color: 0x3366CC,
            custom_colors: [0; 8],
            custom_color_count: 0,
            locale: crate::locale::locale_index("en-US").expect("known locale"),
            currency: "CAD".to_owned(),
            pricing_country: "CA".to_owned(),
            login_prompt_snooze_until: 1_900_000_000,
        };
        save_desktop_settings(&path, &expected).expect("settings save");
        assert_eq!(load_desktop_settings(&path), expected);

        std::fs::write(
            &path,
            "schema=2\nstartup_page=9\nclose_after_launch=true\nconfirm_before_remove=false\nnotifications_enabled=false\n",
        )
        .expect("invalid startup page");
        assert_eq!(load_desktop_settings(&path), DesktopSettings::default());

        std::fs::write(
            &path,
            "schema=11\nstartup_page=1\nclose_after_launch=true\nconfirm_before_remove=false\nnotifications_enabled=true\n",
        )
        .expect("unknown schema");
        assert_eq!(load_desktop_settings(&path), DesktopSettings::default());

        std::fs::write(
            &path,
            "schema=2\nstartup_page=1\nclose_after_launch=true\nconfirm_before_remove=false\nnotifications_enabled=false\n",
        )
        .expect("legacy settings");
        let migrated = load_desktop_settings(&path);
        assert_eq!(migrated.startup_page, 1);
        assert!(!migrated.keep_agent_running_on_close);
        assert_eq!(migrated.accent_color, 0xB59BFF);
        assert_eq!(migrated.currency, "EUR");

        std::fs::write(
            &path,
            "schema=6\nstartup_page=0\nclose_after_launch=false\nconfirm_before_remove=true\nnotifications_enabled=true\nlocale=en-CA\n",
        )
        .expect("preference schema before independent currency");
        let migrated = load_desktop_settings(&path);
        assert_eq!(
            migrated.locale,
            crate::locale::locale_index("en-US").unwrap()
        );
        assert!(!migrated.keep_agent_running_on_close);
        assert_eq!(migrated.currency, "CAD");

        std::fs::write(
            &path,
            "schema=3\nstartup_page=0\nclose_after_launch=false\nconfirm_before_remove=true\nnotifications_enabled=true\naccent_color=1\nreduced_motion=false\n",
        )
        .expect("legacy blue accent");
        assert_eq!(load_desktop_settings(&path).accent_color, 0x75C8FF);

        std::fs::write(
            &path,
            "schema=4\nstartup_page=0\nclose_after_launch=false\nconfirm_before_remove=true\nnotifications_enabled=true\naccent_color=NOTHEX\nreduced_motion=false\n",
        )
        .expect("invalid RGB accent");
        assert_eq!(load_desktop_settings(&path), DesktopSettings::default());
        std::fs::remove_dir_all(root).expect("remove settings fixture");
    }

    #[test]
    fn settings_ready_count_uses_the_selected_installation_location() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-selected-ready-{}-{nonce}",
            std::process::id()
        ));
        let primary = root.join("primary");
        let secondary = root.join("secondary");
        std::fs::create_dir_all(&primary).expect("create primary installation");
        std::fs::create_dir_all(&secondary).expect("create secondary installation");
        let executable = secondary.join("game.exe");
        std::fs::write(&executable, b"fixture").expect("create secondary executable");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = std::fs::metadata(&executable)
                .expect("executable metadata")
                .permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&executable, permissions).expect("set executable permissions");
        }
        let game = IpcGameEntry {
            id: "selected-game".to_owned(),
            name: "Selected Game".to_owned(),
            platform: "Manual".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: primary.to_string_lossy().into_owned(),
            install_locations: vec![
                primary.to_string_lossy().into_owned(),
                secondary.to_string_lossy().into_owned(),
            ],
            executable: Some("game.exe".to_owned()),
        };

        assert_eq!(
            ready_game_count_for_selected_installations(
                std::slice::from_ref(&game),
                &HashMap::new()
            ),
            0,
            "the primary installation has no configured executable file",
        );
        let selected = HashMap::from([(game.id.clone(), secondary.to_string_lossy().into_owned())]);
        assert_eq!(
            ready_game_count_for_selected_installations(std::slice::from_ref(&game), &selected),
            1,
            "Settings must report the selected secondary installation as launch-ready",
        );
        std::fs::remove_dir_all(root).expect("remove installation fixture");
    }

    #[test]
    fn store_offline_indicator_tracks_verified_fallback_and_successful_sync() {
        let fallback = StoreTaskResult::SynchronizedFallback {
            sync_error: "network unavailable".to_owned(),
            result: Ok(Vec::new()),
            discovery_fallback: false,
        };
        assert!(store_offline_after_result(false, &fallback));
        assert!(
            store_offline_after_result(true, &StoreTaskResult::Search(Ok(Vec::new()))),
            "ordinary cached searches must preserve the offline indicator",
        );
        assert!(
            !store_offline_after_result(
                true,
                &StoreTaskResult::Synchronized(Ok(("v3".to_owned(), 100,)))
            ),
            "a successful synchronization returns the Store to online mode",
        );
        let no_cache = StoreTaskResult::SynchronizedFallback {
            sync_error: "network unavailable".to_owned(),
            result: Err("no verified local cache".to_owned()),
            discovery_fallback: false,
        };
        assert!(
            store_offline_after_result(true, &no_cache),
            "a failed synchronization must keep the Store offline without a verified cache",
        );
    }

    #[test]
    fn deferred_catalogue_sync_is_not_downgraded_to_a_plain_search() {
        let mut pending = false;
        // A sync request arriving during an active search is queued.
        pending |= true;
        assert!(take_pending_store_sync(false, &mut pending));
        assert!(!pending, "the queued sync is consumed exactly once");
        assert!(!take_pending_store_sync(false, &mut pending));
        assert!(take_pending_store_sync(true, &mut pending));
    }

    #[test]
    fn library_refresh_closes_a_product_page_when_its_game_disappears() {
        assert_eq!(
            page_after_selected_game_refresh(Page::Product, true, false),
            Page::Library,
        );
        assert_eq!(
            page_after_selected_game_refresh(Page::Product, true, true),
            Page::Product,
        );
        assert_eq!(
            page_after_selected_game_refresh(Page::Library, true, false),
            Page::Library,
        );
        assert_eq!(
            page_after_selected_game_refresh(Page::Store, false, false),
            Page::Store,
        );
    }

    #[test]
    fn library_refresh_preserves_selected_game_by_stable_id_after_reordering() {
        let game = |id: &str, name: &str| IpcGameEntry {
            id: id.to_owned(),
            name: name.to_owned(),
            platform: "Manual".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: format!("/games/{id}"),
            install_locations: Vec::new(),
            executable: None,
        };
        let previous = vec![
            game("first", "First"),
            game("selected", "Selected"),
            game("last", "Last"),
        ];
        let refreshed = vec![
            game("last", "Last"),
            game("selected", "Selected"),
            game("first", "First"),
        ];

        assert_eq!(
            selected_game_index_after_refresh(&previous, Some(1), &refreshed),
            Some(1),
        );
        assert_eq!(
            selected_game_index_after_refresh(&previous, Some(0), &refreshed),
            Some(2),
        );
        assert_eq!(
            selected_game_index_after_refresh(&previous, Some(1), &[game("first", "First")]),
            None,
            "a removed game must not silently select the item that took its old index",
        );
        assert_eq!(
            selected_game_index_after_refresh(&previous, Some(99), &refreshed),
            None,
        );
    }

    #[test]
    fn primary_location_update_preserves_only_registered_installation_choices() {
        let game = IpcGameEntry {
            id: "primary-update".to_owned(),
            name: "Example".to_owned(),
            platform: "Manual".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/new-primary".to_owned(),
            install_locations: vec![
                "/games/old-primary".to_owned(),
                "/games/secondary".to_owned(),
            ],
            executable: None,
        };

        assert_eq!(
            selected_install_after_primary_update(
                &game,
                Some("/games/secondary"),
                Some("/games/old-primary"),
            ),
            "/games/secondary",
            "the explicitly promoted path takes priority",
        );
        assert_eq!(
            selected_install_after_primary_update(&game, None, Some("/games/old-primary"),),
            "/games/old-primary",
            "an existing selected copy remains selected after a different promotion",
        );
        assert_eq!(
            selected_install_after_primary_update(&game, None, Some("/games/removed"),),
            "/games/new-primary",
            "a stale selection falls back to the new primary path",
        );
    }

    #[test]
    fn selected_installation_is_saved_reloaded_and_rejected_when_no_longer_known() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-install-choice-{}-{nonce}",
            std::process::id()
        ));
        let game = IpcGameEntry {
            id: "game/with:unsafe-id".to_owned(),
            name: "Example".to_owned(),
            platform: "Manual".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/primary".to_owned(),
            install_locations: vec!["/games/primary".to_owned(), "/games/secondary".to_owned()],
            executable: Some("bin/game.exe".to_owned()),
        };

        assert_eq!(load_install_choice(&root, &game), "/games/primary");
        save_install_choice(&root, &game.id, "/games/secondary").expect("choice saved");
        assert_eq!(load_install_choice(&root, &game), "/games/secondary");

        let mut refreshed = game.clone();
        refreshed.install_locations = vec!["/games/primary".to_owned()];
        assert_eq!(load_install_choice(&root, &refreshed), "/games/primary");

        save_install_choice(&root, &game.id, "/games/primary").expect("existing choice replaced");
        assert_eq!(load_install_choice(&root, &game), "/games/primary");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn interrupted_install_choice_replacement_restores_the_previous_selection() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-install-choice-recovery-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create settings directory");
        let game = IpcGameEntry {
            id: "recover-choice".to_owned(),
            name: "Example".to_owned(),
            platform: "Manual".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/primary".to_owned(),
            install_locations: vec!["/games/primary".to_owned(), "/games/secondary".to_owned()],
            executable: None,
        };
        let target = install_choice_file(&root, &game.id);
        std::fs::write(target.with_extension("bak"), "/games/secondary")
            .expect("write previous selection backup");

        assert_eq!(load_install_choice(&root, &game), "/games/secondary");
        assert!(target.exists(), "the previous selection is restored");
        assert!(
            !target.with_extension("bak").exists(),
            "the backup is moved back"
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn install_choice_rejects_empty_and_oversized_paths() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-install-choice-bounds-{}-{nonce}",
            std::process::id()
        ));
        assert_eq!(
            save_install_choice(&root, "bounded", "")
                .expect_err("empty path is rejected")
                .kind(),
            std::io::ErrorKind::InvalidInput,
        );
        assert_eq!(
            save_install_choice(
                &root,
                "bounded",
                &"x".repeat(MAX_INSTALL_CHOICE_BYTES as usize + 1)
            )
            .expect_err("oversized path is rejected")
            .kind(),
            std::io::ErrorKind::InvalidInput,
        );
        assert!(
            !root.exists(),
            "invalid choices do not create settings files"
        );
    }

    #[test]
    fn oversized_install_choice_falls_back_to_primary_location() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-large-install-choice-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("test directory");
        let game = IpcGameEntry {
            id: "game-choice".to_owned(),
            name: "Game".to_owned(),
            platform: "Steam".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/primary".to_owned(),
            install_locations: vec!["/games/primary".to_owned()],
            executable: None,
        };
        std::fs::write(
            install_choice_file(&root, &game.id),
            vec![b'x'; MAX_INSTALL_CHOICE_BYTES as usize + 1],
        )
        .expect("oversized install choice");

        assert_eq!(load_install_choice(&root, &game), "/games/primary");
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn install_choice_matches_canonical_path_aliases_and_deduplicates_them() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-install-alias-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create installation root");
        let primary = root.to_string_lossy().into_owned();
        let alias = root.join(".").to_string_lossy().into_owned();
        let game = IpcGameEntry {
            id: "path-alias".to_owned(),
            name: "Example".to_owned(),
            platform: "Manual".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: primary.clone(),
            install_locations: vec![alias.clone()],
            executable: Some("game.exe".to_owned()),
        };

        let locations = known_install_locations(&game);
        assert_eq!(
            locations.len(),
            1,
            "canonical aliases must not create duplicate choices"
        );
        save_install_choice(&root, &game.id, &alias).expect("save alias selection");
        assert_eq!(
            load_install_choice(&root, &game),
            primary,
            "a saved alias must resolve to the known primary path",
        );
        std::fs::remove_dir_all(root).expect("remove installation fixture");
    }

    #[test]
    fn recommendation_profile_deduplicates_installations_by_canonical_id_and_title() {
        let make_game = |id: &str, name: &str, genres: &[&str]| IpcGameEntry {
            id: format!("local-{id}-{name}"),
            name: name.to_owned(),
            platform: "manual".to_owned(),
            platform_id: None,
            catalogue_game_id: Some(id.to_owned()),
            catalogue_metadata: Some(amethys_ipc::IpcGameMetadata {
                genres: genres.iter().map(|genre| (*genre).to_owned()).collect(),
                developer: None,
                publisher: None,
                release_date: None,
                description: None,
            }),
            install_path: format!("/games/{id}/{name}"),
            install_locations: Vec::new(),
            executable: None,
        };

        let games = vec![
            make_game(
                "42",
                "Clair-Obscur: Expedition 33",
                &["RPG", "Adventure", "rpg", " RPG "],
            ),
            make_game("00042", "Clair Obscur Expedition 33", &["RPG", "Adventure"]),
            make_game("not-a-number", "Another-Game", &["Puzzle"]),
            make_game("77", "Another Game", &["Puzzle"]),
            make_game("missing-id", "Legacy Game", &["Puzzle"]),
            make_game("not-a-number", "", &["Puzzle"]),
            make_game("88", "Another Game", &["Strategy"]),
        ];
        let (genres, ids, names) = recommendation_profile_for_games(&games);

        assert_eq!(ids, vec![42, 77, 88]);
        assert_eq!(names, vec!["Legacy Game"]);
        assert_eq!(
            genres,
            vec!["RPG", "Adventure", "Puzzle", "Puzzle", "Strategy"],
            "each distinct installed game contributes its local genres exactly once"
        );
    }

    #[test]
    fn recommendation_profile_deduplicates_titles_with_or_without_latin_diacritics() {
        let make_game = |id: &str, name: &str| IpcGameEntry {
            id: format!("local-{id}"),
            name: name.to_owned(),
            platform: "manual".to_owned(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: format!("/games/{id}"),
            install_locations: Vec::new(),
            executable: None,
        };
        let games = vec![
            make_game("accented", "L'Été en Provence"),
            make_game("plain", "L'Ete en Provence"),
            make_game("ligature", "Cœur d'Acier"),
            make_game("expanded", "Coeur d'Acier"),
        ];
        let (_, ids, names) = recommendation_profile_for_games(&games);
        assert!(ids.is_empty());
        assert_eq!(names, vec!["L'Été en Provence", "Cœur d'Acier"]);
    }

    #[test]
    fn recommendation_profile_requires_a_usable_ownership_signal() {
        let make_game = |name: &str, catalogue_game_id: Option<&str>| IpcGameEntry {
            id: format!("local-{name}"),
            name: name.to_owned(),
            platform: "manual".to_owned(),
            platform_id: None,
            catalogue_game_id: catalogue_game_id.map(str::to_owned),
            catalogue_metadata: None,
            install_path: "/games/example".to_owned(),
            install_locations: Vec::new(),
            executable: None,
        };

        let unusable = vec![
            make_game("!!!", None),
            make_game("   ", Some("not-a-number")),
            make_game("", Some("0")),
        ];
        assert!(!has_recommendation_profile_for_games(&unusable));

        let usable = vec![make_game("Known game", Some("42"))];
        assert!(has_recommendation_profile_for_games(&usable));
    }

    #[test]
    fn catalogue_store_urls_only_allow_public_https_hosts_without_credentials_or_ports() {
        assert_eq!(
            validate_external_url("https://store.example/game").unwrap(),
            "https://store.example/game"
        );
        assert_eq!(
            validate_external_url("https://store.example:443/game").unwrap(),
            "https://store.example:443/game"
        );
        for url in [
            "http://store.example",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https:///missing-host",
            "https://",
            "https://bad host/path",
            "https://bad\\\\host/path",
            "https://?query=only",
            "https://store.example:8443/game",
            "https://user:pass@store.example/game",
            "https://store.example@attacker.example/game",
            "https://127.0.0.1/game",
            "https://[::1]/game",
            "https://localhost/game",
            "https://catalog.local/game",
            "https://store/game",
        ] {
            assert!(
                validate_external_url(url).is_err(),
                "unexpectedly accepted {url}"
            );
        }
    }

    #[test]
    fn page_framebuffer_is_trimmed_to_the_actual_content_height() {
        let mut framebuffer = Framebuffer::new(4, 10, gfx::BG).expect("test framebuffer");
        framebuffer.pixels_mut()[..8].fill(Color::WHITE);

        let trimmed = trim_framebuffer_height(framebuffer, 3);

        assert_eq!(trimmed.width(), 4);
        assert_eq!(trimmed.height(), 3);
        assert_eq!(trimmed.pixels().len(), 12);
        assert!(trimmed.pixels()[..8]
            .iter()
            .all(|pixel| *pixel == Color::WHITE));
    }

    #[test]
    fn logical_page_height_is_converted_to_physical_pixels_for_scrolling() {
        let layout = Layout::new(2560, 1440);
        assert_eq!(logical_height_to_physical(layout.h, layout.scale), 1440);
        assert_eq!(logical_height_to_physical(1200, layout.scale), 1896);
        assert_eq!(logical_height_to_physical(600, 0.96), 576);
        assert_eq!(logical_height_to_physical(600, f32::NAN), 600);
    }

    #[test]
    fn stats_panel_scale_fits_compact_and_large_windows() {
        let compact = fit_stats_panel_scale(360, 360, 0.96);
        assert!(compact * PANEL_W as f32 <= 340.0);
        assert!(compact * PANEL_H as f32 <= 298.0);
        assert!(compact >= 0.1);

        let regular = fit_stats_panel_scale(1440, 900, 1.08);
        assert!((regular - 1.08).abs() < f32::EPSILON);
    }

    #[test]
    fn desktop_preferences_default_and_reject_unknown_values() {
        let root = std::env::temp_dir().join(format!("amethys-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("preferences");
        assert_eq!(load_library_preferences(&path).0, 0);
        std::fs::create_dir_all(&root).expect("test directory");
        std::fs::write(&path, "schema=3\nlibrary_sort=2\nlibrary_status_filter=4\n")
            .expect("future schema");
        assert_eq!(load_library_preferences(&path).0, 0);
        std::fs::write(&path, "schema=1\nlibrary_sort=9\n").expect("invalid sort");
        assert_eq!(load_library_preferences(&path).0, 0);
        std::fs::write(
            &path,
            "schema=2\nlibrary_sort=2\nlibrary_status_filter=99\n",
        )
        .expect("invalid availability filter");
        assert_eq!(load_library_preferences(&path), (0, 0));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn oversized_desktop_preferences_are_ignored() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-large-preferences-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("test directory");
        let path = root.join("desktop-preferences.ini");
        std::fs::write(
            &path,
            vec![b'x'; MAX_DESKTOP_PREFERENCES_BYTES as usize + 1],
        )
        .expect("oversized preferences");

        assert_eq!(load_library_preferences(&path), (0, 0));
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn desktop_preferences_round_trip_atomically() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("amethys-prefs-{}-{nonce}", std::process::id()));
        let path = root.join("launcher-preferences-v1");
        save_library_preferences(&path, 1, 4).expect("preferences save");
        assert_eq!(load_library_preferences(&path), (1, 4));
        save_library_preferences(&path, 1, 2).expect("preferences replacement");
        assert_eq!(load_library_preferences(&path), (1, 2));
        assert!(
            !path.with_extension("bak").exists(),
            "successful replacement cleans up its backup"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_desktop_preferences_keep_sort_and_default_new_filters() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("amethys-prefs-v1-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&root).expect("test directory");
        let path = root.join("launcher-preferences-v1");
        std::fs::write(&path, "schema=1\nlibrary_sort=2\n").expect("legacy preferences");
        // The removed status sort is migrated to the default name order.
        assert_eq!(load_library_preferences(&path), (0, 0));
        save_library_preferences(&path, 1, 4).expect("upgrade preferences");
        assert_eq!(load_library_preferences(&path), (1, 4));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn desktop_preferences_restore_backup_after_interrupted_replacement() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-prefs-recovery-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("test directory");
        let path = root.join("launcher-preferences-v1");
        std::fs::write(
            path.with_extension("bak"),
            "schema=2\nlibrary_sort=2\nlibrary_status_filter=3\n",
        )
        .expect("backup");
        assert_eq!(load_library_preferences(&path), (0, 3));
        assert!(
            path.exists(),
            "the backup is restored to the primary preference path"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn detected_game_deduplication_uses_platform_identity_before_install_path() {
        let saved = IpcGameEntry {
            id: "saved".into(),
            name: "Example".into(),
            platform: "Steam".into(),
            platform_id: Some("10".into()),
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/shared".into(),
            install_locations: vec!["/games/backup".into()],
            executable: None,
        };
        let detected = vec![
            amethys_discovery::DetectedGame {
                name: "Renamed".into(),
                platform: "steam",
                platform_id: Some("10".into()),
                install_path: std::path::PathBuf::from("/different/location"),
            },
            amethys_discovery::DetectedGame {
                name: "Different Steam game".into(),
                platform: "Steam",
                platform_id: Some("20".into()),
                install_path: std::path::PathBuf::from("/games/shared"),
            },
            amethys_discovery::DetectedGame {
                name: "Other store".into(),
                platform: "Epic Games",
                platform_id: Some("10".into()),
                install_path: std::path::PathBuf::from("/games/shared"),
            },
        ];

        let unique = deduplicate_detected_games(&[saved], detected);
        assert_eq!(unique.len(), 2);
        assert_eq!(unique[0].platform_id.as_deref(), Some("20"));
        assert_eq!(unique[1].platform, "Epic Games");
    }

    #[test]
    fn detected_game_deduplication_checks_secondary_paths_when_identity_is_missing() {
        let saved = IpcGameEntry {
            id: "saved".into(),
            name: "Example".into(),
            platform: "Steam".into(),
            platform_id: None,
            catalogue_game_id: None,
            catalogue_metadata: None,
            install_path: "/games/primary".into(),
            install_locations: vec!["/games/secondary".into()],
            executable: None,
        };
        let detected = vec![
            amethys_discovery::DetectedGame {
                name: "Example".into(),
                platform: "Steam",
                platform_id: Some("new-id".into()),
                install_path: std::path::PathBuf::from("/games/secondary"),
            },
            amethys_discovery::DetectedGame {
                name: "Another copy".into(),
                platform: "Steam",
                platform_id: None,
                install_path: std::path::PathBuf::from("/games/new-copy"),
            },
            amethys_discovery::DetectedGame {
                name: "Duplicate of new copy".into(),
                platform: "steam",
                platform_id: None,
                install_path: std::path::PathBuf::from("/games/new-copy"),
            },
        ];

        let unique = deduplicate_detected_games(&[saved], detected);
        assert_eq!(unique.len(), 1);
        assert_eq!(unique[0].name, "Another copy");
    }

    #[test]
    fn keyboard_focus_is_restored_by_action_after_hits_are_reordered() {
        let hits = [
            Hit {
                rect: Rect::new(0, 0, 10, 10),
                radius: 0,
                action: Action::Go(Page::Settings),
                fixed: false,
                hover: Hover::Soft,
            },
            Hit {
                rect: Rect::new(0, 0, 10, 10),
                radius: 0,
                action: Action::FocusLibrarySearch,
                fixed: false,
                hover: Hover::Soft,
            },
        ];
        assert_eq!(
            focus_index_for_action(&hits, Action::FocusLibrarySearch),
            Some(1)
        );
        assert_eq!(
            focus_index_for_action(&hits, Action::Go(Page::Settings)),
            Some(0)
        );
        assert_eq!(focus_index_for_action(&hits, Action::ShowMoreGames), None);
    }

    #[test]
    fn keyboard_focus_cycles_forward_and_backward_without_losing_the_empty_state() {
        assert_eq!(next_focus_index(None, 0, false), None);
        assert_eq!(next_focus_index(None, 3, false), Some(0));
        assert_eq!(next_focus_index(None, 3, true), Some(2));
        assert_eq!(next_focus_index(Some(0), 3, false), Some(1));
        assert_eq!(next_focus_index(Some(2), 3, false), Some(0));
        assert_eq!(next_focus_index(Some(0), 3, true), Some(2));
        assert_eq!(next_focus_index(Some(2), 3, true), Some(1));
        assert_eq!(next_focus_index(Some(9), 3, false), Some(1));
    }

    #[test]
    fn modal_keyboard_focus_never_escapes_confirmation_actions() {
        let hit = |action, hover| Hit {
            rect: Rect::new(0, 0, 10, 10),
            radius: 0,
            action,
            fixed: false,
            hover,
        };
        let hits = [
            hit(Action::Go(Page::Library), Hover::Soft),
            hit(Action::CancelRemoveGame, Hover::Soft),
            hit(Action::ConfirmRemoveGame, Hover::Danger),
            hit(Action::CancelRemoveSecondaryLocation, Hover::Soft),
            hit(Action::ConfirmRemoveSecondaryLocation, Hover::Danger),
        ];
        assert_eq!(next_modal_focus_index(&hits, Some(1), false), Some(2));
        assert_eq!(next_modal_focus_index(&hits, Some(2), false), Some(3));
        assert_eq!(next_modal_focus_index(&hits, Some(3), false), Some(4));
        assert_eq!(next_modal_focus_index(&hits, Some(4), false), Some(1));
        assert_eq!(next_modal_focus_index(&hits, Some(1), true), Some(4));
        assert_eq!(next_modal_focus_index(&hits, Some(0), false), Some(1));
        assert_eq!(next_modal_focus_index(&hits, None, true), Some(4));
    }

    #[test]
    fn easing_is_monotonic_and_bounded() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert_eq!(ease_out(5.0), 1.0);
        assert!(ease_out(0.25) < ease_out(0.5));
        assert!(ease_out(0.5) > 0.5, "ease-out starts fast");
    }

    #[test]
    fn hover_level_moves_at_constant_speed_and_never_overshoots() {
        let up = step_level(0.0, 1.0, 0.06, 0.12);
        assert!((up - 0.5).abs() < 1e-5);
        assert_eq!(step_level(0.95, 1.0, 0.5, 0.12), 1.0);
        assert_eq!(step_level(0.1, 0.0, 0.5, 0.22), 0.0);
        assert_eq!(step_level(0.4, 0.4, 0.1, 0.12), 0.4);
    }

    #[test]
    fn toast_fades_in_then_out_and_ends_transparent() {
        assert_eq!(toast_opacity(0.0, 4.0), 0.0);
        assert_eq!(toast_opacity(1.0, 4.0), 1.0);
        assert!(toast_opacity(3.9, 4.0) < 0.5);
        assert_eq!(toast_opacity(4.5, 4.0), 0.0);
    }

    #[test]
    fn errors_stay_visible_longer_than_confirmations() {
        let make = |kind| Toast {
            kind,
            text: String::new(),
            born: Instant::now(),
        };
        assert!(make(ToastKind::Error).life() > make(ToastKind::Success).life());
    }

    #[test]
    fn inset_never_collapses_a_small_rectangle() {
        let tiny = Rect::new(4, 4, 2, 2);
        assert!(same_rect(inset(tiny, 1), tiny));
        let r = inset(Rect::new(10, 10, 40, 20), 1);
        assert_eq!((r.x, r.y, r.width, r.height), (11, 11, 38, 18));
    }

    #[cfg(unix)]
    #[test]
    fn unix_install_paths_preserve_case_and_backslashes() {
        use std::path::Path;
        assert_ne!(
            normalized_install_path(Path::new("/tmp/amethys-Game")),
            normalized_install_path(Path::new("/tmp/amethys-game")),
            "case-distinct Unix directories must remain distinct",
        );
        assert_ne!(
            normalized_install_path(Path::new("/tmp/amethys-Game\\Data")),
            normalized_install_path(Path::new("/tmp/amethys-Game/Data")),
            "a Unix backslash is a filename character, not a path separator",
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_install_paths_ignore_case_and_separator_style() {
        use std::path::Path;
        assert_eq!(
            normalized_install_path(Path::new(r"C:\Games\Amethys")),
            normalized_install_path(Path::new(r"c:/games/amethys/")),
        );
        assert_eq!(
            normalized_install_path(Path::new(r"C:\Jeux\ÉTÉ")),
            normalized_install_path(Path::new(r"c:/jeux/été/")),
            "Unicode case variants must not create duplicate Windows installations",
        );
    }
    #[test]
    fn atomic_settings_writer_rejects_parent_directory_traversal() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-atomic-path-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("test directory");
        let target = root.join("nested").join("..").join("settings");

        let error = write_atomic_text_file(&target, "untrusted").expect_err("traversal rejected");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(!root.join("settings").exists());

        std::fs::remove_dir_all(root).expect("remove test directory");
    }

    #[cfg(unix)]
    #[test]
    fn atomic_settings_writer_rejects_symlink_in_ancestor_before_creating_children() {
        use std::os::unix::fs::symlink;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-atomic-ancestor-symlink-{}-{nonce}",
            std::process::id()
        ));
        let outside = root.with_extension("outside");
        std::fs::create_dir_all(&root).expect("test directory");
        std::fs::create_dir_all(&outside).expect("outside directory");
        let linked_ancestor = root.join("linked");
        symlink(&outside, &linked_ancestor).expect("create ancestor symlink");
        let target = linked_ancestor.join("new-child").join("settings");

        let error = write_atomic_text_file(&target, "untrusted")
            .expect_err("symlinked ancestor must be rejected before creating children");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(
            !outside.join("new-child").exists(),
            "directory creation must not escape through a symlink ancestor"
        );

        std::fs::remove_dir_all(root).expect("remove test directory");
        std::fs::remove_dir_all(outside).expect("remove outside directory");
    }

    #[cfg(unix)]
    #[test]
    fn atomic_settings_writer_rejects_symlink_parent_directory() {
        use std::os::unix::fs::symlink;

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "amethys-atomic-symlink-{}-{nonce}",
            std::process::id()
        ));
        let outside = root.with_extension("outside");
        std::fs::create_dir_all(&root).expect("test directory");
        std::fs::create_dir_all(&outside).expect("outside directory");
        let linked_parent = root.join("linked");
        symlink(&outside, &linked_parent).expect("create symlink");
        let target = linked_parent.join("settings");

        let error = write_atomic_text_file(&target, "untrusted").expect_err("symlink rejected");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(!outside.join("settings").exists());

        std::fs::remove_dir_all(root).expect("remove test directory");
        std::fs::remove_dir_all(outside).expect("remove outside directory");
    }
}

#[cfg(test)]
mod account_password_policy_tests {
    use super::password_policy_valid;

    #[test]
    fn desktop_password_policy_matches_the_account_server_rules() {
        assert!(password_policy_valid("Abcdef1!"));
        for invalid in [
            "Abc1!",
            "abcdefgh1!",
            "ABCDEFGH1!",
            "Abcdefgh!",
            "Abcdefgh1",
            "Abc def1",
        ] {
            assert!(!password_policy_valid(invalid), "accepted {invalid:?}");
        }
        assert!(!password_policy_valid(&format!(
            "Abcdef1!{}",
            "x".repeat(121)
        )));
    }
}
