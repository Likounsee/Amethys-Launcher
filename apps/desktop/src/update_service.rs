//! Secure in-app update discovery, verification, staging and hand-off.
//!
//! The GitHub release is only a transport. The exact manifest bytes are
//! authenticated with the embedded Minisign key before any field is trusted.
//! Downloaded installers are then checked against the signed SHA-256 digest.

use crate::updates::verify_manifest_signature;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::Url;

const RELEASE_API: &str = "https://api.github.com/repos/Likounsee/Amethys-Launcher/releases/latest";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 1024 * 1024 * 1024;
const ALLOWED_ASSET_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateManifest {
    pub schema_version: u32,
    pub version: String,
    pub channel: String,
    pub minimum_updater_version: String,
    pub release_notes_url: String,
    pub downloads: BTreeMap<String, UpdateDownload>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateDownload {
    pub file_name: String,
    pub url: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    assets: Vec<GithubReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePlatform {
    WindowsX86_64,
    LinuxX86_64,
}

impl UpdatePlatform {
    fn manifest_key(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "windows-x86_64-installer",
            Self::LinuxX86_64 => "linux-x86_64-deb",
        }
    }

    fn expected_extension(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => ".exe",
            Self::LinuxX86_64 => ".deb",
        }
    }
}

pub fn current_platform() -> Result<UpdatePlatform, String> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        let executable = std::env::current_exe()
            .map_err(|error| format!("Chemin de l'application introuvable : {error}"))?;
        let install_dir = executable
            .parent()
            .ok_or_else(|| "Dossier d'installation Windows introuvable.".to_owned())?;
        if !install_dir.join("unins000.exe").is_file()
            || !install_dir.join("amethys-agent.exe").is_file()
            || !install_dir.join("amethysctl.exe").is_file()
        {
            return Err(
                "La mise à jour automatique nécessite l'installation Windows officielle. Les archives ZIP doivent être mises à jour manuellement.".into(),
            );
        }
        Ok(UpdatePlatform::WindowsX86_64)
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        let executable = std::env::current_exe()
            .map_err(|error| format!("Chemin de l'application introuvable : {error}"))?;
        let executable = fs::canonicalize(executable)
            .map_err(|error| format!("Résolution du binaire impossible : {error}"))?;
        let expected_path = Path::new("/usr/lib/amethys-launcher/amethys-launcher");
        let expected = fs::canonicalize(expected_path).map_err(|_| {
            "La mise à jour automatique nécessite le paquet Debian officiel. Les archives TAR.GZ doivent être mises à jour manuellement.".to_owned()
        })?;
        if executable != expected {
            return Err(
                "La mise à jour automatique nécessite le paquet Debian officiel. Les archives TAR.GZ doivent être mises à jour manuellement.".into(),
            );
        }
        Ok(UpdatePlatform::LinuxX86_64)
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64")
    )))]
    {
        Err(
            "Les mises à jour automatiques ne sont pas encore disponibles pour cette plateforme."
                .into(),
        )
    }
}

const MAX_REDIRECTS: usize = 5;

fn http_agent() -> ureq::Agent {
    // Redirects are followed manually below. Automatic redirects would send a
    // request to the next host before the updater has validated its origin.
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(30))
        .timeout_write(Duration::from_secs(30))
        .redirects(0)
        .build()
}

fn validate_redirect_url(raw: &str, allowed_hosts: &[&str]) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|_| "URL de redirection invalide.".to_owned())?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
        || !url
            .host_str()
            .is_some_and(|host| allowed_hosts.contains(&host))
    {
        return Err("Redirection vers une origine de téléchargement non autorisée.".into());
    }
    Ok(url)
}

fn open_response(
    raw_url: &str,
    allowed_hosts: &[&str],
) -> Result<(ureq::Response, Url), String> {
    let mut current = validate_redirect_url(raw_url, allowed_hosts)?;
    let agent = http_agent();

    for redirect_count in 0..=MAX_REDIRECTS {
        let result = agent
            .get(current.as_str())
            .set(
                "User-Agent",
                concat!("Amethys-Launcher/", env!("CARGO_PKG_VERSION")),
            )
            .set("Accept", "application/vnd.github+json")
            .call();

        match result {
            Ok(response) => return Ok((response, current)),
            Err(ureq::Error::Status(status, response))
                if (300..400).contains(&status) =>
            {
                if redirect_count == MAX_REDIRECTS {
                    return Err("Trop de redirections pendant la mise à jour.".into());
                }
                let location = response
                    .header("Location")
                    .ok_or_else(|| "La redirection ne contient pas de destination.".to_owned())?;
                let next = current
                    .join(location)
                    .map_err(|_| "Destination de redirection invalide.".to_owned())?;
                // Validate the next origin before issuing any request to it.
                current = validate_redirect_url(next.as_str(), allowed_hosts)?;
            }
            Err(_) => {
                return Err("Requête de mise à jour impossible.".into());
            }
        }
    }

    Err("Trop de redirections pendant la mise à jour.".into())
}

fn read_response(
    url: &str,
    max_bytes: u64,
    allowed_hosts: &[&str],
) -> Result<(Vec<u8>, String), String> {
    let (response, final_url) = open_response(url, allowed_hosts)?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Lecture de la réponse impossible : {error}"))?;
    if bytes.len() as u64 > max_bytes {
        return Err("La réponse du serveur dépasse la taille maximale autorisée.".into());
    }
    Ok((bytes, final_url.to_string()))
}

fn validate_asset_url(raw: &str, version: &str) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|_| "URL de téléchargement invalide.".to_owned())?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url
            .host_str()
            .is_some_and(|host| ALLOWED_ASSET_HOSTS.contains(&host))
    {
        return Err("L'URL de téléchargement n'est pas autorisée.".into());
    }
    let path = url.path();
    let expected_prefix = format!("/Likounsee/Amethys-Launcher/releases/download/v{version}/");
    if !path.starts_with(&expected_prefix) || path.contains("..") || path.ends_with('/') {
        return Err("Le fichier ne provient pas de la release attendue.".into());
    }
    Ok(url)
}

fn parse_version(value: &str) -> Option<(u64, u64, u64)> {
    let mut parts = value.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn validate_manifest(manifest: &UpdateManifest, release_tag: &str) -> Result<(), String> {
    if manifest.schema_version != 1 {
        return Err("Version de manifeste non prise en charge.".into());
    }
    if manifest.channel != "stable" {
        return Err("Cette release n'appartient pas au canal stable.".into());
    }
    let minimum_updater = parse_version(&manifest.minimum_updater_version)
        .ok_or_else(|| "Version minimale du programme de mise à jour invalide.".to_owned())?;
    let running_updater = parse_version(env!("CARGO_PKG_VERSION"))
        .ok_or_else(|| "Version locale du launcher invalide.".to_owned())?;
    if running_updater < minimum_updater {
        return Err(format!(
            "Cette mise à jour nécessite au minimum Amethys {}. Installez d'abord cette version manuellement.",
            manifest.minimum_updater_version
        ));
    }
    let version = parse_version(&manifest.version)
        .ok_or_else(|| "Version de mise à jour invalide.".to_owned())?;
    let expected_tag = format!("v{}.{}.{}", version.0, version.1, version.2);
    if release_tag != expected_tag.as_str() {
        return Err("La version du manifeste ne correspond pas à la release GitHub.".into());
    }
    let notes = Url::parse(&manifest.release_notes_url)
        .map_err(|_| "URL des notes de version invalide.".to_owned())?;
    let expected_notes_path = format!(
        "/Likounsee/Amethys-Launcher/releases/tag/v{}",
        manifest.version
    );
    if notes.scheme() != "https"
        || notes.host_str() != Some("github.com")
        || !notes.username().is_empty()
        || notes.password().is_some()
        || notes.port().is_some()
        || notes.query().is_some()
        || notes.fragment().is_some()
        || notes.path() != expected_notes_path.as_str()
    {
        return Err("URL des notes de version non autorisée.".into());
    }
    if manifest.downloads.is_empty() || manifest.downloads.len() > 8 {
        return Err("Le manifeste ne contient aucun téléchargement valide.".into());
    }
    for (key, download) in &manifest.downloads {
        if !matches!(
            key.as_str(),
            "windows-x86_64-installer"
                | "windows-x86_64-portable"
                | "linux-x86_64-deb"
                | "linux-x86_64-portable"
        ) {
            return Err(format!("Plateforme de téléchargement inconnue : {key}."));
        }
        let asset_url = validate_asset_url(&download.url, &manifest.version)?;
        let url_file_name = asset_url
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .ok_or_else(|| "Nom de fichier de téléchargement absent.".to_owned())?;
        if download.file_name.is_empty()
            || download.file_name.contains('/')
            || download.file_name.contains('\\')
            || url_file_name != download.file_name
        {
            return Err("Le nom de fichier ne correspond pas à l'URL signée.".into());
        }
        if download.size_bytes == 0 || download.size_bytes > MAX_DOWNLOAD_BYTES {
            return Err("Taille de téléchargement hors limites.".into());
        }
        if download.sha256.len() != 64
            || !download.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("Empreinte SHA-256 invalide dans le manifeste.".into());
        }
    }
    Ok(())
}

pub fn check_for_update() -> Result<Option<UpdateManifest>, String> {
    let (release_bytes, api_url) = read_response(RELEASE_API, MAX_MANIFEST_BYTES, &["api.github.com"])?;
    let api_url = Url::parse(&api_url).map_err(|_| "URL de l'API GitHub invalide.".to_owned())?;
    if api_url.scheme() != "https" || api_url.host_str() != Some("api.github.com") {
        return Err("L'API de mise à jour a redirigé vers un hôte non autorisé.".into());
    }
    let release: GithubRelease = serde_json::from_slice(&release_bytes)
        .map_err(|error| format!("Réponse GitHub invalide : {error}"))?;
    let version = release
        .tag_name
        .strip_prefix('v')
        .ok_or_else(|| "Tag de release invalide.".to_owned())?;
    let current = parse_version(env!("CARGO_PKG_VERSION"))
        .ok_or_else(|| "Version locale du launcher invalide.".to_owned())?;
    let offered = parse_version(version).ok_or_else(|| "Version distante invalide.".to_owned())?;
    if offered <= current {
        return Ok(None);
    }

    let manifest_asset = release
        .assets
        .iter()
        .find(|asset| asset.name == "stable.json")
        .ok_or_else(|| "La dernière release ne contient pas stable.json.".to_owned())?;
    let signature_asset = release
        .assets
        .iter()
        .find(|asset| asset.name == "stable.json.minisig")
        .ok_or_else(|| "La signature Minisign du manifeste est absente.".to_owned())?;

    validate_asset_url(&manifest_asset.browser_download_url, version)?;
    validate_asset_url(&signature_asset.browser_download_url, version)?;
    let (manifest_bytes, manifest_url) =
        read_response(&manifest_asset.browser_download_url, MAX_MANIFEST_BYTES, ALLOWED_ASSET_HOSTS)?;
    validate_redirect_url(&manifest_url, ALLOWED_ASSET_HOSTS)?;
    let (signature_bytes, signature_url) =
        read_response(&signature_asset.browser_download_url, 16 * 1024, ALLOWED_ASSET_HOSTS)?;
    validate_redirect_url(&signature_url, ALLOWED_ASSET_HOSTS)?;
    let signature_text = std::str::from_utf8(&signature_bytes)
        .map_err(|_| "La signature Minisign n'est pas un texte UTF-8 valide.".to_owned())?;
    verify_manifest_signature(&manifest_bytes, signature_text)?;

    // Parsing and validation happen only after the signature authenticates the
    // exact byte sequence received from the release asset.
    let manifest: UpdateManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("Manifeste signé invalide : {error}"))?;
    validate_manifest(&manifest, &release.tag_name)?;
    let platform = current_platform()?;
    if !manifest.downloads.contains_key(platform.manifest_key()) {
        return Err("Aucun installateur n'est publié pour cette plateforme.".into());
    }
    Ok(Some(manifest))
}

pub fn download_update(
    manifest: &UpdateManifest,
    mut progress: impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    validate_manifest(manifest, &format!("v{}", manifest.version))?;
    let platform = current_platform()?;
    let download = manifest
        .downloads
        .get(platform.manifest_key())
        .ok_or_else(|| "Aucun installateur n'est publié pour cette plateforme.".to_owned())?;
    let requested_url = validate_asset_url(&download.url, &manifest.version)?;
    let (response, _final_url) =
        open_response(requested_url.as_str(), ALLOWED_ASSET_HOSTS)
            .map_err(|_| "Téléchargement impossible ou redirection non autorisée.".to_owned())?;
    if response
        .header("Content-Length")
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|length| length != download.size_bytes)
    {
        return Err(
            "La taille annoncée par le serveur ne correspond pas au manifeste signé.".into(),
        );
    }

    let file_name = requested_url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|name| !name.is_empty() && !name.contains('/') && !name.contains('\\'))
        .ok_or_else(|| "Nom de fichier de mise à jour invalide.".to_owned())?;
    if file_name != download.file_name {
        return Err("Le nom du fichier téléchargé ne correspond pas au manifeste signé.".into());
    }
    if !file_name.ends_with(platform.expected_extension()) {
        return Err("Le format de l'installateur ne correspond pas à cette plateforme.".into());
    }
    let directory = std::env::temp_dir().join("Amethys").join("updates");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("Dossier temporaire indisponible : {error}"))?;
    let directory_metadata = fs::symlink_metadata(&directory)
        .map_err(|error| format!("Dossier temporaire inaccessible : {error}"))?;
    if directory_metadata.file_type().is_symlink() || !directory_metadata.is_dir() {
        return Err("Le dossier temporaire de mise à jour n'est pas sûr.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("Protection du dossier temporaire impossible : {error}"))?;
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let destination = directory.join(format!("{}-{nonce}-{file_name}", manifest.version));
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&destination)
        .map_err(|error| format!("Création du fichier temporaire impossible : {error}"))?;
    let mut reader = response.into_reader();
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    let result = (|| {
        loop {
            let count = reader
                .read(&mut buffer)
                .map_err(|error| format!("Erreur réseau pendant le téléchargement : {error}"))?;
            if count == 0 {
                break;
            }
            total = total
                .checked_add(count as u64)
                .ok_or_else(|| "Taille de fichier invalide.".to_owned())?;
            if total > download.size_bytes || total > MAX_DOWNLOAD_BYTES {
                return Err("Le téléchargement dépasse la taille autorisée.".into());
            }
            hasher.update(&buffer[..count]);
            output
                .write_all(&buffer[..count])
                .map_err(|error| format!("Écriture du téléchargement impossible : {error}"))?;
            progress(total, download.size_bytes);
        }
        if total != download.size_bytes {
            return Err("Le téléchargement est incomplet (taille différente du manifeste).".into());
        }
        let digest = hasher.finalize();
        let actual = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if !actual.eq_ignore_ascii_case(&download.sha256) {
            return Err("La vérification SHA-256 a échoué : le fichier est rejeté.".into());
        }
        output
            .sync_all()
            .map_err(|error| format!("Synchronisation du fichier impossible : {error}"))?;
        Ok(())
    })();
    if let Err(error) = result {
        drop(output);
        let _ = fs::remove_file(&destination);
        return Err(error);
    }
    Ok(destination)
}

pub fn launch_installer(path: &Path, _expected_version: &str) -> Result<bool, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| "Le fichier de mise à jour vérifié est introuvable.".to_owned())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("Le fichier de mise à jour n'est pas un fichier régulier sûr.".into());
    }
    #[cfg(target_os = "windows")]
    {
        let executable = std::env::current_exe()
            .map_err(|error| format!("Chemin de l'application introuvable : {error}"))?;
        let install_dir = executable
            .parent()
            .ok_or_else(|| "Dossier d'installation Windows introuvable.".to_owned())?;
        if !install_dir.join("unins000.exe").is_file() {
            return Err("L'installation Windows officielle est introuvable.".into());
        }
        let script = r#"
$ErrorActionPreference = 'Stop'
$parentPid = [int]$env:AMETHYS_UPDATE_PARENT_PID
$installer = $env:AMETHYS_UPDATE_INSTALLER
$installDir = $env:AMETHYS_UPDATE_INSTALL_DIR
$version = $env:AMETHYS_UPDATE_VERSION
$logPath = Join-Path $env:TEMP 'Amethys-Update-Install.log'
Wait-Process -Id $parentPid -ErrorAction SilentlyContinue
$backupDir = Join-Path (Split-Path -Parent $installDir) ('.amethys-update-backup-' + [guid]::NewGuid().ToString('N'))
$backupReady = $false
try {
    if (!(Test-Path -LiteralPath $installDir -PathType Container)) {
        throw 'The current installation directory is missing.'
    }
    New-Item -ItemType Directory -Path $backupDir | Out-Null
    Get-ChildItem -LiteralPath $installDir -Force | Copy-Item -Destination $backupDir -Recurse -Force
    $backupReady = $true

    $arguments = '/SILENT /SUPPRESSMSGBOXES /NORESTART /DIR="' + $installDir + '"'
    $process = Start-Process -FilePath $installer -ArgumentList $arguments -Wait -PassThru
    if ($process.ExitCode -ne 0) {
        throw "The installer exited with code $($process.ExitCode)."
    }

    $cli = Join-Path $installDir 'amethysctl.exe'
    if (!(Test-Path -LiteralPath $cli -PathType Leaf)) {
        throw 'The updated command-line executable is missing.'
    }
    $actualVersion = (& $cli --version 2>&1 | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $actualVersion -ne "Amethys Launcher $version") {
        throw 'The installed version does not match the signed update manifest.'
    }

    Remove-Item -LiteralPath $backupDir -Recurse -Force
    Add-Content -LiteralPath $logPath -Value "Amethys Launcher $version installed successfully."
}
catch {
    Add-Content -LiteralPath $logPath -Value ("Update failed: " + $_.Exception.Message)
    if ($backupReady) {
        if (Test-Path -LiteralPath $installDir) {
            Remove-Item -LiteralPath $installDir -Recurse -Force
        }
        Move-Item -LiteralPath $backupDir -Destination $installDir
        Add-Content -LiteralPath $logPath -Value 'The previous installation was restored.'
    }
    elseif (Test-Path -LiteralPath $backupDir) {
        Remove-Item -LiteralPath $backupDir -Recurse -Force
    }
    try {
        Add-Type -AssemblyName System.Windows.Forms
        [System.Windows.Forms.MessageBox]::Show(
            "The update failed. The previous installation was restored when possible. Log: $logPath",
            'Amethys Launcher update',
            'OK',
            'Error'
        ) | Out-Null
    }
    catch {}
    exit 1
}
"#;
        let mut command = std::process::Command::new("powershell.exe");
        command
            .args([
                "-NoProfile",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                script,
            ])
            .env("AMETHYS_UPDATE_PARENT_PID", std::process::id().to_string())
            .env("AMETHYS_UPDATE_INSTALLER", path)
            .env("AMETHYS_UPDATE_INSTALL_DIR", install_dir)
            .env("AMETHYS_UPDATE_VERSION", _expected_version);
        command
            .spawn()
            .map_err(|error| format!("Impossible de préparer l'installation : {error}"))?;
        Ok(true)
    }
    #[cfg(target_os = "linux")]
    {
        // Never resolve a desktop handler through the caller-controlled PATH.
        // Match the fixed /usr/bin lookup used by the normal Steam URI flow.
        let trusted_root = Path::new("/usr/bin");
        let (program, use_gio) =
            match crate::core_client::resolve_system_executable(
                &trusted_root.join("xdg-open"),
                trusted_root,
            ) {
                Ok(program) => (program, false),
                Err(_) => (
                    crate::core_client::resolve_system_executable(
                        &trusted_root.join("gio"),
                        trusted_root,
                    )?,
                    true,
                ),
            };
        let mut command = std::process::Command::new(program);
        if use_gio {
            command.arg("open");
        }
        command
            .arg(path)
            .env("PATH", "/usr/bin:/bin")
            .spawn()
            .map_err(|error| format!("Impossible d'ouvrir le paquet Debian : {error}"))?;
        Ok(true)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Err("Installation non prise en charge sur cette plateforme.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_test_manifest() -> UpdateManifest {
        UpdateManifest {
            schema_version: 1,
            version: "0.3.7".to_owned(),
            channel: "stable".to_owned(),
            minimum_updater_version: "0.3.6".to_owned(),
            release_notes_url:
                "https://github.com/Likounsee/Amethys-Launcher/releases/tag/v0.3.7".to_owned(),
            downloads: BTreeMap::from([(
                "windows-x86_64-installer".to_owned(),
                UpdateDownload {
                    file_name: "setup.exe".to_owned(),
                    url: "https://github.com/Likounsee/Amethys-Launcher/releases/download/v0.3.7/setup.exe".to_owned(),
                    size_bytes: 1024,
                    sha256: "a".repeat(64),
                },
            )]),
        }
    }

    #[test]
    fn validates_versioned_manifest_and_asset_identity() {
        let manifest = valid_test_manifest();
        assert!(validate_manifest(&manifest, "v0.3.7").is_ok());
    }

    #[test]
    fn rejects_manifest_asset_name_mismatch() {
        let mut manifest = valid_test_manifest();
        manifest
            .downloads
            .get_mut("windows-x86_64-installer")
            .unwrap()
            .file_name = "different.exe".to_owned();
        assert!(validate_manifest(&manifest, "v0.3.7").is_err());
    }

    #[test]
    fn rejects_manifest_requiring_a_newer_updater() {
        let mut manifest = valid_test_manifest();
        manifest.minimum_updater_version = "99.0.0".to_owned();
        assert!(validate_manifest(&manifest, "v0.3.7").is_err());
    }

    #[test]
    fn version_parser_accepts_only_three_numeric_components() {
        assert_eq!(parse_version("0.3.7"), Some((0, 3, 7)));
        assert_eq!(parse_version("1.20.300"), Some((1, 20, 300)));
        assert_eq!(parse_version("0.3"), None);
        assert_eq!(parse_version("0.3.7-beta"), None);
        assert_eq!(parse_version("v0.3.7"), None);
    }

    #[test]
    fn rejects_non_https_and_foreign_download_hosts() {
        assert!(validate_asset_url(
            "http://github.com/Likounsee/Amethys-Launcher/releases/download/v0.3.7/a.exe",
            "0.3.7"
        )
        .is_err());
        assert!(validate_asset_url(
            "https://example.com/Likounsee/Amethys-Launcher/releases/download/v0.3.7/a.exe",
            "0.3.7"
        )
        .is_err());
    }

    #[test]
    fn validates_redirect_origins_before_following_them() {
        let allowed = [
            "github.com",
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com",
        ];

        assert!(validate_redirect_url(
            "https://objects.githubusercontent.com/releases/file?token=opaque",
            &allowed
        )
        .is_ok());
        assert!(validate_redirect_url("http://github.com/releases/file", &allowed).is_err());
        assert!(validate_redirect_url("https://evil.example/releases/file", &allowed).is_err());
        assert!(validate_redirect_url("https://user@github.com/releases/file", &allowed).is_err());
        assert!(validate_redirect_url("https://github.com:8443/releases/file", &allowed).is_err());
        assert!(validate_redirect_url("https://github.com/releases/file#fragment", &allowed).is_err());
    }

    #[test]
    fn accepts_only_release_assets_for_the_manifest_version() {
        assert!(validate_asset_url(
            "https://github.com/Likounsee/Amethys-Launcher/releases/download/v0.3.7/setup.exe",
            "0.3.7"
        )
        .is_ok());
        assert!(validate_asset_url(
            "https://github.com/Likounsee/Amethys-Launcher/releases/download/v0.3.6/setup.exe",
            "0.3.7"
        )
        .is_err());
        assert!(validate_asset_url(
            "https://github.com/Likounsee/Amethys-Launcher/releases/download/v0.3.7/../evil.exe",
            "0.3.7"
        )
        .is_err());
    }
}
